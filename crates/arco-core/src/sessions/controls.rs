use super::{
    AgentError, Arc, ConfigOption, Core, ErrorCode, NoticeLevel, OptionsResult, Ordering, Result,
    ServerEvent, SessionEvent, Thread, ThreadEvent, ThreadRespondParams, ThreadSetOptionParams,
    ThreadStatus, ThreadSummary, bad_request, not_found, remove_incompatible_option,
};

impl Thread {
    pub(crate) async fn interrupt(&self) -> Result<()> {
        // Local Stop can cancel an in-progress takeover before it releases operations.
        let held = self.stop_takeover();
        let _operation = self.operations.lock().await;
        self.interrupt_locked(Some(held), None).await
    }

    pub(crate) async fn interrupt_relay(
        &self,
        params: arco_proto::rpc::RelayInterruptParams,
    ) -> Result<()> {
        let _operation = self.operations.lock().await;
        self.interrupt_locked(None, Some(params)).await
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
    ) -> Result<()> {
        let core = self.core();
        let session = {
            let mut state = self.state.lock().unwrap();
            if let Some(params) = guard {
                if !state.active() || state.session.is_none() {
                    return Err(bad_request("Turn ended"));
                }
                state.relay.check_turn(&params)?;
            }
            let held = held.unwrap_or_else(|| self.stop_takeover());
            state.relay.turn = None;
            if held {
                let notice = state.notice_with_level(
                    NoticeLevel::Warning,
                    "Takeover paused. Resume or cancel it.".into(),
                );
                state.emit(&core, notice);
            }
            if state.managed || held {
                if !state.queue.is_empty() && !state.queue_held {
                    state.queue_stopped = true;
                    state.queue_held = true;
                    state.wake_route_if_ready();
                    let notice = state.notice_with_level(
                        NoticeLevel::Warning,
                        "Stopped. Resume or discard held messages before sending again.".into(),
                    );
                    state.emit(&core, notice);
                }
                if !state.active() {
                    return Ok(());
                }
            } else {
                state.clear_queue(&core);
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
        let member = core.membership_ready(&params.thread_id).await;
        let _operation = self.operations.lock().await;
        if member {
            let snapshot = self.snapshot(Some(1));
            if !snapshot.queue.is_empty()
                && (params.option_id == "model"
                    || snapshot.options.iter().any(|o| {
                        o.id == params.option_id && o.category == arco_proto::ConfigCategory::Model
                    }))
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Resolve queued input before changing models",
                ));
            }
            core.admit_model_change(snapshot, &params).await?;
        }
        let id = params.thread_id.clone();
        let updated = self.apply_option_locked(params, true).await?;
        if member {
            let agent = self.state.lock().unwrap().summary.agent_id.clone();
            core.remember_explicit_settings(id, agent, &updated.options)
                .await?;
        }
        Ok(updated)
    }

    pub(crate) async fn apply_option(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
        persist: bool,
    ) -> Result<OptionsResult> {
        let _operation = self.operations.lock().await;
        self.apply_option_locked(params, persist).await
    }

    pub(crate) fn confirmed_options(&self) -> Vec<ConfigOption> {
        let session = self.state.lock().unwrap().session.clone();
        session
            .and_then(|session| session.current_options())
            .unwrap_or_else(|| self.state.lock().unwrap().options.clone())
    }

    async fn apply_option_locked(
        self: &Arc<Self>,
        params: ThreadSetOptionParams,
        persist: bool,
    ) -> Result<OptionsResult> {
        let core = self.core();
        let (agent_id, live) = {
            let state = self.state.lock().unwrap();
            (state.summary.agent_id.clone(), state.session.is_some())
        };
        let registry = core.registry();
        let agent = registry.get(&agent_id)?;
        if !agent.resume_option_requires_detach(&params.option_id)
            && (live || !agent.resume_option_at_launch(&params.option_id))
        {
            let session = self
                .attach_for(None, Some(&params.option_id), persist)
                .await?;
            let result = core
                .user_agent_call_on(&registry, &agent_id, || {
                    session.set_option(&params.option_id, &params.value)
                })
                .await;
            match result {
                Ok(options) => {
                    let generation = self.state.lock().unwrap().generation;
                    self.handle(generation, SessionEvent::Options(options.clone()));
                    if persist {
                        Self::save_option(
                            &core,
                            &params.thread_id,
                            &params.option_id,
                            &params.value,
                        )?;
                    }
                    return Ok(OptionsResult { options });
                }
                Err(error) if agent.retry_option_on_resume(&params.option_id, &error) => {}
                Err(error) => return Err(error),
            }
        }
        self.attach_for(Some((&params.option_id, &params.value)), None, persist)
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
    ) -> tokio::task::JoinHandle<Result<()>> {
        tokio::spawn(async move { self.respond_guarded(params, guard).await })
    }

    pub(crate) async fn respond_guarded(
        self: &Arc<Self>,
        params: ThreadRespondParams,
        guard: Option<(String, String)>,
    ) -> Result<()> {
        let _operation = self.operations.lock().await;
        let (session, generation) = {
            let mut state = self.state.lock().unwrap();
            if !state.pending.contains_key(&params.request_id) {
                return Err(not_found("Request is no longer pending"));
            }
            let session = state
                .session
                .clone()
                .ok_or_else(|| bad_request("Thread is not attached"))?;
            if let Some((incarnation, action)) = &guard {
                state.relay.claim(incarnation, &params.request_id, action)?;
            }
            (session, state.generation)
        };
        if let Err(error) = session
            .respond(&params.request_id, params.resolution.clone())
            .await
        {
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
        let core = self.core();
        {
            let mut state = self.state.lock().unwrap();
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
        let mut state = self.state.lock().unwrap();
        let thread = core.overlay(state.summary.clone());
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
        {
            let state = self.state.lock().unwrap();
            if !state.queue_ops.is_empty() || state.managed && !state.queue.is_empty() {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Resolve queued messages before detaching the managed session",
                ));
            }
        }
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
