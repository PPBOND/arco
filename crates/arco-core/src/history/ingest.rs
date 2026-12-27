use super::{
    Agent, Arc, BATCH_BYTES, BATCH_ITEMS, BATCH_THREADS, Core, Duration, ErrorCode, IndexedHistory,
    Instant, Load, Projection, QueuedRead, ReadBatch, Registry, Result, Synced, ThreadSummary,
    blocking, job, time, transcript_bytes,
};

#[cfg(feature = "pi")]
pub(super) mod pi;

enum DrainStep {
    Skipped,
    Recorded,
    Stop,
}

#[derive(Default)]
struct ReadWindow {
    batch: ReadBatch,
    prefetched: Option<(String, QueuedRead, Option<u64>)>,
    /// The history edit generation the batch was read under, for an agent that edits history.
    /// Transcripts are read without the edit lock, so a rollback never waits for a long read.
    generation: Option<u64>,
}

impl ReadWindow {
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
                self.write_batch(id, &mut window.batch, window.generation, synced)
                    .await?;
                self.progress(id, synced.scanned, synced.total, false);
                return Ok(());
            }
            if synced.protocol && !synced.explicit && !self.presence.snapshot().0 {
                return self
                    .write_batch(id, &mut window.batch, window.generation, synced)
                    .await;
            }
            first = false;
            match self
                .ingest_next(registry, agent, can_purge, guarded, &mut window, synced)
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
        self.write_batch(id, &mut window.batch, window.generation, synced)
            .await?;
        self.progress(id, synced.total, synced.total, true);
        Ok(())
    }

    async fn read_generation(&self, guarded: bool) -> Option<u64> {
        if guarded {
            Some(self.history_read_generation().await)
        } else {
            None
        }
    }

    async fn ingest_next(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        can_purge: bool,
        guarded: bool,
        window: &mut ReadWindow,
        synced: &mut Synced,
    ) -> Result<DrainStep> {
        let (thread, mark) = synced.queue.pop().unwrap();
        if self.skips_indexing(can_purge, &thread.id) {
            synced.scanned += 1;
            return Ok(DrainStep::Skipped);
        }
        #[cfg(feature = "codex")]
        if guarded
            && !synced.protocol
            && super::is_codex(agent.id())
            && self
                .seed_rollout(&thread, &mark, self.history_read_generation().await)
                .await?
        {
            window.prefetched.take();
            synced.indexed += 1;
            synced.scanned += 1;
            return Ok(DrainStep::Recorded);
        }
        #[cfg(feature = "pi")]
        if agent.id() == "pi"
            && !synced.protocol
            && synced.queue.is_empty()
            && window.batch.histories.is_empty()
            && window.prefetched.is_none()
            && self.index_pi(registry, &thread, &mark).await?
        {
            synced.indexed += 1;
            synced.scanned += 1;
            return Ok(DrainStep::Recorded);
        }
        let (read, generation) = match window.prefetched.take() {
            Some((read_id, read, generation)) if read_id == thread.id => (read, generation),
            _ => {
                let generation = self.read_generation(guarded).await;
                let began = crate::now();
                let read = self
                    .read_queued(registry, agent, &thread, synced.protocol)
                    .await?;
                if synced.protocol
                    && let Ok(Ok(Some(transcript))) = &read
                {
                    let load = Load::new(transcript, began);
                    synced.loads.push((thread.id.clone(), load));
                }
                (read, generation)
            }
        };
        if let Some(generation) = generation
            && self.history_read_generation().await != generation
        {
            // Retry this read before prefetching the next transcript under a new generation.
            synced.queue.push((thread, mark));
            return Ok(DrainStep::Skipped);
        }
        if window.generation != generation {
            // Reads from both sides of an edit never share a batch.
            self.write_batch(agent.id(), &mut window.batch, window.generation, synced)
                .await?;
            window.generation = generation;
        }
        if !self
            .record_read(agent.id(), thread, mark, read, &mut window.batch, synced)
            .await
        {
            return Ok(DrainStep::Stop);
        }
        if window.full() || synced.queue.is_empty() {
            window.prefetched = self
                .write_and_prefetch(registry, agent, can_purge, guarded, window, synced)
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
            Ok(Ok(None)) => {
                synced.scanned += 1;
                // The scan found no file either, so another mark comes with anything to read. A
                // rollback is no such mark.
                if !synced.protocol
                    && self.lists_no_rollout(&thread)
                    && !self.history_rolled_back(&thread)
                {
                    synced.empty.push((thread.id, mark));
                }
            }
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
        guarded: bool,
        window: &mut ReadWindow,
        synced: &mut Synced,
    ) -> Result<Option<(String, QueuedRead, Option<u64>)>> {
        let id = agent.id();
        let (batch, generation) = (&mut window.batch, window.generation);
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
                let next_generation = self.read_generation(guarded).await;
                let (written, read) = tokio::join!(
                    self.write_batch(id, batch, generation, synced),
                    self.read_queued(registry, agent, &next, false),
                );
                written?;
                Ok(Some((next.id, read?, next_generation)))
            }
            None => {
                self.write_batch(id, batch, generation, synced).await?;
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

    /// Writes every transcript of the batch in one transaction, then publishes the changes. A
    /// batch read under `generation` is written only if no history edit began or ended since;
    /// otherwise its transcripts go back to the queue to be read again.
    pub(super) async fn write_batch(
        &self,
        id: &str,
        batch: &mut ReadBatch,
        generation: Option<u64>,
        synced: &mut Synced,
    ) -> Result<()> {
        if batch.histories.is_empty() {
            return Ok(());
        }
        let ReadBatch { mut histories, .. } = std::mem::take(batch);
        // A conversation that was opened in the meantime needs all of its history.
        let opened = histories.extract_if(.., |(thread, _, transcript)| {
            transcript.brief && self.shows_history(&thread.id)
        });
        let opened = opened.map(|(thread, mark, _)| (thread, mark));
        synced.queue.extend(opened);
        let count = histories.len();
        // Only an open thread takes its transcript once indexed; the others are dropped as soon
        // as they are projected, so the batch is not held twice.
        let prepared: Vec<_> = histories
            .iter()
            .map(|(thread, _, transcript)| {
                let open = !transcript.brief && self.sessions.get(&thread.id).is_some();
                (self.index_title(thread).into_owned(), open)
            })
            .collect();
        let store = self.store.clone();
        let (indexed, refreshed) = blocking(job("project", id, None), move || {
            let mut indexed = Vec::with_capacity(histories.len());
            let mut refreshed = Vec::new();
            for ((thread, mark, transcript), (title, open)) in histories.into_iter().zip(prepared) {
                let mut projection = Projection::try_from_history(&thread, &transcript.items)?;
                projection.refused = super::stopped_by_refusal(&thread, &transcript);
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
            Ok((indexed, refreshed))
        })
        .await?;
        let _edit_guard = match generation {
            Some(generation) => match self.history_write_guard(generation).await {
                Some(guard) => Some(guard),
                None => {
                    let stale = indexed
                        .into_iter()
                        .map(|history| (history.thread, history.mark));
                    synced.queue.extend(stale);
                    return Ok(());
                }
            },
            None => None,
        };
        let changes = blocking(job("index", id, None), move || {
            store.index_histories(&indexed)
        })
        .await?;
        for (thread, transcript) in refreshed {
            if let Some(actor) = self.sessions.get(&thread.id) {
                actor.show_indexed(self.store.get(&thread.id)?.unwrap_or(thread), transcript);
            }
        }
        self.publish_history(changes);
        synced.indexed += count;
        synced.scanned += count;
        Ok(())
    }
}
