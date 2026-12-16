use super::{
    Agent, Arc, BATCH_BYTES, BATCH_ITEMS, BATCH_THREADS, Core, Duration, ErrorCode, IndexedHistory,
    Instant, Projection, QueuedRead, ReadBatch, Registry, Result, Synced, ThreadSummary, blocking,
    job, time, transcript_bytes,
};

enum DrainStep {
    Skipped,
    Recorded,
    Stop,
}

#[derive(Default)]
struct ReadWindow<'a> {
    batch: ReadBatch,
    prefetched: Option<(String, QueuedRead)>,
    // A read-ahead transcript must be committed under the same guard that protected the read.
    guard: Option<tokio::sync::RwLockReadGuard<'a, ()>>,
}

impl ReadWindow<'_> {
    fn full(&self) -> bool {
        self.batch.histories.len() >= BATCH_THREADS
            || self.batch.items >= BATCH_ITEMS
            || self.batch.bytes >= BATCH_BYTES
    }
}

impl Core {
    /// Indexes queued transcripts until `budget` runs out; the rest stays in `synced.queue`.
    /// Small transcripts are written together, and the next transcript is read while a batch is
    /// written.
    pub(super) async fn drain(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        synced: &mut Synced,
        budget: Option<Duration>,
    ) -> Result<()> {
        let id = agent.id();
        let capabilities = agent.history_edit_capabilities();
        let can_purge = capabilities.delete_conversation == Some(true);
        let guarded = can_purge || capabilities.rollback_conversation;
        if synced.queue.is_empty() {
            self.progress(id, synced.total, synced.total, true);
            return Ok(());
        }
        self.progress(id, synced.scanned, synced.total, false);
        let started = Instant::now();
        let mut first = true;
        let mut reported = synced.scanned;
        let mut window = ReadWindow::default();
        while !synced.queue.is_empty() {
            if !first && budget.is_some_and(|budget| started.elapsed() >= budget) {
                self.write_batch(id, &mut window.batch, synced).await?;
                self.progress(id, synced.scanned, synced.total, false);
                return Ok(());
            }
            if synced.protocol && !synced.explicit && !self.presence.snapshot().0 {
                return self.write_batch(id, &mut window.batch, synced).await;
            }
            first = false;
            if guarded {
                self.refresh_history_guard(id, &mut window, synced).await?;
            }
            match self
                .ingest_next(registry, agent, can_purge, &mut window, synced)
                .await?
            {
                DrainStep::Skipped => continue,
                DrainStep::Stop => break,
                DrainStep::Recorded => {}
            }
            if synced.scanned >= reported + 16 {
                reported = synced.scanned;
                self.progress(id, synced.scanned, synced.total, false);
            }
            tokio::task::yield_now().await;
        }
        self.write_batch(id, &mut window.batch, synced).await?;
        self.progress(id, synced.total, synced.total, true);
        Ok(())
    }

    async fn refresh_history_guard<'a>(
        &'a self,
        id: &str,
        window: &mut ReadWindow<'a>,
        synced: &mut Synced,
    ) -> Result<()> {
        let kept = window
            .guard
            .as_ref()
            .and_then(|_| self.history_edits.try_read().ok());
        if let Some(guard) = kept {
            window.guard = Some(guard);
        } else {
            // An edit waits: finish what was read under the current guard, then let it run.
            self.write_batch(id, &mut window.batch, synced).await?;
            window.prefetched = None;
            drop(window.guard.take());
            window.guard = Some(self.history_edits.read().await);
        }
        Ok(())
    }

    async fn ingest_next(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        can_purge: bool,
        window: &mut ReadWindow<'_>,
        synced: &mut Synced,
    ) -> Result<DrainStep> {
        let (thread, mark) = synced.queue.pop().unwrap();
        if self.skips_indexing(can_purge, &thread.id) {
            synced.scanned += 1;
            return Ok(DrainStep::Skipped);
        }
        let read = match window.prefetched.take() {
            Some((read_id, read)) if read_id == thread.id => read,
            _ => {
                self.read_queued(registry, agent, &thread, synced.protocol)
                    .await?
            }
        };
        if !self
            .record_read(agent.id(), thread, mark, read, &mut window.batch, synced)
            .await
        {
            return Ok(DrainStep::Stop);
        }
        if window.full() || synced.queue.is_empty() {
            window.prefetched = self
                .write_and_prefetch(registry, agent, can_purge, &mut window.batch, synced)
                .await?;
        }
        Ok(DrainStep::Recorded)
    }

    async fn record_read(
        &self,
        id: &str,
        thread: ThreadSummary,
        mark: String,
        read: QueuedRead,
        batch: &mut ReadBatch,
        synced: &mut Synced,
    ) -> bool {
        match read {
            Ok(Ok(Some(transcript))) => {
                batch.items += transcript.items.len();
                batch.bytes += transcript_bytes(&transcript);
                batch.histories.push((thread, mark, transcript));
            }
            Ok(Ok(None)) => synced.scanned += 1,
            Ok(Err(error)) if id == "devin" && error.code == ErrorCode::AuthRequired => {
                self.set_agent_auth(id, arco_proto::AuthState::Required)
                    .await;
                synced.queue.clear();
                return false;
            }
            Ok(Err(error)) => {
                synced.failed += 1;
                if synced.failed <= 3 {
                    self.home.log(&format!(
                        "Indexing {} failed ({:?}): {error}",
                        thread.id, error.code
                    ));
                }
                synced.failures.push((thread.id, mark));
                synced.scanned += 1;
            }
            Err(_) => {
                synced.failed += 1;
                synced.failures.push((thread.id, mark));
                synced.scanned += 1;
            }
        }
        true
    }

    async fn write_and_prefetch(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        can_purge: bool,
        batch: &mut ReadBatch,
        synced: &mut Synced,
    ) -> Result<Option<(String, QueuedRead)>> {
        let id = agent.id();
        // Only disk reads are read ahead; a protocol read asks the agent itself. A batch
        // over the byte budget is written first, so it is never held beside another
        // transcript of unknown size.
        let read_ahead = !synced.protocol && batch.bytes < BATCH_BYTES;
        let next = synced
            .queue
            .last()
            .map(|(next, _)| next)
            .filter(|next| read_ahead && !self.skips_indexing(can_purge, &next.id))
            .cloned();
        match next {
            Some(next) => {
                let (written, read) = tokio::join!(
                    self.write_batch(id, batch, synced),
                    self.read_queued(registry, agent, &next, false),
                );
                written?;
                Ok(Some((next.id, read?)))
            }
            None => {
                self.write_batch(id, batch, synced).await?;
                Ok(None)
            }
        }
    }

    fn skips_indexing(&self, can_purge: bool, id: &str) -> bool {
        (can_purge && self.thread_purged(id))
            || self
                .sessions
                .get(id)
                .is_some_and(|thread| thread.defers_history_index())
    }

    async fn read_queued(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        thread: &ThreadSummary,
        protocol: bool,
    ) -> Result<QueuedRead> {
        let _guard = if protocol {
            Some(registry.enter(agent.id(), false).await?)
        } else {
            None
        };
        Ok(time::timeout(
            Duration::from_secs(30),
            self.read_for_index(agent, thread, protocol),
        )
        .await)
    }

    /// Writes every transcript of the batch in one transaction, then publishes the changes.
    async fn write_batch(
        &self,
        id: &str,
        batch: &mut ReadBatch,
        synced: &mut Synced,
    ) -> Result<()> {
        if batch.histories.is_empty() {
            return Ok(());
        }
        let ReadBatch { histories, .. } = std::mem::take(batch);
        let count = histories.len();
        // Only an open thread takes its transcript once indexed; the others are dropped as soon
        // as they are projected, so the batch is not held twice.
        let prepared: Vec<_> = histories
            .iter()
            .map(|(thread, _, _)| {
                let open = self.sessions.get(&thread.id).is_some();
                (self.overlay(thread.clone()).title, open)
            })
            .collect();
        let store = self.store.clone();
        let (changes, refreshed) = blocking(job("index", id, None), move || {
            let mut indexed = Vec::with_capacity(histories.len());
            let mut refreshed = Vec::new();
            for ((thread, mark, transcript), (title, open)) in histories.into_iter().zip(prepared) {
                let projection = Projection::try_from_history(&thread, &transcript.items)?;
                let usage = transcript.usage.clone();
                if open {
                    refreshed.push((thread.clone(), transcript));
                }
                indexed.push(IndexedHistory {
                    thread,
                    mark,
                    projection,
                    usage,
                    title,
                });
            }
            let changes = store.index_histories(&indexed)?;
            Ok((changes, refreshed))
        })
        .await?;
        for (thread, transcript) in refreshed {
            if let Some(actor) = self.sessions.get(&thread.id) {
                actor.refresh_history(self.store.get(&thread.id)?.unwrap_or(thread), transcript);
            }
        }
        self.publish_history(changes);
        synced.indexed += count;
        synced.scanned += count;
        Ok(())
    }
}
