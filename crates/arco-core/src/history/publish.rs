use super::{Arc, Changes, Core, Duration, ServerEvent, blocking, job, time};

impl Core {
    pub(super) async fn live_index_worker(self: Arc<Self>) {
        loop {
            self.index_requested.notified().await;
            time::sleep(Duration::from_millis(500)).await;
            let mut waiting_for_text = false;
            let mut failed = false;
            for actor in self.sessions.snapshot() {
                let (ready, pending_text) = actor.index_readiness();
                waiting_for_text |= pending_text;
                if !ready {
                    continue;
                }
                let _history_guard = self.history_edits.read().await;
                match blocking(job("live-index", "live", None), move || {
                    actor.flush_index(false)
                })
                .await
                {
                    Ok(changes) => self.publish_history(changes),
                    Err(error) => {
                        failed = true;
                        self.home.log(&format!("Indexing live history: {error}"));
                    }
                }
            }
            if failed {
                time::sleep(Duration::from_secs(5)).await;
            }
            if waiting_for_text || failed {
                self.index_requested.notify_one();
            }
            if self
                .project_refresh_requested
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                let core = self.clone();
                let _ = blocking(job("projects", "all", None), move || {
                    core.publish_projects();
                    Ok(())
                })
                .await;
            }
        }
    }

    pub(super) fn progress(&self, id: &str, scanned: usize, total: usize, done: bool) {
        self.publish(ServerEvent::IndexProgress {
            agent_id: id.into(),
            scanned: scanned.try_into().unwrap_or(u32::MAX),
            total: total.try_into().unwrap_or(u32::MAX),
            done,
        });
    }

    pub(crate) fn publish_history(&self, changes: Changes) {
        if changes.upserted.is_empty() && changes.removed.is_empty() {
            return;
        }
        let mut upserted = Vec::new();
        let mut projects = !changes.removed.is_empty();
        for summary in changes.upserted {
            if let Some(actor) = self.sessions.get(&summary.id) {
                actor.refresh_links(&summary);
            }
            projects |= summary.cwd.is_some();
            upserted.push(self.overlay_with_live(summary));
        }
        let mut upserted = upserted.into_iter();
        loop {
            let threads: Vec<_> = upserted.by_ref().take(32).collect();
            if threads.is_empty() {
                break;
            }
            self.publish(ServerEvent::ThreadsUpserted { threads });
        }
        if !changes.removed.is_empty() {
            self.publish(ServerEvent::ThreadsRemoved {
                thread_ids: changes.removed,
            });
        }
        if projects {
            self.request_project_refresh();
        }
    }
}
