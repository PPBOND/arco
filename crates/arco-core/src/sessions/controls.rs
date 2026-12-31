use super::{
    AgentError, Arc, ConfigOption, Core, ErrorCode, NoticeLevel, OptionsResult, Ordering, Result,
    ServerEvent, SessionEvent, Thread, ThreadEvent, ThreadRespondParams, ThreadSetOptionParams,
    ThreadStatus, ThreadSummary, bad_request, not_found, remove_incompatible_option,
};
use arco_agent_api::{MODEL_RESTORE_FAILED, is_access_option, reviewed_access};
use arco_proto::ConfigCategory;

impl super::Timeline {
    pub(super) fn workflow_ended(&self, first: usize) -> bool {
        self.items.get(first..).is_none_or(|items| {
            items
                .iter()
                .any(|item| matches!(item.kind, arco_proto::ItemKind::TurnEnd { .. }))
        })
    }
}

impl Thread {
    pub(super) async fn lock_for_stop(
        &self,
        guard: Option<&arco_proto::rpc::RelayInterruptParams>,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        let session = {
            let state = self.state.lock().unwrap();
            if let Some(params) = guard {
                state.relay.check_turn(params)?;
            }
            state.session.clone()
        };
        let lock = self.operations.lock();
        tokio::pin!(lock);
        if let Some(session) = session {
            tokio::select! {
                biased;
                acquired = &mut lock => return Ok(acquired),
                _ = session.release_steer_on_stop() => {}
            }
        }
        Ok(lock.await)
    }

    pub(crate) async fn interrupt(self: &Arc<Self>) -> Result<()> {
        if self.stop_native_child(None).await? {
            return Ok(());
        }
        self.rest();
        // Local Stop can cancel an in-progress takeover before it releases operations.
        let held = self.stop_takeover();
        let _operation = self.lock_for_stop(None).await?;
        self.interrupt_locked(Some(held), None, None).await
    }

    pub(crate) async fn interrupt_workflow(&self, first: usize) -> Result<()> {
        {
            let mut state = self.state.lock().unwrap();
            if state.guidance.workflow_cancelled() {
                state.hold_stopped_queue(&self.core());
            }
        }
        let _operation = self.operations.lock().await;
        self.interrupt_locked(Some(false), None, Some(first)).await
    }

    pub(crate) async fn interrupt_relay(
        self: &Arc<Self>,
        params: arco_proto::rpc::RelayInterruptParams,
    ) -> Result<()> {
        if self.stop_native_child(Some(&params)).await? {
            return Ok(());
        }
        // A Stop for a turn that is over changes nothing.
        self.state.lock().unwrap().relay.check_turn(&params)?;
        self.rest();
        let _operation = self.lock_for_stop(Some(&params)).await?;
        self.interrupt_locked(None, Some(params), None).await
    }

    fn stop_takeover(&self) -> bool {
        let held = self
            .reservation
            .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            || self.reservation.load(Ordering::Acquire) == 2;
        if !held {
            self.cancel_takeover();
        }
        held
    }

    async fn interrupt_locked(
        &self,
        held: Option<bool>,
        guard: Option<arco_proto::rpc::RelayInterruptParams>,
        workflow_start: Option<usize>,
    ) -> Result<()> {
        let core = self.core();
        let session = {
            let mut state = self.state.lock().unwrap();
            if let Some(first) = workflow_start
                && (!state.queue_stopped || state.workflow_ended(first))
            {
                return Ok(());
            }
            if let Some(params) = guard {
                if !state.active() || state.session.is_none() {
                    return Err(bad_request("Turn ended"));
                }
                state.relay.check_turn(&params)?;
            }
            let held = held.unwrap_or_else(|| self.stop_takeover());
            state.relay.end();
            if held {
                let notice = state.notice_with_level(
                    NoticeLevel::Warning,
                    "Takeover paused. Resume or cancel it.".into(),
                );
                state.emit(&core, notice);
            }
            if state.managed || held || workflow_start.is_some() {
                if !state.queue.is_empty() && !state.queue_held {
                    state.hold_stopped_queue(&core);
                }
                if !state.active() {
                    return Ok(());
                }
            } else {
                state.guidance.stopped |= state.active();
                state.rest_queue(&core);
            }
            state.session.clone()
        };
        if let Some(session) = session {
            let thread = self.state.lock().unwrap().summary.id.clone();
            tokio::task::spawn_blocking(move || {
                core.home.log(&format!(
                    "Thread {thread}: interrupt requested through Arco"
                ))
            });
            session.interrupt().await?;
        }
        Ok(())
    }

    pub(crate) async fn set_option(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
    ) -> Result<OptionsResult> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let core = self.core();
        // A team step runs without Arco's child sessions, whatever is asked later.
        if params.option_id == arco_proto::CHILD_SESSIONS_OPTION
            && params.value != "disabled"
            && core.team_step(&params.thread_id)
        {
            return Err(bad_request("A team step runs without child sessions"));
        }
        let member = core.membership_ready(&params.thread_id).await;
        let _operation = self.operations.lock().await;
        let is_model =
            |o: &ConfigOption| o.id == params.option_id && o.category == ConfigCategory::Model;
        let mut snapshot = self.snapshot(Some(1));
        if snapshot.thread.live {
            snapshot.options = self.confirmed_options();
        } else {
            snapshot = core.with_current_options(snapshot).await?;
        }
        let changing_model = params.option_id == "model" || snapshot.options.iter().any(is_model);
        if member && changing_model && !snapshot.queue.is_empty() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Resolve queued input before changing models",
            ));
        }
        if changing_model {
            arco_agent_api::normalize_option_danger(&mut snapshot.options);
        }
        let saved_options =
            changing_model.then(|| core.home.saved_thread_options(&params.thread_id));
        if member {
            core.admit_model_change(snapshot, &params).await?;
        }
        let mut before = None;
        let applied = self
            .apply_option_locked(
                params.clone(),
                !changing_model,
                changing_model.then_some(&mut before),
            )
            .await;
        let prior = before
            .as_deref_mut()
            .and_then(|options| Self::model_rollback_options(options, &params.option_id));
        let result = async {
            let mut updated = applied?;
            if changing_model {
                // A model selection never authorizes a side effect on access controls.
                let access = prior
                    .as_ref()
                    .map(|(_, access)| access.as_slice())
                    .unwrap_or_default();
                if prior.is_none() {
                    return Err(AgentError::new(ErrorCode::Busy, MODEL_RESTORE_FAILED));
                }
                let reset = reviewed_access(&updated.options) != reviewed_access(access);
                // Reattaching can repeat the same model reset. Save both choices atomically.
                core.home.change_state(|state| {
                    let saved = &mut state
                        .threads
                        .entry(params.thread_id.clone())
                        .or_default()
                        .options;
                    saved.insert(params.option_id.clone(), params.value.clone());
                    if reset {
                        for option in access {
                            remove_incompatible_option(&params.thread_id, saved, &option.id);
                            saved.insert(option.id.clone(), option.current_value.clone());
                        }
                    }
                })?;
                if reset {
                    self.restore_live_options_locked(&params.thread_id, &[], access)
                        .await?;
                    updated.options = self.confirmed_options();
                }
                if !updated
                    .options
                    .iter()
                    .any(|o| is_model(o) && o.current_value == params.value)
                {
                    return Err(bad_request(
                        "The provider did not confirm the selected model.",
                    ));
                }
            }
            if member {
                let agent = self.state.lock().unwrap().summary.agent_id.clone();
                core.remember_explicit_settings(params.thread_id.clone(), agent, &updated.options)
                    .await?;
            }
            Ok(updated)
        }
        .await;
        if result.is_err()
            && let Some(saved) = saved_options
            && before.is_some()
        {
            let persisted = core
                .home
                .restore_saved_thread_options(&params.thread_id, &saved);
            let restored = if let Some((model, access)) = prior {
                self.restore_live_options_locked(&params.thread_id, &[model], &access)
                    .await
                    .is_ok()
            } else {
                false
            };
            if persisted.is_err() || !restored {
                self.state.lock().unwrap().dismiss_choices(&core);
                core.home
                    .log("Model or permission restoration failed after a settings save");
                return Err(AgentError::new(ErrorCode::Busy, MODEL_RESTORE_FAILED));
            }
        }
        if matches!(&result,Err(error) if error.message==MODEL_RESTORE_FAILED) {
            self.state.lock().unwrap().dismiss_choices(&core);
        }
        // An explicit change in a team step's session becomes that step's agreed setting: this one
        // option, as the agent confirmed it, and nothing else the session reports.
        if let Ok(updated) = &result
            && let Some(option) = updated.options.iter().find(|o| o.id == params.option_id)
        {
            let thread = params.thread_id.clone();
            let changes = vec![(option.id.clone(), option.current_value.clone())];
            let confirmed_full =
                option.id == "mode" && crate::access::magpie_full_access(&updated.options);
            let core = core.clone();
            let _ = tokio::task::spawn_blocking(move || {
                core.workflow_settings_confirmed(&thread, &changes, confirmed_full)
            })
            .await;
        }
        result
    }

    pub(crate) async fn apply_option(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
        before: Option<&mut Option<Vec<ConfigOption>>>,
    ) -> Result<OptionsResult> {
        let _operation = self.operations.lock().await;
        self.apply_option_locked(params, true, before).await
    }

    pub(crate) fn confirmed_options(&self) -> Vec<ConfigOption> {
        self.live_options()
            .unwrap_or_else(|| self.state.lock().unwrap().options.clone())
    }

    pub(crate) fn model_rollback_options(
        options: &mut [ConfigOption],
        id: &str,
    ) -> Option<(ConfigOption, Vec<ConfigOption>)> {
        arco_agent_api::normalize_option_danger(options);
        let model = options.iter().find(|o| {
            o.id == id && o.category == ConfigCategory::Model && !o.current_value.is_empty()
        })?;
        let access: Vec<_> = options
            .iter()
            .filter(|o| is_access_option(o))
            .cloned()
            .collect();
        access
            .iter()
            .all(|o| !o.current_value.is_empty())
            .then(|| (model.clone(), access))
    }

    pub(crate) async fn restore_live_options(
        self: &Arc<Self>,
        id: &str,
        options: &[ConfigOption],
        access: &[ConfigOption],
    ) -> Result<()> {
        let _operation = self.operations.lock().await;
        self.restore_live_options_locked(id, options, access).await
    }

    async fn restore_live_options_locked(
        self: &Arc<Self>,
        id: &str,
        options: &[ConfigOption],
        access: &[ConfigOption],
    ) -> Result<()> {
        let matches = |current: &[ConfigOption], option: &ConfigOption| {
            current
                .iter()
                .any(|o| o.id == option.id && o.current_value == option.current_value)
        };
        let mut current = self.confirmed_options();
        for option in options.iter().chain(access) {
            if !matches(&current, option) {
                current = self
                    .apply_option_locked(
                        ThreadSetOptionParams {
                            thread_id: id.into(),
                            option_id: option.id.clone(),
                            value: option.current_value.clone(),
                        },
                        false,
                        None,
                    )
                    .await?
                    .options;
                if !matches(&current, option) {
                    return Err(bad_request(MODEL_RESTORE_FAILED));
                }
            }
        }
        let current = self.confirmed_options();
        if reviewed_access(&current) != reviewed_access(access)
            || options
                .iter()
                .filter(|o| o.category == ConfigCategory::Model)
                .any(|o| !matches(&current, o))
        {
            return Err(bad_request(MODEL_RESTORE_FAILED));
        }
        Ok(())
    }

    async fn apply_option_locked(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
        persist: bool,
        mut before: Option<&mut Option<Vec<ConfigOption>>>,
    ) -> Result<OptionsResult> {
        let core = self.core();
        let (agent_id, live) = {
            let state = self.state.lock().unwrap();
            (state.summary.agent_id.clone(), state.session.is_some())
        };
        let registry = core.registry();
        let agent = registry.get(&agent_id)?;
        if !super::attachment::needs_restart(agent.as_ref(), &params.option_id)
            && (live || before.is_some() || !agent.resume_option_at_launch(&params.option_id))
        {
            let session = self
                .attach_for(
                    None,
                    super::attachment::RestoreMode::Replace(&params.option_id),
                    persist,
                )
                .await?;
            if let Some(before) = before.take() {
                // A dormant thread's catalogue can show defaults from another session.
                *before = session.current_options();
            }
            let result = core
                .user_agent_call_on(&registry, &agent_id, || {
                    session.set_option(&params.option_id, &params.value)
                })
                .await;
            match result {
                Ok(options) => {
                    let generation = self.state.lock().unwrap().generation;
                    self.handle(generation, SessionEvent::Options(options));
                    if persist {
                        Self::save_option(
                            &core,
                            &params.thread_id,
                            &params.option_id,
                            &params.value,
                        )?;
                    }
                    let options = self.state.lock().unwrap().options.clone();
                    return Ok(OptionsResult { options });
                }
                Err(error) if agent.retry_option_on_resume(&params.option_id, &error) => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(before) = before {
            *before = self.live_options();
        }
        self.attach_for(
            Some((&params.option_id, &params.value)),
            super::attachment::RestoreMode::All,
            persist,
        )
        .await?;
        let options = self.state.lock().unwrap().options.clone();
        Ok(OptionsResult { options })
    }

    pub(super) fn request_index(&self, core: &Core) {
        if self.state.lock().unwrap().index_pending.any() {
            core.index_requested.notify_one();
        }
    }

    pub(super) fn save_option(core: &Core, thread_id: &str, id: &str, value: &str) -> Result<()> {
        core.home.change_state(|state| {
            let options = &mut state
                .threads
                .entry(thread_id.to_owned())
                .or_default()
                .options;
            remove_incompatible_option(thread_id, options, id);
            options.insert(id.to_owned(), value.to_owned());
        })
    }

    // Dropping the reply waiter on disconnect must not cancel an adapter write.
    pub(crate) fn dispatch_response(
        self: Arc<Self>,
        params: ThreadRespondParams,
        guard: Option<(String, String)>,
        device: String,
    ) -> tokio::task::JoinHandle<Result<()>> {
        tokio::spawn(async move { self.respond_guarded(params, guard, &device).await })
    }

    pub(crate) async fn respond_guarded(
        self: &Arc<Self>,
        params: ThreadRespondParams,
        guard: Option<(String, String)>,
        _device: &str,
    ) -> Result<()> {
        let core = self.core();
        let suggested = params
            .request_id
            .starts_with(arco_agent_api::SUGGESTED_REPLY);
        let submission = if suggested
            || (cfg!(feature = "codex")
                && self
                    .state
                    .lock()
                    .unwrap()
                    .async_question(&params.request_id))
        {
            let gate = self
                .route_gate
                .try_read()
                .map_err(|_| crate::conversation::busy())?;
            Some(gate)
        } else {
            None
        };
        let _operation = if suggested {
            self.operations
                .try_lock()
                .map_err(|_| crate::conversation::busy())?
        } else {
            self.operations.lock().await
        };
        core.check_thread_visible(&params.thread_id)?;
        let mut answer = None;
        let approves;
        let (session, generation) = {
            let mut state = self.state.lock().unwrap();
            let index = *state
                .pending
                .get(&params.request_id)
                .ok_or_else(|| not_found("Request is no longer pending"))?;
            let arco_proto::ItemKind::Request(request) = &state.items[index].kind else {
                return Err(not_found("Request is no longer pending"));
            };
            // Only an allowing answer to the agent's own request to leave its plan approves a
            // plan that ends after it. Allowing an ordinary tool while planning approves nothing.
            let leaves_plan = request.call_id.as_deref().is_some_and(|call| {
                state.items.iter().rev().any(|item| {
                    matches!(&item.kind, arco_proto::ItemKind::ToolCall(tool)
                        if tool.call_id == call
                            && tool.name.as_deref().is_some_and(super::events::leaves_plan))
                })
            });
            approves = leaves_plan
                && match (&request.body, &params.resolution) {
                    (
                        arco_proto::RequestBody::Permission { options },
                        arco_proto::RequestResolution::Selected { option_id },
                    ) => options.iter().any(|o| {
                        o.id == *option_id
                            && matches!(
                                o.kind,
                                arco_proto::PermissionOptionKind::AllowOnce
                                    | arco_proto::PermissionOptionKind::AllowAlways
                            )
                    }),
                    _ => false,
                };
            if state.summary.id != params.thread_id
                || request.request_id != params.request_id
                || request.resolution.is_some()
            {
                return Err(not_found("Request is no longer pending"));
            }
            if submission.is_some() {
                if suggested {
                    if state.suggested_answer.is_some() {
                        return Err(crate::conversation::busy());
                    }
                    if state.suggested_reply.as_ref() != Some(&params.request_id)
                        || state.items[index].id != params.request_id
                    {
                        return Err(not_found("Suggested reply expired"));
                    }
                    answer = super::choices::reply(&params.resolution)?;
                    if answer.is_some() && (state.active() || !state.queue.is_empty()) {
                        return Err(crate::conversation::busy());
                    }
                } else {
                    #[cfg(feature = "codex")]
                    {
                        answer =
                            arco_agent_codex::async_questions::reply(request, &params.resolution)?;
                    }
                }
                if answer.is_some() && state.relay.uncertain(&params.request_id) {
                    return Err(AgentError::new(
                        ErrorCode::DeliveryUnknown,
                        "Check native history before retrying",
                    ));
                }
                // An answer goes before what rests, like any other message of the user.
                let held = state.queue_held && !state.queue_rests;
                if answer.is_some() && (state.blocking_input() || held) {
                    return Err(crate::conversation::busy());
                }
            }
            let session = state.session.clone();
            if session.is_none() && state.following.is_none() {
                return Err(bad_request("Thread is not attached"));
            }
            if let Some((incarnation, action)) = &guard {
                state.relay.claim(incarnation, &params.request_id, action)?;
            }
            // Set before the answer goes out: the agent may leave its plan before this returns.
            // Only an allowing answer given while the session plans can end that plan; any other
            // answer, including a refusal, approves nothing.
            state.user_resolved = approves
                && state
                    .options
                    .iter()
                    .any(|o| o.current_value == super::events::PLAN);
            (session, state.generation)
        };
        let submitting_choice = suggested && answer.is_some();
        let result = async {
            if submission.is_some() {
                // Hold the operation lock through resolution so two clients cannot send twice.
                if let Some(text) = answer {
                    let before = self.before_words();
                    let content = vec![arco_proto::ContentBlock::Text { text }];
                    let mode = if suggested {
                        super::submission::Input::Suggestion(&params)
                    } else {
                        // The question can outlive its turn. Its answer then starts the next one.
                        let joins = self.steer_target(&content).is_some();
                        super::submission::Input::Message(
                            joins.then_some(arco_proto::rpc::ThreadSendMode::Steer),
                        )
                    };
                    if core.membership_ready(&params.thread_id).await {
                        let attempt = (_device.to_owned(), crate::home::secret(16)?);
                        self.submit_bound(
                            &core,
                            &params.thread_id,
                            content,
                            mode,
                            Some(attempt),
                            None,
                        )
                        .await?;
                    } else {
                        self.dispatch_input(content, mode, None).await?;
                    }
                    self.user_wrote(&before);
                }
                return Ok(());
            }
            let Some(session) = &session else {
                return self.answer_native_child(&params).await;
            };
            session
                .respond(&params.request_id, params.resolution.clone())
                .await
        }
        .await;
        if let Err(error) = result {
            {
                let mut state = self.state.lock().unwrap();
                if state.generation == generation {
                    state.user_resolved = false;
                }
            }
            if suggested {
                let mut state = self.state.lock().unwrap();
                if state.suggested_reply.as_ref() == Some(&params.request_id) {
                    let started = state.suggested_answer.take().is_some();
                    let rejected = error.code != ErrorCode::DeliveryUnknown
                        && (!started
                            || crate::conversation::proven_rejection(error.code)
                            || error.code == ErrorCode::AuthRequired);
                    state.refresh_choice(&core, &params.request_id, rejected);
                    if started
                        && state.status == ThreadStatus::Running
                        && (rejected || !state.suggestion_progress)
                    {
                        state.status = ThreadStatus::Error;
                        state.update_status();
                        state.changed(&core);
                    }
                }
            }
            if submission.is_some() && error.code == ErrorCode::DeliveryUnknown {
                let mut state = self.state.lock().unwrap();
                if state.generation == generation {
                    state.relay.mark_uncertain(&params.request_id);
                }
            }
            // Validation fails before the adapter writes. An unknown transport
            // outcome must stay claimed, even if a second client retries.
            if error.code == ErrorCode::BadRequest
                && let Some((_, action)) = &guard
            {
                let mut state = self.state.lock().unwrap();
                if state.generation == generation {
                    state.relay.reject_invalid(&params.request_id, action);
                }
            }
            return Err(error);
        }
        if submitting_choice || session.is_none() {
            return Ok(());
        }
        {
            let mut state = self.state.lock().unwrap();
            // A replaced session keeps nothing of an answer to the one before.
            if state.generation != generation {
                state.user_resolved = false;
            }
            if state.generation == generation
                && guard
                    .as_ref()
                    .is_none_or(|(_, action)| state.relay.matches(&params.request_id, action))
                && let Some(event) = state.resolve(&params.request_id, params.resolution)
            {
                state.emit(&core, event);
                state.update_status();
                state.changed(&core);
            }
        }
        if self.ready_to_send() {
            let thread = self.clone();
            tokio::spawn(async move { thread.send_queued().await });
        }
        Ok(())
    }

    pub(crate) fn overlay_changed(&self) -> ThreadSummary {
        let core = self.core();
        let (mut state, activity) = self.state_for_summary(&core, None);
        let thread = core.overlay_observed(state.summary.clone(), activity.as_ref());
        state.emit(
            &core,
            ThreadEvent::Summary {
                thread: thread.clone(),
            },
        );
        core.publish(ServerEvent::ThreadsUpserted {
            threads: vec![thread.clone()],
        });
        thread
    }

    pub(crate) fn acknowledge_failure(&self, failure_id: &str) -> ThreadSummary {
        let core = self.core();
        let mut state = self.state.lock().unwrap();
        if state.summary.status == ThreadStatus::Error
            && state.summary.unseen_failure_id.as_deref() == Some(failure_id)
        {
            state.summary.unseen_failure_id = None;
            state.changed_without_bump(&core);
        }
        core.overlay(state.summary.clone())
    }

    pub(crate) async fn detach(&self, force: bool) -> Result<()> {
        let _operation = self.operations.lock().await;
        // `take_session` checks again. Here it comes before the question about other processes.
        self.state.lock().unwrap().check_detach()?;
        let background = self.background_processes();
        if !force && background > 0 {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                format!(
                    "{background} background process(es) in this agent runtime are still running"
                ),
            ));
        }
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        self.release(false, None).await?;
        let core = self.core();
        core.registry()
            .release_requested(&agent_id, || core.sessions.has_live(&agent_id))
            .await;
        Ok(())
    }
}
