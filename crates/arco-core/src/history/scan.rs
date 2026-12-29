use super::{
    Agent, Arc, Changes, Core, Duration, Entry, ErrorCode, FIRST_MARK_BATCH, HashMap, HashSet,
    Instant, JoinSet, Listed, MARK_BATCH, NativeMark, PastReads, Registry, Result, SETTLED, Synced,
    blocking, combined_mark, file_first_mark, insert, internal, job, list, native, record_mark,
    same_transcript, time, transcript_mark, unworded,
};
#[cfg(feature = "codex")]
use super::{CodexRollouts, is_codex};

use arco_agent_api::SessionRecord;
type KnownMarks = HashMap<String, (Option<String>, Option<String>)>;

struct Scan<'a> {
    core: &'a Core,
    id: &'a str,
    known: KnownMarks,
    past: &'a PastReads,
    synced: Synced,
    entries: HashMap<String, Entry>,
    unindexed: Vec<(String, String)>,
    #[cfg(any(feature = "claude", feature = "pi"))]
    paths: HashMap<String, std::path::PathBuf>,
    changes: Changes,
}

impl Core {
    // A partial state or protocol listing must not replace a name with a
    // guess from the first message. Only read the header on a cache miss.
    #[cfg(feature = "codex")]
    async fn codex_title(
        &self,
        agent: &str,
        thread_id: &str,
        native_id: String,
        path: std::path::PathBuf,
        current: String,
    ) -> Result<Option<String>> {
        let store = self.store.clone();
        let key = thread_id.to_owned();
        blocking(job("task-label", agent, Some(thread_id)), move || {
            if current == "Codex thread"
                && let Some(saved) = store.get(&key)?
                && saved.title != current
                && !saved.title.trim().is_empty()
            {
                return Ok(Some(saved.title));
            }
            Ok(native::rollout_task(&path, &native_id, Some(&current)))
        })
        .await
    }

    pub async fn refresh_history(self: &Arc<Self>) {
        let mut jobs = JoinSet::new();
        let registry = self.registry();
        for agent in registry.all() {
            let core = self.clone();
            let agent = Arc::clone(agent);
            let registry = registry.clone();
            jobs.spawn(async move { core.sync_agent(&registry, &agent).await });
        }
        while jobs.join_next().await.is_some() {}
        self.log_native_drift();
    }

    async fn sync_agent(&self, registry: &Registry, agent: &Arc<dyn Agent>) {
        if self.check_agent_enabled(agent.id()).is_err() {
            return;
        }
        let started = Instant::now();
        let installed = agent.snapshot().is_none_or(|info| info.installed);
        let result = match self
            .scan(registry, agent, installed, true, &PastReads::default())
            .await
        {
            Ok(mut synced) => self
                .drain(registry, agent, &mut synced, None)
                .await
                .map(|()| synced),
            Err(error) => Err(error),
        };
        match result {
            Ok(synced) => {
                if synced.indexed > 0 || synced.failed > 0 {
                    self.home.log(&format!(
                        "History {}: {} sessions, {} transcripts indexed, {} failed ({:.2?})",
                        agent.id(),
                        synced.total,
                        synced.indexed,
                        synced.failed,
                        started.elapsed()
                    ));
                }
            }
            Err(error) => self
                .home
                .log(&format!("History refresh for {}: {error}", agent.id())),
        }
    }

    /// Lists one agent's sessions, updates changed summaries and returns the transcripts that need
    /// indexing, open threads first. `protocol` allows asking the agent itself.
    pub(super) async fn scan(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        protocol: bool,
        explicit: bool,
        past: &PastReads,
    ) -> Result<Synced> {
        let id = agent.id();

        let known = self.known_marks(id).await?;
        let inventory = self.read_inventory(registry, id).await?;
        let protocol = protocol && (explicit || self.presence.snapshot().0);
        let mut synced = Synced {
            protocol,
            explicit,
            ..Synced::default()
        };
        let (list, authoritative) = self
            .list_sources(registry, agent, &inventory, &mut synced)
            .await?;
        #[cfg(feature = "codex")]
        self.cache_rollouts(
            registry,
            id,
            inventory.codex_sources,
            &inventory.files,
            &list,
        );
        let mut scan = Scan {
            core: self,
            id,
            known,
            past,
            synced,
            entries: HashMap::new(),
            unindexed: Vec::new(),
            #[cfg(any(feature = "claude", feature = "pi"))]
            paths: HashMap::new(),
            changes: Changes::default(),
        };
        scan.merge_records(list, &inventory.files)?;
        for (native_id, file) in inventory.files {
            scan.merge_file(native_id, file).await?;
        }
        scan.queue_unindexed().await?;
        scan.mark_entries(agent.history_edit_capabilities().delete_conversation == Some(true))
            .await?;
        if authoritative && !scan.known.is_empty() {
            scan.remove_missing().await?;
        }
        #[cfg(feature = "acp")]
        scan.sync_archives(registry).await?;

        #[cfg(any(feature = "claude", feature = "pi"))]
        {
            let scanned = &self.native_reads.scanned;
            let paths = std::mem::take(&mut scan.paths);
            scanned.keep(&registry.history_paths, id, paths, &scan.synced.queue);
        }
        scan.finish()
    }

    async fn read_inventory(&self, registry: &Registry, id: &str) -> Result<native::Inventory> {
        let roots = registry.history_paths.get(id).cloned().unwrap_or_default();
        let agent_id = id.to_owned();
        let cache = self.native_reads.clone();
        let inventory = blocking(job("inventory", id, None), move || {
            native::inventory(&agent_id, &roots, &cache)
        })
        .await?;
        for error in &inventory.errors {
            self.home.log(&format!("History {id}: {error}"));
        }
        Ok(inventory)
    }

    async fn known_marks(&self, id: &str) -> Result<KnownMarks> {
        let store = self.store.clone();
        let agent_id = id.to_owned();
        let stored = blocking(job("marks", id, None), move || store.marks(&agent_id)).await?;
        Ok(stored
            .into_iter()
            .map(|(id, mark, indexed)| (id, (mark, indexed)))
            .collect())
    }

    async fn list_sources(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        inventory: &native::Inventory,
        synced: &mut Synced,
    ) -> Result<(Vec<SessionRecord>, bool)> {
        let id = agent.id();
        let disk_complete = inventory.errors.is_empty();
        synced.offline = (inventory.authoritative || !inventory.files.is_empty()).then_some(true);
        let (list, authoritative) = if inventory.authoritative {
            (Vec::new(), disk_complete)
        } else if !synced.protocol {
            let page = agent.list_without_runtime().await?;
            synced.offline = Some(synced.offline.is_some() || page.is_some());
            page.map_or_else(
                || (Vec::new(), false),
                |page| {
                    let complete = arco_proto::harness_of(id) == "antigravity"
                        && inventory.antigravity_disk_scanned
                        && disk_complete
                        && !page.incomplete
                        && page.next_cursor.is_none();
                    (page.sessions, complete)
                },
            )
        } else {
            self.protocol_records(registry, agent, inventory, synced)
                .await?
        };
        Ok((list, authoritative))
    }

    async fn protocol_records(
        &self,
        registry: &Registry,
        agent: &Arc<dyn Agent>,
        inventory: &native::Inventory,
        synced: &mut Synced,
    ) -> Result<(Vec<SessionRecord>, bool)> {
        let id = agent.id();
        let disk_complete = inventory.errors.is_empty();
        let result = {
            let _guard = registry.enter(id, false).await?;
            time::timeout(Duration::from_secs(30), list(agent)).await
        };
        Ok(match result {
            Ok(Ok((list, complete))) => (
                list,
                complete
                    && disk_complete
                    && if arco_proto::harness_of(id) == "antigravity" {
                        inventory.antigravity_disk_scanned
                    } else {
                        inventory.files.is_empty()
                            && !matches!(
                                arco_proto::harness_of(id),
                                "codex" | "claude" | "deepseek"
                            )
                    },
            ),
            Ok(Err(error)) => {
                if error.code == ErrorCode::AuthRequired {
                    self.set_agent_auth(id, arco_proto::AuthState::Required)
                        .await;
                }
                if inventory.files.is_empty() && id != "deepseek" {
                    return Err(error);
                }
                synced.protocol_error = Some(error);
                (Vec::new(), false)
            }
            Err(error) if inventory.files.is_empty() && id != "deepseek" => {
                return Err(internal(error));
            }
            Err(error) => {
                synced.protocol_error = Some(internal(error));
                (Vec::new(), false)
            }
        })
    }

    #[cfg(feature = "codex")]
    fn cache_rollouts(
        &self,
        registry: &Registry,
        id: &str,
        sources: HashMap<String, usize>,
        files: &HashMap<String, native::NativeFile>,
        list: &[SessionRecord],
    ) {
        if !is_codex(id) {
            return;
        }
        let Some(paths) = registry
            .history_paths
            .get(id)
            .filter(|paths| !paths.is_empty())
        else {
            return;
        };
        let mut by_id: HashMap<_, _> = files
            .iter()
            .map(|(id, file)| (id.clone(), file.paths.clone()))
            .collect();
        for record in list {
            by_id.entry(record.native_id.clone()).or_default();
        }
        let mut cache = self.codex_rollouts.write().unwrap();
        cache.retain(|agent, _| registry.history_paths.contains_key(agent));
        cache.insert(
            id.to_owned(),
            CodexRollouts {
                roots: paths.to_owned(),
                sources,
                paths: by_id,
            },
        );
    }
}

impl Scan<'_> {
    fn merge_records(
        &mut self,
        list: Vec<SessionRecord>,
        files: &HashMap<String, native::NativeFile>,
    ) -> Result<()> {
        let id = self.id;
        for record in list {
            if id == "deepseek"
                && record.title == record.native_id
                && !files.contains_key(&record.native_id)
            {
                let thread_id = format!("{id}:{}", record.native_id);
                if self
                    .core
                    .store
                    .get(&thread_id)?
                    .is_some_and(|saved| saved.title != saved.native_id)
                {
                    continue;
                }
            }
            let mark = record_mark(&record);
            insert(&mut self.entries, id, record, false, mark);
        }
        self.synced.total = if files.is_empty() {
            self.entries.len()
        } else {
            files.len()
                + self
                    .entries
                    .values()
                    .filter(|entry| !files.contains_key(&entry.thread.native_id))
                    .count()
        };
        Ok(())
    }

    async fn merge_file(&mut self, native_id: String, file: native::NativeFile) -> Result<()> {
        let id = self.id;
        let thread_id = format!("{id}:{native_id}");
        let fallback = if id == "deepseek" {
            let fallback = self.entries.remove(&thread_id);
            if self.skip_deepseek(&thread_id, &file.mark) {
                self.synced.scanned += 1;
                return Ok(());
            }
            fallback
        } else {
            None
        };
        if arco_proto::harness_of(id) == "antigravity" && !self.entries.contains_key(&thread_id) {
            self.known.remove(&thread_id);
        }
        if let Some(entry) = self.entries.get_mut(&thread_id) {
            entry.thread.internal |= file.record.as_ref().is_some_and(|record| {
                record.internal && record.origin.as_deref() != Some("history projection")
            });
            entry.mark = if arco_proto::harness_of(id) == "antigravity" {
                file_first_mark(&entry.mark, &entry.thread, &file.mark)
            } else {
                combined_mark(&entry.mark, &unworded(&file.mark))
            };
            #[cfg(feature = "codex")]
            if is_codex(id)
                && (entry.thread.title == "Codex thread"
                    || entry.hint.is_some()
                        && entry
                            .thread
                            .preview
                            .as_deref()
                            .and_then(arco_agent_api::child_task_title)
                            .is_none())
            {
                let current = entry.thread.title.clone();
                if current == "Codex thread" {
                    entry.mark.push_str(super::WORDING);
                    if self
                        .known
                        .get(&thread_id)
                        .and_then(|m| m.0.as_deref())
                        .is_some_and(|m| m.strip_suffix("|arco").unwrap_or(m) == entry.mark)
                    {
                        return Ok(());
                    }
                }
                if let Some(record) = file
                    .record
                    .filter(|r| current == "Codex thread" && r.title != "Codex thread")
                {
                    entry.thread.title = record.title;
                } else if let Some(path) = file.paths.into_iter().next()
                    && let Some(task) = self
                        .core
                        .codex_title(id, &thread_id, native_id, path, current)
                        .await?
                {
                    entry.thread.title = task;
                }
            }
            return Ok(());
        }
        let known = self.take_known(&thread_id, &file);
        if matches!(known, Some((_, true))) {
            self.synced.scanned += 1;
            return Ok(());
        }
        // Only sessions that may still enter the queue need a copy of their path.
        #[cfg(any(feature = "claude", feature = "pi"))]
        if native::scanned::reads(id)
            && let Some(path) = file.paths.first()
        {
            self.paths.insert(native_id.clone(), path.clone());
        }
        if let Some((mark, _)) = known {
            self.unindexed.push((thread_id, mark));
        } else if let Some(record) = file.record {
            #[cfg(feature = "codex")]
            let record = if is_codex(id)
                && record.resumable
                && record.title == "Codex thread"
                && let Some(path) = file.paths.into_iter().next()
                && let Some(title) = self
                    .core
                    .codex_title(id, &thread_id, native_id, path, record.title.clone())
                    .await?
            {
                SessionRecord { title, ..record }
            } else {
                record
            };
            insert(&mut self.entries, id, record, file.archived, file.mark);
        } else if !file.paths.is_empty() {
            self.read_metadata(native_id, thread_id, file, fallback)
                .await?;
        }
        Ok(())
    }

    /// Takes an unchanged listing and says whether the transcript can be skipped as well.
    fn take_known(&mut self, thread_id: &str, file: &native::NativeFile) -> Option<(String, bool)> {
        let Some((Some(mark), indexed)) = self.known.get(thread_id) else {
            return None;
        };
        let (plain, here) = match mark.strip_suffix("|arco") {
            Some(plain) => (plain, true),
            None => (mark.as_str(), false),
        };
        if plain != file.mark {
            return None;
        }
        // A transcript is still read with the entry that comes with it, and a session that was
        // started here gets another one once Arco knows that.
        let read = indexed.as_ref() == Some(mark) || self.past.spent(thread_id, mark, &self.synced);
        if file.record.is_some() && (!read || here != self.core.created_here(thread_id)) {
            return None;
        }
        let (mark, _) = self.known.remove(thread_id)?;
        Some((mark?, read))
    }

    fn skip_deepseek(&self, thread_id: &str, mark: &str) -> bool {
        let unreadable = self
            .known
            .get(thread_id)
            .and_then(|(saved, _)| saved.as_deref())
            .and_then(|s| s.strip_prefix("unreadable:"))
            .is_some_and(|saved| saved == mark || saved.strip_suffix("|arco") == Some(mark));
        unreadable
            || self
                .core
                .sessions
                .get(thread_id)
                .is_some_and(|thread| thread.is_live())
    }

    async fn read_metadata(
        &mut self,
        native_id: String,
        thread_id: String,
        file: native::NativeFile,
        fallback: Option<Entry>,
    ) -> Result<()> {
        let id = self.id;
        let source = id.to_owned();
        let mark = file.mark;
        let paths = file.paths;
        #[cfg(feature = "codex")]
        let previous = (is_codex(id) && self.known.contains_key(&thread_id))
            .then(|| (self.core.store.clone(), thread_id.clone()));
        match blocking(job("metadata", id, Some(&thread_id)), move || {
            let record = native::file_record(&source, &paths, native_id)?;
            // A rollout can still be listed while the state database is
            // unavailable. Its first question is a fallback, never a rename.
            #[cfg(feature = "codex")]
            if let Some((store, key)) = previous
                && record
                    .as_ref()
                    .is_some_and(|r| r.parent_native_id.is_none())
                && let Some(saved) = store.get(&key)?
                && saved.title != "Codex thread"
                && !saved.title.trim().is_empty()
            {
                return Ok(record.map(|r| SessionRecord {
                    title: saved.title,
                    ..r
                }));
            }
            Ok(record)
        })
        .await
        {
            Ok(Some(record)) => insert(&mut self.entries, id, record, file.archived, mark),
            Ok(None) => {}
            Err(error) if id == "deepseek" => {
                self.synced.failed += 1;
                if self.synced.failed <= 3 {
                    self.core
                        .home
                        .log(&format!("Reading {thread_id} metadata: {error}"));
                }
                let failed_mark = format!("unreadable:{mark}");
                if let Some(thread) = self.core.store.get(&thread_id)? {
                    self.entries.insert(
                        thread_id,
                        Entry {
                            thread,
                            hint: None,
                            mark: failed_mark,
                        },
                    );
                } else if let Some(mut fallback) = fallback {
                    fallback.mark = failed_mark;
                    self.entries.insert(thread_id, fallback);
                }
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn finish(self) -> Result<Synced> {
        self.core.publish_history(self.changes);
        let mut synced = self.synced;
        synced.queue.sort_by_cached_key(|(thread, _)| {
            (
                self.core.sessions.get(&thread.id).is_some(),
                thread.updated_at,
            )
        });
        Ok(synced)
    }
    async fn queue_unindexed(&mut self) -> Result<()> {
        let id = self.id;
        let unindexed = std::mem::take(&mut self.unindexed);
        if !unindexed.is_empty() {
            // Summaries of known transcripts that still need indexing, read in one pass on the
            // blocking pool: each read waits for the index writer.
            let store = self.core.store.clone();
            self.synced.queue.extend(
                blocking(job("unindexed", id, None), move || {
                    let mut queued = Vec::with_capacity(unindexed.len());
                    for (thread_id, mark) in unindexed {
                        if let Some(thread) = store.get(&thread_id)? {
                            queued.push((thread, mark));
                        }
                    }
                    Ok(queued)
                })
                .await?,
            );
        }
        Ok(())
    }

    async fn mark_entries(&mut self, can_purge: bool) -> Result<()> {
        let id = self.id;
        let entries = std::mem::take(&mut self.entries);
        let mut entries: Vec<_> = entries.into_values().collect();
        entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.thread.updated_at));
        let mut listed = Vec::with_capacity(entries.len());
        for mut entry in entries {
            if self.core.created_here(&entry.thread.id) {
                entry.thread.source = arco_proto::ThreadSource::Arco;
                entry.thread.internal = false;
                entry.mark.push_str("|arco");
            }
            let (mark, indexed) = self.known.remove(&entry.thread.id).unwrap_or_default();
            let load = self.past.loads.get(&entry.thread.id);
            if mark.is_some() && load.is_some_and(|load| load.explains(entry.thread.updated_at)) {
                self.synced.scanned += 1;
                continue;
            }
            listed.push(Listed {
                changed: mark.as_ref() != Some(&entry.mark),
                entry,
                indexed,
            });
        }
        let purged = self
            .core
            .mark_listed(id, can_purge, &listed, &mut self.changes)
            .await?;
        let now = crate::now();
        let recent = now - crate::links::LAUNCH_WINDOW;
        if listed.iter().any(|Listed { entry, changed, .. }| {
            *changed
                && entry.thread.created_at.is_some_and(|at| at >= recent)
                && crate::links::may_be_scripted(&entry.thread)
        }) && self.core.sessions.observe_launches()
        {
            self.core.index_requested.notify_one();
        }
        for Listed { entry, indexed, .. } in listed {
            // An agent can list the end of a command later than its file shows the command, so
            // while a conversation is in progress its entry counts as well.
            let settled = entry.thread.updated_at < now.saturating_sub(SETTLED);
            let read = indexed.is_some_and(|indexed| {
                same_transcript(&indexed, &entry.mark)
                    || settled && transcript_mark(&indexed) == transcript_mark(&entry.mark)
            });
            if purged.contains(&entry.thread.id)
                || entry.mark.starts_with("unreadable:")
                || read
                || self.past.spent(&entry.thread.id, &entry.mark, &self.synced)
            {
                self.synced.scanned += 1;
            } else {
                self.synced.queue.push((entry.thread, entry.mark));
            }
        }
        Ok(())
    }

    async fn remove_missing(&mut self) -> Result<()> {
        let id = self.id;
        let store = self.core.store.clone();
        let removed: Vec<_> = std::mem::take(&mut self.known)
            .into_keys()
            .filter(|id| self.core.sessions.get(id).is_none())
            .collect();
        if !removed.is_empty() {
            let removed = blocking(job("remove", id, None), move || store.remove(removed)).await?;
            self.changes.upserted.extend(removed.upserted);
            self.changes.removed.extend(removed.removed);
        }
        Ok(())
    }

    #[cfg(feature = "acp")]
    async fn sync_archives(&mut self, registry: &Registry) -> Result<()> {
        let id = self.id;
        if id != "deepseek" {
            return Ok(());
        }
        let Some(root) = registry
            .history_paths
            .get(id)
            .and_then(|paths| paths.first())
        else {
            return Ok(());
        };
        let root = root.to_owned();
        let store = self.core.store.clone();
        let archive_changes = blocking(job("archive", id, None), move || {
            native::deepseek::archives(&root).map_or_else(
                || Ok(Vec::new()),
                |archived| store.sync_deepseek_archive(&archived),
            )
        })
        .await?;
        let changed_ids: HashSet<_> = archive_changes
            .iter()
            .map(|summary| summary.id.as_str())
            .collect();
        self.changes
            .upserted
            .retain(|summary| !changed_ids.contains(summary.id.as_str()));
        self.changes.upserted.extend(archive_changes);
        Ok(())
    }
}

impl Core {
    /// Lists one session that its agent has just started. It has no mark of a store yet, so the
    /// next scan takes it for a changed one and reads it.
    pub(crate) async fn list_child(&self, id: &str, record: SessionRecord) -> Result<()> {
        let mut entries = HashMap::new();
        insert(&mut entries, id, record, false, "new".into());
        let listed: Vec<_> = entries
            .into_values()
            .map(|entry| Listed {
                entry,
                indexed: None,
                changed: true,
            })
            .collect();
        self.mark_listed(id, true, &listed, &mut Changes::default())
            .await?;
        Ok(())
    }

    /// Writes changed listings in batches and publishes each batch. Returns the purged threads
    /// that were skipped.
    async fn mark_listed(
        &self,
        id: &str,
        can_purge: bool,
        listed: &[Listed],
        changes: &mut Changes,
    ) -> Result<HashSet<String>> {
        let mut purged = HashSet::new();
        // Collected first: an iterator adapter held across an await makes the future not `Send`.
        let changed: Vec<&Listed> = listed.iter().filter(|listed| listed.changed).collect();
        let mut size = FIRST_MARK_BATCH;
        let mut start = 0;
        while start < changed.len() {
            let _history_guard = if can_purge {
                Some(self.history_edits.read().await)
            } else {
                None
            };
            let end = changed.len().min(start + size);
            let mut marks = Vec::with_capacity(end - start);
            for Listed { entry, indexed, .. } in &changed[start..end] {
                if can_purge && self.thread_purged(&entry.thread.id) {
                    purged.insert(entry.thread.id.clone());
                    continue;
                }
                let mut thread = entry.thread.clone();
                let (title, delegated) = self.home.read_state(|state| {
                    let overlay = state.threads.get(&thread.id);
                    (
                        overlay
                            .and_then(|o| o.title.as_ref())
                            .unwrap_or(&thread.title)
                            .clone(),
                        overlay.and_then(|o| {
                            Some((o.delegated_parent.clone()?, o.delegated_call.clone()))
                        }),
                    )
                });
                if let Some((id, call_id)) = delegated {
                    thread.parent = Some(arco_proto::ThreadParent {
                        call_id,
                        ..arco_proto::ThreadParent::delegated(id)
                    });
                    thread.preview = None;
                }
                let indexed = indexed.as_deref();
                marks.push(NativeMark {
                    indexed: indexed.is_some_and(|at| same_transcript(at, &entry.mark)),
                    thread,
                    hint: entry.hint.clone(),
                    mark: entry.mark.clone(),
                    title,
                });
            }
            start = end;
            size = MARK_BATCH;
            if marks.is_empty() {
                continue;
            }
            let store = self.store.clone();
            let updated = blocking(job("mark", id, None), move || store.mark_many(&marks)).await?;
            changes.upserted.extend(updated.upserted);
            if id != "deepseek" {
                self.publish_history(std::mem::take(changes));
            }
        }
        Ok(purged)
    }
}
