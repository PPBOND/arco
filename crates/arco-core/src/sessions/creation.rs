use super::child_manage::ChildFolder;
use super::child_tools::Allowance;
use super::hosted_children::HostedCall;
use super::{
    AgentError, Arc, ContentBlock, Core, ErrorCode, Item, ItemDraft, ItemKind, Path, Result,
    Session, SessionEvent, SlashCommand, StartRequest, Thread, ThreadForkParams, ThreadStartParams,
    ThreadStatus, ThreadSummary, Timeline, internal, mpsc, new_summary,
};

impl Core {
    pub(crate) async fn start(
        self: &Arc<Self>,
        params: ThreadStartParams,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        self.start_with_delivery(params, false).await
    }

    pub(crate) async fn start_with_delivery(
        self: &Arc<Self>,
        params: ThreadStartParams,
        managed: bool,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        self.start_session_for(params, managed, Default::default(), false)
            .await
    }

    /// `single` submits the first message once, never again after an auth refresh, without
    /// marking the session managed.
    pub(crate) async fn start_session_for(
        self: &Arc<Self>,
        params: ThreadStartParams,
        managed: bool,
        waiter: Option<&Arc<tokio::sync::Notify>>,
        single: bool,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        if single {
            let start = self.start_in_project(params, managed, waiter, None, None);
            return arco_agent_api::SINGLE_SUBMISSION.scope((), start).await;
        }
        self.start_in_project(params, managed, waiter, None, None)
            .await
    }

    pub(super) async fn start_in_project(
        self: &Arc<Self>,
        mut params: ThreadStartParams,
        managed: bool,
        waiter: Option<&Arc<tokio::sync::Notify>>,
        owner: Option<(&dyn Session, &str)>,
        hosted: Option<(HostedCall, Option<ChildFolder>)>,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        self.check_agent_enabled(&params.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&params.agent_id)?;
        let (hosted, folder) = hosted.unzip();
        let folder = folder.flatten();
        let (child_title, call_id) =
            hosted.map_or((None, None), |call| (call.title, Some(call.call_id)));
        let title = if params.parent_id.is_some() {
            child_title
                .or_else(|| {
                    params.content.iter().find_map(|block| match block {
                        ContentBlock::Text { text } => arco_agent_api::child_task_title(text),
                        _ => None,
                    })
                })
                .unwrap_or_else(|| "New thread".into())
        } else {
            Self::initial_title(&params.content, managed)
        };
        let path = params.cwd.clone();
        let parent_id = params.parent_id.clone();
        let scratch_title = title.clone();
        let core = self.clone();
        let cwd = tokio::task::spawn_blocking(move || {
            if let Some(parent_id) = parent_id {
                core.check_thread_visible(&parent_id)?;
                let parent = core
                    .store
                    .get(&parent_id)?
                    .ok_or_else(|| crate::bad_request("Parent session unavailable"))?;
                let project = parent
                    .cwd
                    .as_deref()
                    .ok_or_else(|| crate::bad_request("Parent session has no project"))?;
                let cwd = crate::files::directory(Path::new(&path))?;
                let own = folder.is_some_and(|folder| folder.is(&cwd));
                if !own && cwd != crate::files::directory(Path::new(project))? {
                    return Err(crate::bad_request(
                        "A child session must use its parent's project",
                    ));
                }
                return Ok(cwd);
            }
            if path.trim().is_empty() {
                core.home.create_scratch_dir(&scratch_title)
            } else {
                crate::files::directory(Path::new(&path))
            }
        })
        .await
        .map_err(internal)??;
        let (sink, events) = mpsc::unbounded_channel();
        // A child leaves new tasks to its parent.
        let mut tools = if params.parent_id.is_none() {
            self.tools_for_start(&params.agent_id, &mut params.options)?
        } else {
            Allowance::default()
        };
        // Takeovers, hosted children and workflow steps already chose their access.
        if !managed && call_id.is_none() && waiter.is_none() {
            let folder = cwd.to_string_lossy();
            self.ask_nothing(&params.agent_id, &folder, &mut params.options)
                .await;
        }
        let start = || {
            let request = StartRequest {
                cwd: cwd.clone(),
                content: params.content.clone(),
                options: params.options.clone(),
            };
            self.launch_with_tools(&tools, agent.start(request, sink.clone()))
        };
        // Keep the registry lease until the session is visible to the busy check.
        let _lease = registry.enter(&params.agent_id, true).await?;
        // A team step stopped while its start waited for the folder or the agent never starts.
        let stopped = arco_agent_api::SUBMISSION_TRACE.try_with(|trace| {
            trace
                .reservation
                .get()
                .is_some_and(|r| r.load(std::sync::atomic::Ordering::Acquire) == 5)
        });
        if crate::workflows::team_write() && stopped.unwrap_or(false) {
            return Err(AgentError::new(ErrorCode::Busy, "Step stopped"));
        }
        let (session, computer) = if let Some((owner, turn)) = owner {
            let req = StartRequest {
                cwd: cwd.clone(),
                content: params.content.clone(),
                options: params.options.clone(),
            };
            self.submit_guarded(&params.agent_id, || {
                self.launch_with_tools(&tools, owner.start_child(turn, req, sink.clone()))
            })
            .await?
        } else if managed
            || arco_agent_api::HOSTED_PARENT.try_with(|_| ()).is_ok()
            || arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok()
        {
            self.submit_guarded(&params.agent_id, start).await?
        } else {
            self.call_guarded(&registry, &params.agent_id, start)
                .await?
        };
        tools.computer = computer;
        drop(sink);
        if session.native_id().is_empty() {
            session.detach().await;
            return Err(internal("Agent returned an empty native session id"));
        }
        let mut summary = new_summary(
            &params.agent_id,
            session.native_id(),
            title,
            Some(cwd.to_string_lossy().into_owned()),
        );
        summary.live = true;
        summary.status = ThreadStatus::Running;
        // Only a call of the parent's agent writes to its child. The user can start one as well.
        let from_parent: Option<Vec<_>> = call_id.is_some().then(|| {
            let texts = params.content.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.clone()),
                _ => None,
            });
            texts.collect()
        });
        if let Some(parent) = &params.parent_id {
            if *parent == summary.id {
                session.detach().await;
                return Err(internal("Agent reused the parent session id"));
            }
            summary.parent = Some(arco_proto::ThreadParent {
                call_id,
                ..arco_proto::ThreadParent::delegated(parent.clone())
            });
        }
        self.remember_start(params, &summary, &cwd, session.as_ref())
            .await;
        self.bind_tools(&tools, &summary);
        let mut state = self.new_timeline(summary, session.as_ref(), tools);
        state.managed = managed;
        state.workflow_waiter = waiter.map(Arc::downgrade).unwrap_or_default();
        for text in from_parent.iter().flatten() {
            state.family.expect(text);
            if let Some(parent) = state.family.parent.clone() {
                state.inbox.expect_words(text, parent);
            }
        }
        let started = self.register_session(state, session, events).await?;
        if from_parent.is_some() {
            started.1.save_family();
        }
        Ok(started)
    }

    fn initial_title(content: &[ContentBlock], managed: bool) -> String {
        let handoff = managed
            && matches!(content.first(), Some(ContentBlock::Text {text}) if arco_proto::conversation::split_handoff(text).is_some());
        content
            .iter()
            .skip(usize::from(handoff))
            .find_map(|block| {
                let ContentBlock::Text { text } = block else {
                    return None;
                };
                text.trim()
                    .lines()
                    .next()
                    .map(|line| line.chars().take(100).collect())
            })
            .unwrap_or_else(|| "New thread".into())
    }

    async fn remember_start(
        &self,
        params: ThreadStartParams,
        summary: &ThreadSummary,
        cwd: &Path,
        session: &dyn Session,
    ) {
        if let Err(error) = self.home.change_state(|state| {
            let overlay = state.threads.entry(summary.id.clone()).or_default();
            overlay.created_here = true;
            if params.parent_id.is_some() {
                overlay.delegated_parent = params.parent_id;
                overlay.delegated_call = summary.parent.as_ref().and_then(|p| p.call_id.clone());
                if summary.title != "New thread" {
                    overlay.title.get_or_insert_with(|| summary.title.clone());
                }
            }
            if !params.options.is_empty() {
                overlay.options = params.options;
            }
        }) {
            self.home
                .log(&format!("Could not save thread choices: {error}"));
        }
        if let Some(options) = session.initial_options()
            && let Err(error) = self
                .remember_initial_options(&params.agent_id, cwd, options)
                .await
        {
            self.home
                .log(&format!("Could not cache new session options: {error}"));
        }
    }

    fn new_timeline(
        &self,
        summary: ThreadSummary,
        session: &dyn Session,
        tools: Allowance,
    ) -> Timeline {
        let (cached, _) = self.cached_thread_options(&summary);
        let mut state = Timeline::new(summary);
        self.introduce(&mut state);
        state.child_tools = tools;
        match session.current_options() {
            Some(options) => state.set_options(&options),
            None => state.show_options(&cached.options),
        }
        state.commands = cached.commands;
        state
    }

    async fn register_session(
        self: &Arc<Self>,
        mut state: Timeline,
        session: Arc<dyn Session>,
        events: mpsc::UnboundedReceiver<SessionEvent>,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        state.session = Some(session.clone());
        state.relay.attach(state.active());
        state.count_turns();
        let summary = state.summary.clone();
        let candidate = Arc::new(Thread::new(self, state));
        let thread = self.sessions.insert(candidate.clone());
        if !Arc::ptr_eq(&thread, &candidate) {
            session.detach().await;
            return Err(internal("Agent reused a known native session id"));
        }
        self.thread_changed(summary.clone());
        self.request_project_refresh();
        thread.request_index(self);
        thread.listen(0, events, session.event_consumer());
        Ok((self.overlay(summary), thread))
    }

    pub(crate) async fn fork_thread(
        self: &Arc<Self>,
        params: ThreadForkParams,
    ) -> Result<(ThreadSummary, Arc<Thread>)> {
        let source = self.thread(&params.thread_id).await?;
        let (source_summary, source_items, source_commands) = Self::fork_source(&source)?;
        self.check_agent_enabled(&source_summary.agent_id)?;
        let registry = self.registry();
        let agent = registry.get(&source_summary.agent_id)?;
        let (sink, events) = mpsc::unbounded_channel();
        let tools = self.tools_for_copy(&source_summary).await?;
        let _lease = registry.enter(&source_summary.agent_id, true).await?;
        let session = self
            .call_guarded(&registry, &source_summary.agent_id, || {
                let copy = agent.fork(
                    &source_summary.native_id,
                    source_summary.cwd.as_deref().map(Path::new),
                    params.turn_id.as_deref(),
                    sink.clone(),
                );
                tools.offer(copy)
            })
            .await?;
        drop(sink);
        if session.native_id().is_empty() || session.native_id() == source_summary.native_id {
            session.detach().await;
            return Err(internal("Agent returned an invalid forked session id"));
        }
        let summary = self.fork_summary(&source_summary, session.native_id());
        self.bind_tools(&tools, &summary);
        let native_items = self
            .read_history_items(&agent, &summary)
            .await
            .map(|transcript| transcript.items)
            .unwrap_or_default();
        let mut state = self.new_timeline(summary, session.as_ref(), tools);
        if !source_commands.is_empty() {
            state.commands = source_commands;
        }
        if native_items.is_empty() {
            Self::restore_fork_prefix(&mut state, &source_items, params.turn_id.as_deref());
        } else {
            for draft in native_items {
                state.item(draft);
            }
        }
        // No turn has run in the copy yet.
        state.summary.last_turn = None;
        state.update_status();
        self.register_session(state, session, events).await
    }

    fn fork_source(source: &Thread) -> Result<(ThreadSummary, Arc<Vec<Item>>, Vec<SlashCommand>)> {
        let state = source.state.lock().unwrap();
        if state.active() || state.has_native_requests() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the current turn to finish before forking",
            ));
        }
        // What an agent's own child did can go on in a conversation that the user leads.
        let own_child = crate::history::is_codex(&state.summary.agent_id)
            && state.summary.parent.as_ref().is_some_and(|p| !p.delegated);
        if !state.summary.resumable && !own_child {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        Ok((
            state.summary.clone(),
            state.items.clone(),
            state.commands.clone(),
        ))
    }

    fn fork_summary(&self, source_summary: &ThreadSummary, native_id: &str) -> ThreadSummary {
        let mut summary = new_summary(
            &source_summary.agent_id,
            native_id,
            source_summary.title.clone(),
            source_summary.cwd.clone(),
        );
        summary.model.clone_from(&source_summary.model);
        summary.live = true;
        summary.status = ThreadStatus::Idle;
        if let Err(error) = self.home.change_state(|state| {
            let source = state.threads.get(&source_summary.id);
            let parent = source
                .and_then(|t| t.fork_origin.clone())
                .unwrap_or_else(|| source_summary.id.clone());
            let choice = arco_proto::CHILD_SESSIONS_OPTION;
            let children = source.and_then(|t| t.options.get_key_value(choice));
            let children = children.map(|(id, value)| (id.clone(), value.clone()));
            let overlay = state.threads.entry(summary.id.clone()).or_default();
            overlay.created_here = true;
            overlay.fork_origin = Some(parent);
            overlay.options.extend(children);
        }) {
            // The native fork is already real. Keep it attached, as on the 1.0 path,
            // and surface that local metadata needs repair instead of creating a second fork.
            self.home
                .log(&format!("Could not save native fork metadata: {error}"));
        }
        summary
    }

    fn restore_fork_prefix(state: &mut Timeline, source_items: &[Item], cut: Option<&str>) {
        for item in source_items.iter() {
            if item.id.starts_with(arco_agent_api::SUGGESTED_REPLY) {
                continue;
            }
            let stop = cut.is_some_and(|target| {
                matches!(item.kind, ItemKind::TurnEnd { .. })
                    && item.turn_id.as_deref() == Some(target)
            });
            state.item(ItemDraft {
                id: item.id.clone(),
                ts: item.ts,
                turn_id: item.turn_id.clone(),
                kind: item.kind.clone(),
            });
            if stop {
                break;
            }
        }
    }
}
