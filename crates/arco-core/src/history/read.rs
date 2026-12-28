#[cfg(feature = "acp")]
use super::ErrorCode;
#[cfg(any(feature = "codex", feature = "acp"))]
use super::blocking;
#[cfg(any(feature = "codex", feature = "acp", feature = "claude", feature = "pi"))]
use super::native;
use super::{
    Agent, Arc, Core, Duration, Path, Result, ThreadItemsResult, ThreadSummary, Transcript,
    internal, is_codex, job, time,
};
#[cfg(feature = "codex")]
use super::{CodexLocation, blocking_history, thread_home};

impl Core {
    /// Without `allow_protocol` only what is on disk is read, and no agent starts.
    pub(crate) async fn read_for_index(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        arco_agent_api::blocking::context(
            job("read-for-index", agent.id(), Some(&summary.id)),
            self.read_index_inner(agent, summary, allow_protocol),
        )
        .await
    }

    async fn read_index_inner(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        #[cfg(feature = "acp")]
        if agent.id() == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if matches!(snapshot, Ok(Some(_))) || !allow_protocol {
                return snapshot;
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Ok(transcript) => Ok(Some(transcript)),
                Err(error) if error.code == ErrorCode::NotResumable => snapshot,
                Err(error) => Err(error),
            };
        }
        if agent.id() == "devin" && agent.process_auth() != Some(arco_proto::AuthState::Ok) {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        #[cfg(any(feature = "claude", feature = "pi"))]
        if native::scanned::reads(agent.id())
            && (super::is_claude(agent.id()) || !self.history_rolled_back(summary))
            && let Some(transcript) = self.read_scanned(summary).await?
        {
            return Ok(Some(transcript));
        }
        if super::is_claude(agent.id()) {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        if allow_protocol {
            return self.read_history_items(agent, summary).await.map(Some);
        }
        if self.history_rolled_back(summary) {
            return Ok(None);
        }
        #[cfg(feature = "codex")]
        if is_codex(agent.id()) {
            if from_desktop_catalog(summary) {
                return Ok(Some(Transcript::default()));
            }
            // An open conversation shows what is read here.
            let open = self.shows_history(&summary.id);
            return self.read_codex_store(summary, !open).await;
        }
        agent.read_without_runtime(&summary.native_id).await
    }

    /// Reads a session from where the last scan of its account found it.
    #[cfg(any(feature = "claude", feature = "pi"))]
    async fn read_scanned(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        let agent = summary.agent_id.clone();
        let Some(roots) = self.registry().history_paths.get(&agent).cloned() else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let reads = self.native_reads.clone();
        super::blocking(job("read", &agent, Some(&summary.id)), move || {
            reads.scanned.read(&agent, &roots, &id)
        })
        .await
    }

    #[cfg(feature = "acp")]
    async fn read_deepseek_store(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        if summary.agent_id != "deepseek" {
            return Ok(None);
        }
        let Some(root) = self
            .registry()
            .history_paths
            .get("deepseek")
            .and_then(|paths| paths.first())
            .cloned()
        else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let cwd = summary.cwd.clone();
        blocking(job("read", "deepseek", Some(&summary.id)), move || {
            native::deepseek::read(&root, &id, cwd.as_deref().map(Path::new))
        })
        .await
    }

    #[cfg(feature = "codex")]
    pub(super) async fn codex_location(
        &self,
        summary: &ThreadSummary,
    ) -> Result<Option<CodexLocation>> {
        let agent = summary.agent_id.as_str();
        let id = summary.native_id.as_str();
        let registry = self.registry();
        let Some(roots) = registry
            .history_paths
            .get(agent)
            .filter(|roots| !roots.is_empty())
        else {
            return Ok(None);
        };
        {
            let cache = self.codex_rollouts.read().unwrap();
            if let Some(cache) = cache.get(agent).filter(|cache| cache.roots == *roots)
                && let Some(parts) = cache.paths.get(id)
            {
                let index = cache.sources.get(id).copied().unwrap_or(0);
                return Ok(Some((roots[index].clone(), Some(parts.clone()))));
            }
        }
        let mut root = roots[0].clone();
        if roots.len() > 1 {
            let homes = roots.clone();
            let native_id = id.to_owned();
            if let Some(owner) = blocking_history(
                self.history_reads.clone(),
                job("locate", agent, Some(id)),
                move || thread_home(&homes, &native_id),
            )
            .await?
            {
                root = owner;
            }
        }
        Ok(Some((root, None)))
    }

    /// Whether Codex lists a conversation of which the last scan found no file.
    pub(super) fn lists_no_rollout(&self, summary: &ThreadSummary) -> bool {
        #[cfg(feature = "codex")]
        {
            let known = self.codex_rollouts.read().unwrap();
            let paths = known.get(&summary.agent_id).map(|known| &known.paths);
            paths
                .and_then(|paths| paths.get(&summary.native_id))
                .is_some_and(Vec::is_empty)
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = summary;
            false
        }
    }

    /// Whether a conversation was given this tool of its client when it was created, or when the
    /// one was that it is a copy of. Codex takes such a tool at no other time.
    pub(crate) async fn has_client_tool(
        &self,
        summary: &ThreadSummary,
        tool: &'static str,
    ) -> bool {
        #[cfg(feature = "codex")]
        if let Ok(Some((root, parts))) = self.codex_location(summary).await {
            let id = summary.native_id.clone();
            let profile = arco_proto::is_added_agent(&summary.agent_id);
            let read = move || native::codex_has_tool(&root, &id, parts, profile, tool);
            let job = job("tools", &summary.agent_id, Some(&summary.id));
            let found = blocking_history(self.history_reads.clone(), job, read).await;
            return found.unwrap_or_default();
        }
        let _ = (summary, tool);
        false
    }

    #[cfg(feature = "codex")]
    async fn read_codex_store(
        &self,
        summary: &ThreadSummary,
        for_index: bool,
    ) -> Result<Option<Transcript>> {
        let Some((root, paths)) = self.codex_location(summary).await? else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let profile = arco_proto::is_added_agent(&summary.agent_id);
        let cache = self.native_reads.clone();
        let mut stored = blocking_history(
            self.history_reads.clone(),
            job("read", &summary.agent_id, Some(&id)),
            move || native::codex_fallback(&root, &id, paths, profile, &cache.codex, for_index),
        )
        .await?;
        if !for_index && let Some(history) = &mut stored {
            self.show_codex_task(summary, history).await;
        }
        Ok(stored)
    }

    #[cfg(feature = "codex")]
    pub(super) async fn history_projection(
        &self,
        summary: &ThreadSummary,
    ) -> Option<CodexLocation> {
        if !is_codex(&summary.agent_id) || summary.live || self.history_rolled_back(summary) {
            return None;
        }
        self.codex_location(summary).await.ok()?
    }

    /// A page of an open conversation. Its items have the numbers of a whole read.
    pub(crate) async fn read_history_page(
        &self,
        summary: &ThreadSummary,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> Option<ThreadItemsResult> {
        self.read_codex_page(summary, before, limit, defer, true)
            .await
    }

    /// The same for one that is not open, of which some can only be opened as a whole.
    pub(crate) async fn read_closed_page(
        &self,
        summary: &ThreadSummary,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> Option<ThreadItemsResult> {
        if from_desktop_catalog(summary) {
            return None;
        }
        self.read_codex_page(summary, before, limit, defer, false)
            .await
    }

    async fn read_codex_page(
        &self,
        summary: &ThreadSummary,
        before: u64,
        limit: usize,
        defer: bool,
        open: bool,
    ) -> Option<ThreadItemsResult> {
        #[cfg(feature = "codex")]
        {
            let at = native::PageAt {
                before,
                limit,
                defer,
                open,
            };
            let mut page = self
                .with_projection("page", summary, move |cache, root, id, files, store| {
                    cache.numbered_page(root, id, files, store, at)
                })
                .await?;
            // Native child pages count rollout lines from one. The first line is session_meta.
            if !page.has_more
                && page.items.first().is_some_and(|item| {
                    item.ordinal > 1
                        && !matches!(item.kind, arco_proto::ItemKind::UserMessage { .. })
                })
                && let Some(task) = self.codex_task(summary).await
            {
                page.items.insert(0, task);
            }
            Some(page)
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, before, limit, defer, open);
            None
        }
    }

    pub(crate) async fn find_history_projection(
        &self,
        summary: &ThreadSummary,
        query: &str,
    ) -> Option<arco_proto::rpc::ThreadFindResult> {
        #[cfg(feature = "codex")]
        {
            let query = query.to_owned();
            self.with_projection("find", summary, move |cache, root, id, files, store| {
                cache.find_numbered(root, id, files, store, &query)
            })
            .await
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, query);
            None
        }
    }

    /// The number for a place that the ledger noted at the time `noted`, if that is one of a line
    /// in a file of Codex.
    pub(crate) async fn number_of_line(
        &self,
        summary: &ThreadSummary,
        place: u64,
        noted: i64,
    ) -> Option<u64> {
        #[cfg(feature = "codex")]
        {
            self.with_projection("place", summary, move |cache, root, id, files, store| {
                cache.number_of_line(root, id, files, store, (place, noted))
            })
            .await
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, place, noted);
            None
        }
    }

    /// Reads from the items that Codex has prepared of a conversation.
    #[cfg(feature = "codex")]
    async fn with_projection<T: Send + 'static>(
        &self,
        what: &'static str,
        summary: &ThreadSummary,
        read: impl FnOnce(
            &native::ProjectionCache,
            &Path,
            (&str, bool),
            &[std::path::PathBuf],
            &native::StoreCache,
        ) -> Result<Option<T>>
        + Send
        + 'static,
    ) -> Option<T> {
        let (root, parts) = self.history_projection(summary).await?;
        let id = summary.native_id.clone();
        let cache = self.projections.clone();
        let native = self.native_reads.clone();
        let profile = arco_proto::is_added_agent(&summary.agent_id);
        // Codex does not let users go on with the children that it starts itself.
        let plain = summary.parent.is_none() && summary.resumable;
        blocking_history(
            self.history_reads.clone(),
            job(what, &summary.agent_id, Some(&summary.id)),
            move || {
                let files = native::codex_files(&root, &id, parts, profile)?;
                read(&cache, &root, (&id, plain), &files, &native.codex)
            },
        )
        .await
        .ok()
        .flatten()
    }

    pub(crate) async fn fetch_projection_usage(
        &self,
        summary: &ThreadSummary,
    ) -> Option<arco_proto::ThreadUsage> {
        #[cfg(feature = "codex")]
        {
            // Acquire this before the shared reader gate. Two background
            // scans must never occupy both slots needed by a page open.
            let scan = self.usage_scans.clone().acquire_owned().await.ok()?;
            let (root, parts) = self.history_projection(summary).await?;
            let native_id = summary.native_id.clone();
            let profile = arco_proto::is_added_agent(&summary.agent_id);
            let cache = self.native_reads.clone();
            let usage = blocking_history(
                self.history_reads.clone(),
                job("usage", &summary.agent_id, Some(&summary.id)),
                move || {
                    let _scan = scan;
                    native::codex_usage(&root, &native_id, parts, profile, &cache.codex)
                },
            )
            .await
            .ok()?;
            if usage == arco_proto::ThreadUsage::default() {
                return None;
            }
            let _history_guard = self.history_edits.read().await;
            if self.thread_purged(&summary.id) {
                return None;
            }
            let store = self.store.clone();
            let id = summary.id.clone();
            blocking(
                job("remember-usage", &summary.agent_id, Some(&summary.id)),
                move || store.remember_history_usage(&id, usage),
            )
            .await
            .ok()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = summary;
            None
        }
    }

    /// A native Codex child can get an encrypted NEW_TASK. Show the parent's public spawn call
    /// under its own identity, without interpreting the letter or sending anything to the child.
    async fn codex_task(&self, child: &ThreadSummary) -> Option<arco_proto::Item> {
        use arco_proto::{ContentBlock, Item, ItemKind, LinkConfidence, MessageSource};

        let link = child.parent.as_ref()?;
        let (agent, parent) = link.thread_id.split_once(':')?;
        if link.delegated
            || link.confidence != LinkConfidence::Exact
            || !is_codex(agent)
            || agent != child.agent_id
            || parent.is_empty()
            || parent == child.native_id
            || child.live
            || from_desktop_catalog(child)
            || self.check_thread_visible(&link.thread_id).is_err()
            || self.thread_purged(&link.thread_id)
        {
            return None;
        }
        let (id, ts, text) = match self.live_spawn(child) {
            Some(spawn) => spawn,
            #[cfg(feature = "codex")]
            None => {
                let (root, _) = self.history_projection(child).await?;
                let (parent, id) = (parent.to_owned(), child.native_id.clone());
                let cache = self.projections.clone();
                let job = job("spawn", agent, Some(&id));
                blocking_history(self.history_reads.clone(), job, move || {
                    cache.stored_spawn(&root, &parent, &id)
                })
                .await
                .ok()??
            }
            #[cfg(not(feature = "codex"))]
            None => return None,
        };
        if id.is_empty()
            || text.trim().is_empty()
            || link.call_id.as_ref().is_some_and(|call| *call != id)
        {
            return None;
        }
        Some(Item {
            id: format!("codex-spawn:{id}"),
            ordinal: 1,
            ts,
            turn_id: None,
            kind: ItemKind::UserMessage {
                content: vec![ContentBlock::Text { text }],
                from: Some(MessageSource::Parent {
                    thread_id: link.thread_id.clone(),
                }),
            },
        })
    }

    async fn show_codex_task(&self, summary: &ThreadSummary, history: &mut Transcript) {
        if !matches!(
            history.items.first().map(|i| &i.kind),
            Some(arco_proto::ItemKind::UserMessage { .. })
        ) && let Some(task) = self.codex_task(summary).await
        {
            history.items.insert(
                0,
                arco_agent_api::ItemDraft {
                    id: task.id,
                    ts: task.ts,
                    turn_id: None,
                    kind: task.kind,
                },
            );
        }
    }

    pub(crate) async fn read_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        if self.history_rolled_back(summary) {
            return self.read_authoritative_history_items(agent, summary).await;
        }
        #[cfg(feature = "acp")]
        if summary.agent_id == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if let Ok(Some(transcript)) = snapshot {
                return Ok(transcript);
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Err(error) if summary.resumable && error.code == ErrorCode::NotResumable => {
                    if let Err(error) = snapshot {
                        self.home
                            .log(&format!("Reading {} history: {error}", summary.id));
                    }
                    Ok(native::deepseek::unavailable())
                }
                result => result,
            };
        }
        if is_codex(agent.id()) && from_desktop_catalog(summary) {
            return Ok(Transcript::default());
        }
        #[cfg(feature = "codex")]
        let local = if is_codex(agent.id()) && !summary.live {
            match self.read_codex_store(summary, false).await {
                Ok(Some(transcript)) => return Ok(transcript),
                result => result,
            }
        } else {
            Ok(None)
        };
        let mut result = self.read_authoritative_history_items(agent, summary).await;
        #[cfg(feature = "codex")]
        if is_codex(agent.id())
            && result
                .as_ref()
                .map_or(true, |transcript| transcript.items.is_empty())
        {
            let local = if summary.live {
                self.read_codex_store(summary, false).await
            } else {
                local
            };
            if let Some(transcript) = local? {
                return Ok(transcript);
            }
        }
        if is_codex(agent.id())
            && let Ok(history) = &mut result
        {
            self.show_codex_task(summary, history).await;
        }
        result
    }

    /// Whether the user went back in a conversation here, and only its agent knows what is left.
    pub(super) fn history_rolled_back(&self, summary: &ThreadSummary) -> bool {
        let went_back = self.home.read_state(|state| {
            state
                .threads
                .get(&summary.id)
                .is_some_and(|overlay| overlay.history_rolled_back)
        });
        went_back && !self.files_tell(summary)
    }

    /// Codex writes on in another file, which says how much of the one before still counts.
    fn files_tell(&self, summary: &ThreadSummary) -> bool {
        #[cfg(feature = "codex")]
        {
            let known = self.codex_rollouts.read().unwrap();
            let paths = known.get(&summary.agent_id).map(|known| &known.paths);
            paths
                .and_then(|paths| paths.get(&summary.native_id))
                .is_some_and(|files| native::codex_went_back(files))
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = summary;
            false
        }
    }

    pub(crate) async fn read_authoritative_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        let read = arco_agent_api::blocking::context(
            job("native-read", agent.id(), Some(&summary.id)),
            agent.read(&summary.native_id, summary.cwd.as_deref().map(Path::new)),
        );
        if is_codex(agent.id()) {
            return time::timeout(Duration::from_secs(8), read)
                .await
                .map_err(internal)
                .and_then(std::convert::identity);
        }
        let transcript = read.await?;
        #[cfg(feature = "acp")]
        if transcript.replayed {
            return self.keep_history(&summary.id, transcript).await;
        }
        Ok(transcript)
    }
}

/// Such a conversation is only listed, and its messages are elsewhere.
fn from_desktop_catalog(summary: &ThreadSummary) -> bool {
    let origin = summary.origin.as_deref();
    origin.is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
}
