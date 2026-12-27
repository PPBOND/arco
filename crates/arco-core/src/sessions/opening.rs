use super::last_turn::{forget_outdated, prompted_at};
use super::{
    AgentError, Arc, Core, ItemKind, Result, Thread, ThreadEvent, ThreadFindParams,
    ThreadFindResult, ThreadItemsParams, ThreadItemsResult, ThreadOpenResult, ThreadRawParams,
    ThreadRawResult, ThreadSource, ThreadStatus, ThreadUsage, Timeline, ToolContent, ToolStatus,
    bad_request, handoff_item, internal, new_summary, page_limit, project_handoff, split_id,
};
use crate::not_found;
use crate::transcript::page::{ToolOutput, summarize_tools};
use arco_proto::rpc::{FilePreviewContent, ThreadImageParams};

impl Core {
    pub async fn open_thread(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
    ) -> Result<ThreadOpenResult> {
        Ok(self.open(id, limit).await?.0)
    }

    pub(crate) async fn open(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
    ) -> Result<(ThreadOpenResult, Arc<Thread>)> {
        self.open_with_output(id, limit, false).await
    }

    pub(crate) async fn open_with_output(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
        output: impl Into<ToolOutput>,
    ) -> Result<(ThreadOpenResult, Arc<Thread>)> {
        let (snapshot, thread, _watch) = self.open_for_subscription(id, limit, output).await?;
        Ok((snapshot, thread))
    }

    pub(crate) async fn open_for_subscription(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
        output: impl Into<ToolOutput>,
    ) -> Result<(
        ThreadOpenResult,
        Arc<Thread>,
        Option<super::follow::ChildWatch>,
    )> {
        self.check_thread_visible(id)?;
        let output = output.into();
        let watch = self.follow_child(id).await;
        let (snapshot, thread) = if let Some(paged) = self.open_paged(id, limit, output).await? {
            paged
        } else {
            let thread = match self.open_kept(id).await? {
                Some(thread) => thread,
                None => self.thread(id).await.inspect_err(|error| {
                    self.home
                        .log(&format!("Opening {id} failed ({:?}): {error}", error.code));
                })?,
            };
            (
                thread.snapshot_with_page(limit, None, output, false),
                thread,
            )
        };
        let mut snapshot = self.with_current_options(snapshot).await?;
        if let Some(activity) = self.inspect_child(&snapshot.thread).await {
            activity.apply_summary(&mut snapshot.thread);
            activity.apply_options(&mut snapshot.options);
            let mut state = thread.state.lock().unwrap();
            if state.session.is_none() {
                activity.apply_input(&mut state.summary);
            }
        }
        Ok((snapshot, thread, watch))
    }

    /// A history-only actor can predate agent detection or start with just a
    /// page of items. Resolve the same versioned options for display and send
    /// without installing cached values into a live session.
    pub(crate) async fn with_current_options(
        self: &Arc<Self>,
        mut snapshot: ThreadOpenResult,
    ) -> Result<ThreadOpenResult> {
        if !snapshot.thread.live {
            let core = self.clone();
            snapshot = tokio::task::spawn_blocking(move || {
                let (cached, _) = core.cached_thread_options(&snapshot.thread);
                snapshot.options = cached.options;
                snapshot.commands = cached.commands;
                snapshot
            })
            .await
            .map_err(internal)?;
        }
        arco_agent_api::normalize_option_danger(&mut snapshot.options);
        Ok(snapshot)
    }

    /// Takeover preparation must not fall through to Agent::read or prepare_options.
    /// An idle non-paged source must have been opened explicitly by the desktop.
    pub(crate) async fn preview_owner(self: &Arc<Self>, id: &str) -> Result<Arc<Thread>> {
        self.check_thread_visible(id)?;
        if let Some(thread) = self.sessions.get(id) {
            return Ok(thread);
        }
        self.open_paged(id, Some(1), ToolOutput::Deferred)
            .await?
            .map(|(_, t)| t)
            .ok_or_else(|| bad_request("Open this conversation before switching models"))
    }

    pub(crate) async fn handoff_sample(
        self: &Arc<Self>,
        id: &str,
        limit: usize,
        early: bool,
    ) -> Result<ThreadOpenResult> {
        self.check_thread_visible(id)?;
        let key = id.to_owned();
        let core = self.clone();
        let (mut snapshot, paged) =
            tokio::task::spawn_blocking(move || core.handoff_snapshot(&key, limit, early))
                .await
                .map_err(crate::internal)??;
        // For a cold destination only the identity, reviewed options and occupancy are needed.
        if paged
            && limit > 0
            && (crate::history::is_codex(&snapshot.thread.agent_id)
                || self
                    .sessions
                    .get(id)
                    .is_some_and(|t| t.state.lock().unwrap().history_view.is_some()))
        {
            let mut page = self
                .handoff_page(&snapshot.thread, u64::MAX, limit)
                .await
                .ok_or_else(|| bad_request("Member history unavailable"))?;
            if early
                && page.has_more
                && let Some(head) = self.handoff_page(&snapshot.thread, 129, 128).await
            {
                let first = page.items.first().map_or(u64::MAX, |item| item.ordinal);
                let mut items: Vec<_> = head
                    .items
                    .into_iter()
                    .filter(|i| i.ordinal < first && matches!(i.kind, ItemKind::UserMessage { .. }))
                    .take(4)
                    .collect();
                items.append(&mut page.items);
                page.items = items;
            }
            self.expand_failed_tools(&snapshot.thread, &mut page.items)
                .await;
            let (items, partial) = project_handoff(&page.items, limit, early);
            snapshot.items = items;
            snapshot.has_more = partial || page.has_more;
        }
        Ok(snapshot)
    }

    async fn handoff_page(
        &self,
        summary: &super::ThreadSummary,
        before: u64,
        limit: usize,
    ) -> Option<ThreadItemsResult> {
        if crate::history::is_claude(&summary.agent_id)
            && let Some(thread) = self.sessions.get(&summary.id)
        {
            return thread
                .read_page(before, limit, None, true)
                .await
                .ok()
                .flatten();
        }
        self.read_history_page(summary, before, limit, true).await
    }

    fn handoff_snapshot(
        &self,
        key: &str,
        limit: usize,
        early: bool,
    ) -> Result<(ThreadOpenResult, bool)> {
        let (mut s, paged) = if let Some(thread) = self.sessions.get(key) {
            let state = thread.state.lock().unwrap();
            let (items, has_more) = Self::sample_items(&state, limit, early);
            (
                ThreadOpenResult {
                    thread: self.overlay(state.summary.clone()),
                    items,
                    pending_requests: vec![],
                    has_more,
                    seq: state.seq,
                    options: state.options.clone(),
                    commands: vec![],
                    usage: state.usage.clone(),
                    queue: vec![],
                },
                state.paged_history,
            )
        } else {
            let summary = self
                .store
                .get_catalog(key)?
                .ok_or_else(|| bad_request("Member unavailable"))?;
            (
                ThreadOpenResult {
                    thread: self.overlay(summary),
                    items: vec![],
                    pending_requests: vec![],
                    has_more: true,
                    seq: 0,
                    options: vec![],
                    commands: vec![],
                    usage: self.store.history_usage(key)?.unwrap_or_default(),
                    queue: vec![],
                },
                true,
            )
        };
        if !s.thread.live {
            s.options = self.cached_thread_options(&s.thread).0.options;
        }
        arco_agent_api::normalize_option_danger(&mut s.options);
        Ok::<_, AgentError>((s, paged))
    }

    fn sample_items(state: &Timeline, limit: usize, early: bool) -> (Vec<super::Item>, bool) {
        if limit > 0 {
            return project_handoff(&state.items, limit, early);
        }
        let start = state.items.len().saturating_sub(8);
        let endings = state.items[start..]
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
            .cloned()
            .collect();
        (endings, start > 0)
    }

    async fn expand_failed_tools(&self, thread: &super::ThreadSummary, items: &mut [super::Item]) {
        // Only expand a few specific failed rows, never the entire terminal history.
        let mut remaining = 4;
        for item in items.iter_mut().rev() {
            if remaining == 0 {
                break;
            }
            let ItemKind::ToolCall(tool) = &item.kind else {
                continue;
            };
            if !tool.content.iter().any(|content| match content {
                ToolContent::Terminal {
                    output_deferred: Some(true),
                    exit_code,
                    ..
                } => tool.status == ToolStatus::Failed || exit_code.is_some_and(|code| code != 0),
                _ => false,
            }) {
                continue;
            }
            remaining -= 1;
            if let Some(raw) = self
                .read_history_page(thread, item.ordinal.saturating_add(1), 1, false)
                .await
                && let Some(full) = raw
                    .items
                    .first()
                    .filter(|v| v.ordinal == item.ordinal && v.id == item.id)
                && let Some(sample) = handoff_item(full)
            {
                *item = sample;
            }
        }
    }

    async fn open_paged(
        self: &Arc<Self>,
        id: &str,
        limit: Option<u32>,
        output: ToolOutput,
    ) -> Result<Option<(ThreadOpenResult, Arc<Thread>)>> {
        if !Self::supports_paging(id) {
            return Ok(None);
        }
        let existing = self.sessions.get(id);
        let Some(summary) = self.page_summary(id, existing.as_deref()).await? else {
            return Ok(None);
        };
        let size = page_limit(limit, 200, 2000);
        let view = if crate::history::is_claude(&summary.agent_id) {
            let reader = if let Some(thread) = &existing {
                thread.state.lock().unwrap().history_view.clone()
            } else {
                let registry = self.registry();
                let agent = registry.get(&summary.agent_id)?;
                self.user_agent_call_on(&registry, &summary.agent_id, || {
                    agent.history_view(&summary.native_id)
                })
                .await?
            };
            let Some(reader) = reader else {
                return Ok(None);
            };
            Some(reader)
        } else {
            None
        };
        let page = async {
            match &view {
                Some(reader) => reader.clone().page(u64::MAX, size).await,
                None => Ok(self
                    .read_history_page(&summary, u64::MAX, size, output != ToolOutput::Full)
                    .await),
            }
        };
        let (page, thread) = if let Some(thread) = existing {
            let Some(page) = page.await?.filter(|page| !page.items.is_empty()) else {
                return Ok(None);
            };
            (page, thread)
        } else {
            // The native history and the local index use different connections.
            // Overlap their reads on cold opens without holding a session lock.
            let store = self.store.clone();
            let key = id.to_owned();
            let needs_stored_usage = view.is_none();
            let metadata = tokio::task::spawn_blocking(move || {
                let children = store.children(&key)?;
                let usage = if needs_stored_usage {
                    store.history_usage(&key).ok().flatten().unwrap_or_default()
                } else {
                    ThreadUsage::default()
                };
                Ok::<_, arco_agent_api::AgentError>((children, usage))
            });
            let (page, metadata) = tokio::join!(page, metadata);
            let Some(page) = page?.filter(|page| !page.items.is_empty()) else {
                return Ok(None);
            };
            let (children, usage) = metadata.map_err(internal)??;
            let mut state = Timeline::new(summary);
            self.introduce(&mut state);
            state.set_children(children);
            state.usage = view.as_ref().map_or(usage, |v| v.usage());
            let needs_usage = view.is_none() && state.usage == ThreadUsage::default();
            let original = needs_usage.then(|| state.summary.clone());
            state.history_view = view;
            state.paged_history = true;
            let candidate = Arc::new(Thread::new(self, state));
            let thread = self.sessions.insert(candidate.clone());
            if let Some(original) = original
                && Arc::ptr_eq(&candidate, &thread)
            {
                let core = self.clone();
                let actor = Arc::downgrade(&thread);
                tokio::spawn(async move {
                    let Some(usage) = core.fetch_projection_usage(&original).await else {
                        return;
                    };
                    let Some(actor) = actor.upgrade() else { return };
                    let mut state = actor.state.lock().unwrap();
                    if state.paged_history && state.usage == ThreadUsage::default() {
                        state.usage = usage.clone();
                        state.emit(&core, ThreadEvent::Usage { usage });
                    }
                });
            }
            (page, thread)
        };
        Ok(Some((
            thread.snapshot_with_page(limit, Some(page), output, false),
            thread,
        )))
    }

    /// Opens a conversation from the copy Arco kept, and asks its agent in the background what
    /// changed since. Everything that acts on the conversation waits for that answer.
    async fn open_kept(self: &Arc<Self>, id: &str) -> Result<Option<Arc<Thread>>> {
        let thread = match self.sessions.get(id) {
            Some(thread) => thread,
            None => {
                let (agent, _) = split_id(id)?;
                self.registry().get(agent)?;
                let core = self.clone();
                let key = id.to_owned();
                let state = tokio::task::spawn_blocking(move || core.kept_timeline(&key))
                    .await
                    .map_err(internal)??;
                let Some(state) = state else {
                    return Ok(None);
                };
                self.sessions.insert(Arc::new(Thread::new(self, state)))
            }
        };
        if !thread.unconfirmed() {
            return Ok(None);
        }
        let core = self.clone();
        let actor = thread.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            if let Err(error) = actor.materialize_history().await {
                core.home.log(&format!(
                    "Showing the copy of {id}; its agent failed ({:?}): {error}",
                    error.code
                ));
            }
        });
        Ok(Some(thread))
    }

    #[cfg(feature = "acp")]
    fn kept_timeline(&self, id: &str) -> Result<Option<Timeline>> {
        let Some((summary, transcript)) = self.kept_history(id)? else {
            return Ok(None);
        };
        let mut state = self.stored_timeline(summary, transcript)?;
        state.unconfirmed = true;
        Ok(Some(state))
    }

    #[cfg(not(feature = "acp"))]
    fn kept_timeline(&self, _: &str) -> Result<Option<Timeline>> {
        Ok(None)
    }

    /// The timeline of a conversation without a session, built from its stored history.
    fn stored_timeline(
        &self,
        mut summary: arco_proto::ThreadSummary,
        transcript: arco_agent_api::Transcript,
    ) -> Result<Timeline> {
        forget_outdated(&mut summary, prompted_at(&transcript.items));
        let (cached, _) = self.cached_thread_options(&summary);
        let children = self.store.children(&summary.id)?;
        let mut state = Timeline::new(summary);
        self.introduce(&mut state);
        state.options = cached.options;
        state.commands = cached.commands;
        state.set_children(children);
        state.load_items(transcript.items);
        state.merge_history_usage(transcript.usage);
        state.update_status();
        Ok(state)
    }

    /// The conversation as its reader sees it, which may still be Arco's copy.
    async fn shown_thread(self: &Arc<Self>, id: &str) -> Result<Arc<Thread>> {
        match self.sessions.get(id).filter(|thread| thread.unconfirmed()) {
            Some(thread) => Ok(thread),
            None => self.thread(id).await,
        }
    }

    async fn page_summary(
        &self,
        id: &str,
        existing: Option<&Thread>,
    ) -> Result<Option<arco_proto::ThreadSummary>> {
        let summary = if let Some(thread) = existing {
            let state = thread.state.lock().unwrap();
            if !state.paged_history {
                return Ok(None);
            }
            state.summary.clone()
        } else {
            let key = id.to_owned();
            let store = self.store.clone();
            let indexed = tokio::task::spawn_blocking(move || store.get_catalog(&key))
                .await
                .map_err(internal)??;
            let summary = match indexed {
                Some(summary) => summary,
                None if id.starts_with("claude:") => {
                    let (agent, native) = split_id(id)?;
                    let mut summary = new_summary(agent, native, native.into(), None);
                    summary.source = ThreadSource::Unknown;
                    summary
                }
                None => return Ok(None),
            };
            // A run that a refusal ended needs its history to say so.
            let refused = summary.status != ThreadStatus::Idle && !summary.failed();
            if refused || self.registry().get(&summary.agent_id).is_err() {
                return Ok(None);
            }
            summary
        };
        Ok(Some(summary))
    }

    fn supports_paging(id: &str) -> bool {
        id.split_once(':').is_some_and(|(agent, _)| {
            (cfg!(feature = "claude") && crate::history::is_claude(agent))
                || (cfg!(feature = "codex") && crate::history::is_codex(agent))
        })
    }

    pub(crate) async fn thread_page(
        self: &Arc<Self>,
        params: ThreadItemsParams,
    ) -> Result<ThreadItemsResult> {
        let output = ToolOutput::from(params.defer_terminal_output == Some(true));
        self.thread_page_with_output(params, output).await
    }

    pub(crate) async fn thread_page_with_output(
        self: &Arc<Self>,
        params: ThreadItemsParams,
        output: ToolOutput,
    ) -> Result<ThreadItemsResult> {
        self.check_thread_visible(&params.thread_id)?;
        if let Some(thread) = self.sessions.get(&params.thread_id)
            && let Some(mut page) = thread
                .read_page(
                    params.before,
                    page_limit(params.limit, 200, 2000),
                    params.snapshot_seq,
                    output != ToolOutput::Full,
                )
                .await?
        {
            if output == ToolOutput::Summary {
                summarize_tools(&mut page.items);
            }
            return Ok(page);
        }
        if self.sessions.get(&params.thread_id).is_none() {
            let limit = page_limit(params.limit, 200, 2000);
            let page = self.closed_page(&params.thread_id, params.before, limit, output);
            if let Some(page) = page.await? {
                return Ok(page);
            }
        }
        self.shown_thread(&params.thread_id).await?.items(
            params.before,
            params.limit,
            params.snapshot_seq,
            output,
        )
    }

    /// Reads a page of a conversation that is not open without opening it. Nothing comes back if
    /// only a whole read tells.
    async fn closed_page(
        self: &Arc<Self>,
        id: &str,
        before: u64,
        limit: usize,
        output: ToolOutput,
    ) -> Result<Option<ThreadItemsResult>> {
        if !Self::supports_paging(id) {
            return Ok(None);
        }
        let core = self.clone();
        let key = id.to_owned();
        // Only Arco's own data tells which conversations came from this one.
        let state = tokio::task::spawn_blocking(move || {
            let Some(summary) = core.store.get_catalog(&key)? else {
                return Ok(None);
            };
            let mut state = Timeline::new(summary);
            core.introduce(&mut state);
            state.set_children(core.store.children(&key)?);
            Ok::<_, AgentError>(Some(state))
        });
        let Some(state) = state.await.map_err(internal)?? else {
            return Ok(None);
        };
        self.registry().get(&state.summary.agent_id)?;
        let defer = output != ToolOutput::Full;
        let page = self.read_closed_page(&state.summary, before, limit, defer);
        let Some(mut page) = page.await else {
            return Ok(None);
        };
        for item in &mut page.items {
            state.decorate(&mut item.kind);
        }
        if output == ToolOutput::Summary {
            summarize_tools(&mut page.items);
        }
        Ok(Some(page))
    }

    /// A page of a conversation that is not open, from the record that its agent keeps on disk. No
    /// agent starts for it. Nothing comes back if there is no such record, or if that numbers the
    /// items differently from the session that Arco had.
    pub(crate) async fn stored_page(
        self: &Arc<Self>,
        id: &str,
        before: u64,
        limit: usize,
    ) -> Result<Option<ThreadItemsResult>> {
        self.check_thread_visible(id)?;
        let Some(thread) = self.stored_thread(id).await? else {
            return Ok(None);
        };
        if let Some(page) = thread.read_page(before, limit, None, true).await? {
            return Ok(Some(page));
        }
        // All of it is here, unless its file changed since it was opened.
        thread.materialize_history().await?;
        thread
            .items(before, Some(limit as u32), None, true)
            .map(Some)
    }

    async fn stored_thread(self: &Arc<Self>, id: &str) -> Result<Option<Arc<Thread>>> {
        if crate::history::is_claude(split_id(id)?.0)
            && let Some((_, thread)) = self.open_paged(id, Some(1), ToolOutput::Deferred).await?
        {
            return Ok(Some(thread));
        }
        let (store, key) = (self.store.clone(), id.to_owned());
        let indexed = tokio::task::spawn_blocking(move || store.get_catalog(&key));
        let Some(mut summary) = indexed.await.map_err(internal)?? else {
            return Ok(None);
        };
        let registry = self.registry();
        let agent = registry.get(&summary.agent_id)?;
        let transcript = self
            .user_agent_call_on(&registry, &summary.agent_id, || {
                self.read_for_index(&agent, &summary, false)
            })
            .await?;
        let whole = |found: &arco_agent_api::Transcript| {
            !found.items.is_empty() && !found.store_ids && !found.brief
        };
        let Some(transcript) = transcript.filter(whole) else {
            return Ok(None);
        };
        if crate::history::stopped_by_refusal(&summary, &transcript) {
            summary.status = ThreadStatus::Error;
        }
        let core = self.clone();
        let state = tokio::task::spawn_blocking(move || core.stored_timeline(summary, transcript));
        let thread = Arc::new(Thread::new(self, state.await.map_err(internal)??));
        Ok(Some(self.sessions.insert(thread)))
    }

    /// An image that a page left out, in the size the client shows it.
    pub(crate) async fn read_thread_image(
        self: &Arc<Self>,
        params: ThreadImageParams,
    ) -> Result<FilePreviewContent> {
        let page = self
            .thread_page(ThreadItemsParams {
                thread_id: params.thread_id,
                before: params.ordinal.saturating_add(1),
                limit: Some(1),
                defer_terminal_output: Some(true),
                defer_images: None,
                snapshot_seq: None,
            })
            .await?;
        let _permit = crate::workspace::scaling().await?;
        tokio::task::spawn_blocking(move || {
            let (mime, data) = page
                .items
                .last()
                .filter(|item| item.ordinal == params.ordinal)
                .and_then(|item| {
                    crate::transcript::page::embedded_image(item, params.index as usize)
                })
                .ok_or_else(|| not_found("The conversation has no such image"))?;
            crate::workspace::embedded_image(mime, data, params.edge)
        })
        .await
        .map_err(internal)?
    }

    pub(crate) async fn find_in_thread(
        self: &Arc<Self>,
        params: ThreadFindParams,
    ) -> Result<ThreadFindResult> {
        self.check_thread_visible(&params.thread_id)?;
        if let Some(thread) = self.sessions.get(&params.thread_id) {
            let summary = {
                let state = thread.state.lock().unwrap();
                state.paged_history.then(|| state.summary.clone())
            };
            if let Some(summary) = summary
                && let Some(result) = self.find_history_projection(&summary, &params.query).await
                && thread.state.lock().unwrap().paged_history
            {
                return Ok(result);
            }
        }
        let thread = self.shown_thread(&params.thread_id).await?;
        tokio::task::spawn_blocking(move || thread.find(&params.query))
            .await
            .map_err(internal)
    }

    /// The wire log of a live session, or the one saved when it ended. It needs no history, so
    /// it neither starts an agent nor loads a paged conversation in full.
    pub(crate) fn thread_raw(&self, params: ThreadRawParams) -> Result<ThreadRawResult> {
        self.check_thread_visible(&params.thread_id)?;
        split_id(&params.thread_id)?;
        let session = self
            .sessions
            .get(&params.thread_id)
            .and_then(|thread| thread.session());
        Thread::raw_page(self, session, params)
    }

    // Stop and approval only need the live actor, never a transcript reload.
    pub(crate) async fn control_thread(self: &Arc<Self>, id: &str) -> Result<Arc<Thread>> {
        if let Some(thread) = self.sessions.get(id) {
            self.check_thread_visible(id)?;
            return Ok(thread);
        }
        self.thread(id).await
    }

    pub(crate) async fn thread(self: &Arc<Self>, id: &str) -> Result<Arc<Thread>> {
        self.check_thread_visible(id)?;
        if let Some(thread) = self.sessions.get(id) {
            thread.materialize_history().await?;
            if thread.history_reload_needed() {
                thread.retry_history_reload().await?;
            }
            return Ok(thread);
        }
        let (agent_id, native_id) = split_id(id)?;
        let registry = self.registry();
        let agent = registry.get(agent_id)?;
        let store = self.store.clone();
        let key = id.to_owned();
        let indexed = tokio::task::spawn_blocking(move || store.get_catalog(&key))
            .await
            .map_err(internal)??;
        let unknown = indexed.is_none();
        let summary = indexed.unwrap_or_else(|| {
            let mut summary = new_summary(agent_id, native_id, native_id.into(), None);
            summary.source = ThreadSource::Unknown;
            summary
        });
        let transcript = self
            .user_agent_call_on(&registry, agent_id, || {
                self.read_history_items(&agent, &summary)
            })
            .await?;
        let mut summary = summary;
        if unknown && !matches!(arco_proto::harness_of(agent_id), "claude" | "codex") {
            summary.resumable = self.agent_info(agent_id).await?.capabilities.resume;
        }
        if crate::history::stopped_by_refusal(&summary, &transcript) {
            summary.status = ThreadStatus::Error;
        }
        let core = self.clone();
        let state = tokio::task::spawn_blocking(move || core.stored_timeline(summary, transcript))
            .await
            .map_err(internal)??;
        let candidate = Arc::new(Thread::new(self, state));
        let thread = self.sessions.insert(candidate);
        thread.materialize_history().await?;
        Ok(thread)
    }
}
