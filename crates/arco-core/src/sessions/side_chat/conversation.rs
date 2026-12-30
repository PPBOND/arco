use super::*;

struct Source {
    thread: Arc<Thread>,
    summary: ThreadSummary,
    attached: Option<Arc<dyn Session>>,
    registry: Arc<Registry>,
}

impl Chat {
    pub(super) fn finish_error(&mut self, error: AgentError) -> AgentError {
        if matches!(
            error.code,
            ErrorCode::AuthRequired | ErrorCode::HistoryChanged
        ) || self
            .native
            .as_ref()
            .is_some_and(|fork| fork.submitting || !fork.session.can_continue())
        {
            self.ended = true;
            self.native = None;
        }
        if self.ended && error.code != ErrorCode::HistoryChanged {
            let mut ended = side_ended();
            ended.message.push(' ');
            ended.message.push_str(&error.message);
            ended
        } else {
            error
        }
    }

    pub(super) async fn ask(
        &mut self,
        core: &Arc<Core>,
        params: &SideChatParams,
        controls: &mut mpsc::Receiver<Control>,
    ) -> Result<String> {
        if self.ended {
            return Err(side_ended());
        }
        let source = self.resolve_source(core, params)?;
        let _work = source.thread.begin_side_chat();
        if is_codex(&source.summary.agent_id) {
            self.ask_fork(core, &source, params, controls).await
        } else {
            // Native controls (including Magpie) cancel by dropping this specific
            // request. Session-level steering would write to the main conversation.
            let answer = self.ask_control(core, &source, params);
            tokio::pin!(answer);
            loop {
                tokio::select! {
                    biased;
                    result = &mut answer => break result,
                    Some(control) = controls.recv() => match control.action {
                        SideChatAction::Interrupt => {
                            let _ = control.reply.send(Ok(()));
                            break Err(AgentError::new(ErrorCode::Busy, arco_proto::rpc::SIDE_INTERRUPTED));
                        }
                        SideChatAction::Steer { .. } => {
                            let _ = control.reply.send(Err(bad_request("This side chat cannot be steered")));
                        }
                    }
                }
            }
        }
    }

    fn resolve_source(&mut self, core: &Arc<Core>, params: &SideChatParams) -> Result<Source> {
        core.check_thread_visible(&params.id.thread_id)?;
        let thread = core.sessions.get(&params.id.thread_id).ok_or_else(|| {
            AgentError::new(
                ErrorCode::Busy,
                "Open the main conversation before asking a side question",
            )
        })?;
        let (summary, attached) = thread.side_source();
        if !summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "This conversation is read-only",
            ));
        }
        core.check_agent_enabled(&summary.agent_id)?;
        if !params.inference.inherits() {
            if !is_codex(&summary.agent_id) {
                return Err(bad_request(
                    "This agent only supports inherited side chat settings",
                ));
            }
            thread.check_side_options(&params.inference, None)?;
        }
        let registry = core.registry();
        // Discovery and settings refreshes publish a new registry even for an
        // unrelated agent. Only replacing the source registration ends this chat.
        if self.registry.as_ref().is_some_and(|old| {
            !Arc::ptr_eq(old, &registry) && !old.same_registration(&registry, &summary.agent_id)
        }) {
            return Err(AgentError::new(
                ErrorCode::AuthRequired,
                "The side chat account or runtime changed. Reopen the side chat.",
            ));
        }
        self.registry = Some(registry.clone());
        Ok(Source {
            thread,
            summary,
            attached,
            registry,
        })
    }

    async fn start_fork(
        &mut self,
        source: &Source,
        boundary: Option<&str>,
        cursor: Cursor,
        initial_reference: String,
    ) -> Result<()> {
        let Source {
            registry,
            summary,
            attached,
            ..
        } = source;
        let access = registry.enter(&summary.agent_id, true).await?;
        let source = SideChatSource {
            native_id: &summary.native_id,
            cwd: summary.cwd.as_deref().map(std::path::Path::new),
            last_turn_id: boundary,
        };
        let session = match attached {
            Some(parent) => parent.fork_side_chat(source).await?,
            None => {
                registry
                    .get(&summary.agent_id)?
                    .fork_side_chat(source)
                    .await?
            }
        };
        if self
            .account
            .as_ref()
            .is_some_and(|account| account != session.account())
        {
            return Err(AgentError::new(
                ErrorCode::AuthRequired,
                "The side chat account or runtime changed. Reopen the side chat.",
            ));
        }
        self.account
            .get_or_insert_with(|| session.account().clone());
        self.native = Some(Fork {
            session,
            _access: access,
            cursor,
            initial_reference,
            submitting: false,
        });
        Ok(())
    }

    fn effective_inference(
        thread: &Thread,
        fork: &Fork,
        params: &SideChatParams,
    ) -> Result<SideChatOptions> {
        if !params.inference.inherits() {
            // Opening a fork can race an option change. Check its actual model
            // and the current catalog again before starting a billable turn.
            thread.check_side_options(&params.inference, Some(fork.session.model()))?;
        }
        // Some Codex sessions report null for model-default reasoning.
        // Send the catalog's effective default when following again, since
        // omitting effort would retain the previous child override.
        let mut inference = params.inference.clone();
        if fork.session.reasoning_effort().is_none() {
            let state = thread.state.lock().unwrap();
            let inherited = state
                .options
                .iter()
                .find(|o| o.id == "effort")
                .filter(|o| {
                    o.choices
                        .iter()
                        .any(|choice| choice.value == o.current_value && !choice.danger)
                })
                .map(|o| o.current_value.clone());
            if inference.effort.is_some() && inherited.is_none() {
                return Err(bad_request(
                    "Cannot restore an unknown parent reasoning effort",
                ));
            }
            inference.effort = inference.effort.or(inherited);
        }
        Ok(inference)
    }

    async fn ask_fork(
        &mut self,
        core: &Arc<Core>,
        source: &Source,
        params: &SideChatParams,
        controls: &mut mpsc::Receiver<Control>,
    ) -> Result<String> {
        let Source {
            thread,
            summary,
            attached,
            ..
        } = source;
        let question = params.question.as_str();
        let (mut delta, mut cursor, boundary) =
            thread.side_reference(self.native.as_ref().map(|fork| &fork.cursor), params.follow)?;
        if self.native.is_none() {
            self.start_fork(
                source,
                boundary.as_deref(),
                cursor.take().expect("first native projection"),
                std::mem::take(&mut delta),
            )
            .await?;
        }
        let fork = self.native.as_mut().expect("initialized fork");
        let inference = Self::effective_inference(thread, fork, params)?;
        let reference = if cursor.is_none() {
            Cow::Borrowed(fork.initial_reference.as_str())
        } else {
            combine_reference(&fork.initial_reference, &delta)
        };
        let charge = Charge::admit(core, thread, question, &reference, true).await?;
        if let Some(parent) = attached {
            parent.verify_side_chat(fork.session.as_ref())?;
        }
        if let Some(charge) = &charge {
            charge.confirm_target(
                &summary.agent_id,
                attached.as_deref(),
                Some(fork.session.model()),
            )?;
        }
        let trace = Arc::new(SubmissionTrace::default());
        fork.submitting = true;
        let answer = Charge::submit(charge, trace.clone(), async {
            let drive = async {
                while let Some(control) = controls.recv().await {
                    let result = fork.session.control(&control.action).await;
                    let _ = control.reply.send(result);
                }
                std::future::pending::<()>().await
            };
            tokio::select! {
                biased;
                _ = drive => unreachable!(),
                result = fork.session.ask(question, &reference, &inference) => result,
            }
        })
        .await;
        fork.submitting = false;
        if answer.is_ok() || (trace.turn.get().is_some() && fork.session.can_continue()) {
            fork.initial_reference.clear();
            if let Some(cursor) = cursor {
                fork.cursor = cursor;
            }
        }
        answer
    }

    async fn ask_control(
        &mut self,
        core: &Arc<Core>,
        source: &Source,
        params: &SideChatParams,
    ) -> Result<String> {
        let Source {
            thread,
            summary,
            attached,
            registry,
        } = source;
        let question = params.question.as_str();
        self.check_control_support(core, registry, summary, params)
            .await?;
        let newly_attached =
            if attached.is_none() && arco_proto::harness_of(&summary.agent_id) == "magpie" {
                // A conversation that moves to another agent must not get its old session back.
                let _gate = thread
                    .route_gate
                    .try_read()
                    .map_err(|_| crate::conversation::busy())?;
                let _operation = thread.operations.lock().await;
                Some(thread.attach(None).await?)
            } else {
                None
            };
        let session = attached
            .as_ref()
            .or(newly_attached.as_ref())
            .ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotResumable,
                    "Open a live conversation to use this agent's native side question",
                )
            })?;
        if self
            .native_control
            .as_ref()
            .is_some_and(|old| !old.ptr_eq(&Arc::downgrade(session)))
        {
            return Err(AgentError::new(
                ErrorCode::AuthRequired,
                "The side chat runtime changed. Reopen the side chat.",
            ));
        }
        self.native_control = Some(Arc::downgrade(session));
        let _access = registry.enter(&summary.agent_id, true).await?;
        let history = self.control_history();
        let prompt = arco_agent_api::side_question_with_history(question, &history);
        let charge = Charge::admit(core, thread, &prompt, "", true).await?;
        if let Some(charge) = &charge {
            charge.confirm_target(&summary.agent_id, Some(session.as_ref()), None)?;
        }
        let mut answer = Charge::submit(
            charge,
            Arc::default(),
            session.clone().ask_side_chat(question, &history),
        )
        .await?;
        answer.truncate(answer.floor_char_boundary(ANSWER_BYTES.min(answer.len())));
        self.remember_answer(question, answer)
    }

    async fn check_control_support(
        &self,
        core: &Arc<Core>,
        registry: &Arc<Registry>,
        summary: &ThreadSummary,
        params: &SideChatParams,
    ) -> Result<()> {
        // A snapshot cannot tell what an agent supports whose process does not run yet.
        let supported = registry
            .get(&summary.agent_id)?
            .snapshot()
            .is_some_and(|info| info.capabilities.side_question)
            || core
                .agent_info(&summary.agent_id)
                .await?
                .capabilities
                .side_question;
        if !supported {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "This agent does not support isolated side questions",
            ));
        }
        if !params.follow {
            return Err(bad_request(
                "This agent uses its current native context and cannot freeze it",
            ));
        }
        Ok(())
    }

    fn remember_answer(&mut self, question: &str, answer: String) -> Result<String> {
        if answer.trim().is_empty() {
            return Err(bad_request("The agent returned an empty side chat answer"));
        }
        if self.exchanges.len() == 4 {
            self.exchanges.pop_front();
        }
        self.exchanges.push_back((question.into(), answer.clone()));
        Ok(answer)
    }

    pub(super) fn control_history(&self) -> Vec<SideExchange<'_>> {
        let mut budget = REFERENCE_BYTES;
        let mut rows = Vec::new();
        for (prior, answer) in self.exchanges.iter().rev() {
            let question = tail(prior, 1024);
            let response = tail(answer, 3072);
            let size = question.len() + response.len();
            if size > budget {
                break;
            }
            budget -= size;
            rows.push(SideExchange { question, response });
        }
        rows.reverse();
        rows
    }
}
