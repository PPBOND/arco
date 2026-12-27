use super::*;
use std::path::PathBuf;

pub(crate) struct TailBatch {
    pub cursor: String,
    pub mark: String,
    pub replace: bool,
    pub more: bool,
    pub summary: ThreadSummary,
    pub hint: Option<String>,
    pub usage: arco_proto::ThreadUsage,
    pub projection: Projection,
}

impl Core {
    /// Returns None when the normal inventory must resolve ownership or source precedence.
    pub(super) async fn index_changed_rollout(
        &self,
        agent: &str,
        path: PathBuf,
    ) -> Result<Option<bool>> {
        let Some(id) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".jsonl"))
            .and_then(|s| s.get(s.len().checked_sub(36)?..))
        else {
            return Ok(None);
        };
        let location = {
            let cache = self.codex_rollouts.read().unwrap();
            let Some(c) = cache.get(agent) else {
                return Ok(None);
            };
            if !c
                .paths
                .get(id)
                .is_some_and(|paths| paths.as_slice() == std::slice::from_ref(&path))
            {
                return Ok(None);
            }
            c.roots[c.sources.get(id).copied().unwrap_or(0)].clone()
        };
        let key = format!("{agent}:{id}");
        if self.sessions.get(&key).is_some() || self.created_here(&key) || self.thread_purged(&key)
        {
            return Ok(None);
        }
        let generation = self.history_read_generation().await;
        let Some(thread) = self.store.get_catalog(&key)? else {
            return Ok(None);
        };
        if self.history_rolled_back(&thread) {
            return Ok(None);
        }
        let Some((expected, cursor)) = self.store.rollout_cursor(&key)? else {
            return Ok(None);
        };
        let read_thread = thread.clone();
        let Some(batch) = blocking(job("tail", agent, Some(&key)), move || {
            native::read_tail(&location, &path, &read_thread, cursor)
        })
        .await?
        else {
            return Ok(None);
        };
        self.commit_tail(generation, &expected, batch, false).await
    }

    /// Seed large rollouts with their first durable index so the next append needs no replay.
    pub(super) async fn seed_rollout(
        &self,
        thread: &ThreadSummary,
        mark: &str,
        generation: u64,
    ) -> Result<bool> {
        if self.sessions.get(&thread.id).is_some()
            || self.created_here(&thread.id)
            || self.history_rolled_back(thread)
        {
            return Ok(false);
        }
        let Some((root, Some(parts))) = self.codex_location(thread).await? else {
            return Ok(false);
        };
        let [path] = parts.as_slice() else {
            return Ok(false);
        };
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            return Ok(false);
        }
        let path = path.clone();
        let source = thread.clone();
        let batch = blocking(
            job("seed-rollout", &thread.agent_id, Some(&thread.id)),
            move || {
                if !path.metadata().is_ok_and(|m| m.len() >= 1 << 20) {
                    return Ok(None);
                }
                native::read_tail(&root, &path, &source, None)
            },
        )
        .await?;
        let Some(batch) = batch.filter(|b| b.mark == mark) else {
            return Ok(false);
        };
        Ok(self
            .commit_tail(generation, mark, batch, true)
            .await?
            .is_some())
    }

    async fn commit_tail(
        &self,
        generation: u64,
        expected: &str,
        batch: TailBatch,
        seed: bool,
    ) -> Result<Option<bool>> {
        let key = batch.summary.id.clone();
        let agent = batch.summary.agent_id.clone();
        let expected = expected.to_owned();
        let more = batch.more;
        let Some(_guard) = self.history_write_guard(generation).await else {
            return Ok(None);
        };
        if self.sessions.get(&key).is_some() || self.thread_purged(&key) {
            return Ok(None);
        }
        let store = self.store.clone();
        let title = self.index_title(&batch.summary).into_owned();
        let changes = blocking(job("index-tail", &agent, Some(&key)), move || {
            store.commit_rollout(&expected, batch, &title, seed)
        })
        .await?;
        if let Some(changes) = changes {
            self.publish_history(changes);
            Ok(Some(more))
        } else {
            Ok(None)
        }
    }
}
