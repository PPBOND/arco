use super::*;

impl State {
    fn steer_target(&self) -> Option<&str> {
        if self.closed || self.interrupted || !self.permissions.is_empty() {
            return None;
        }
        self.prompts.front().map(String::as_str)
    }
}

impl ClaudeSession {
    async fn send_input(&self, content: Vec<ContentBlock>, expected: Option<&str>) -> Result<()> {
        arco_agent_api::preparing_prompt();
        let blocks = prompt_blocks(&content)?;
        let id = uuid()?;
        let mut message = json!({
            "type":"user","uuid":id,"session_id":self.id,"parent_tool_use_id":null,
            "message":{"role":"user","content":blocks}
        });
        let _writes = self.writes.lock().await;
        arco_agent_api::claim_prompt(self)?;
        {
            let mut state = self.state.lock().unwrap();
            if expected.is_some() && state.steer_target() != expected {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Claude turn changed or is waiting for input",
                ));
            }
            if state.closed {
                return Err(AgentError::new(
                    ErrorCode::AgentUnavailable,
                    "Claude process closed",
                ));
            }
            let active = state.timeline.turn.clone();
            state.request_timing = None;
            state.usage.output_speed = None;
            let steering = state.steer_target().is_some();
            if steering && arco_agent_api::ARCO_MESSAGE.try_with(|_| ()).is_ok() {
                // Claude takes it up in this turn as soon as the running tools are done.
                state.waiting.insert(id.clone());
            } else if steering {
                message["priority"] = json!("now");
            }
            if expected.is_none() && arco_agent_api::SINGLE_SUBMISSION.try_with(|_| ()).is_ok() {
                state.managed_prompts.insert(id.clone());
            }
            if state.prompts.is_empty() {
                state.last_request = None;
            }
            state.prompts.push_back(id.clone());
            let mut events = vec![SessionEvent::Usage(state.usage.clone())];
            state.timeline.user(&id, content, steering, &mut events);
            state.timeline.turn = state.prompts.front().cloned().or(active);
            let suggested = arco_agent_api::SUGGESTED_INPUT.try_with(|_| ()).is_ok();
            for event in events {
                self.emit(match event {
                    SessionEvent::Item(item)
                        if suggested
                            && matches!(item.kind, arco_proto::ItemKind::UserMessage { .. }) =>
                    {
                        SessionEvent::SuggestedEcho(item)
                    }
                    event => event,
                });
            }
            if !suggested {
                self.emit(SessionEvent::Status(state.status()));
            }
        }
        self.process.begin_user_work();
        arco_agent_api::writing_prompt(Some(expected.unwrap_or(&id)));
        let sent = self.write(message).await;
        if sent.is_err() {
            let mut state = self.state.lock().unwrap();
            state.request_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            state.managed_prompts.remove(&id);
            state.waiting.remove(&id);
            state.prompts.retain(|prompt| *prompt != id);
            state.timeline.turn = state.prompts.front().cloned();
            self.emit(SessionEvent::Status(if expected.is_some() {
                state.status()
            } else {
                ThreadStatus::Error
            }));
        }
        sent
    }

    /// Takes back a message that Claude has not taken up yet.
    async fn withdraw(&self, id: String) {
        let request = json!({"subtype":"cancel_async_message","message_uuid":id});
        let reply = self.control(request, Duration::from_secs(5)).await;
        if !reply.is_ok_and(|reply| reply["cancelled"] == true) {
            return;
        }
        let mut state = self.state.lock().unwrap();
        state.waiting.remove(&id);
        state.prompts.retain(|prompt| *prompt != id);
        if state.timeline.turn.as_ref() == Some(&id) {
            state.timeline.turn = state.prompts.front().cloned();
        }
        self.emit(SessionEvent::Unread { item_id: id });
        self.emit(SessionEvent::Status(state.status()));
    }
}

#[async_trait]
impl Session for ClaudeSession {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.state.lock().unwrap().options())
    }

    fn steerable_turn(&self) -> Option<String> {
        self.state.lock().unwrap().steer_target().map(str::to_owned)
    }

    async fn steer(&self, turn: &str, content: Vec<ContentBlock>) -> Result<()> {
        self.send_input(content, Some(turn)).await
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        self.send_input(content, None).await
    }

    async fn interrupt(&self) -> Result<()> {
        let waiting: Vec<_> = {
            let mut state = self.state.lock().unwrap();
            state.interrupted = !state.prompts.is_empty();
            state.request_timing = None;
            state.usage.output_speed = None;
            self.emit(SessionEvent::Usage(state.usage.clone()));
            let behind = state.prompts.iter().skip(1);
            behind
                .filter(|id| state.waiting.contains(*id))
                .cloned()
                .collect()
        };
        // Claude would begin a turn with them as soon as this one has stopped.
        for id in waiting {
            self.withdraw(id).await;
        }
        if let Err(error) = self
            .control(json!({"subtype":"interrupt"}), Duration::from_secs(15))
            .await
        {
            self.state.lock().unwrap().interrupted = false;
            return Err(error);
        }
        Ok(())
    }

    async fn set_option(&self, option_id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        if value.is_empty() {
            return Err(bad_request("Claude option value cannot be empty"));
        }
        let _writes = self.writes.lock().await;
        let mut request = match option_id {
            "model" => json!({"subtype":"set_model","model":value}),
            "mode" => json!({"subtype":"set_permission_mode","mode":value}),
            "effort" => {
                let state = self.state.lock().unwrap();
                if state.status() != ThreadStatus::Idle {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Wait for the current turn to finish before changing effort",
                    ));
                }
                if !state.options().iter().any(|option| {
                    option.id == "effort"
                        && option.choices.iter().any(|choice| choice.value == value)
                }) {
                    return Err(bad_request(
                        "Effort level is unavailable for the current model",
                    ));
                }
                json!({"subtype":"apply_flag_settings","settings":{"effortLevel":value}})
            }
            "speed" => {
                let state = self.state.lock().unwrap();
                if state.status() != ThreadStatus::Idle {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Wait for the current turn to finish before changing speed",
                    ));
                }
                if !state.options().iter().any(|option| option.id == "speed") {
                    return Err(bad_request(
                        "Fast mode is unavailable for the current model",
                    ));
                }
                json!({"subtype":"apply_flag_settings","settings":{"fastMode":fast(value)?}})
            }
            "ultracode" => {
                let state = self.state.lock().unwrap();
                if state.status() != ThreadStatus::Idle {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        "Wait for the current turn to finish before changing Ultracode",
                    ));
                }
                if state.ultracode.is_none() {
                    return Err(bad_request("Ultracode is unavailable"));
                }
                json!({"subtype":"apply_flag_settings","settings":{"ultracode":ultracode(value)?}})
            }
            _ => return Err(bad_request(format!("Unknown Claude option: {option_id}"))),
        };
        // Claude clears Ultracode on an effort update unless it travels with the flag.
        if matches!(option_id, "effort" | "speed")
            && let Some(enabled) = self.state.lock().unwrap().ultracode
        {
            request["settings"]["ultracode"] = json!(enabled);
        }
        self.control(request, Duration::from_secs(15)).await?;
        let settings = if option_id == "model" {
            self.read_settings().await
        } else {
            Value::Null
        };
        let mut state = self.state.lock().unwrap();
        match option_id {
            "model" => {
                value.clone_into(&mut state.model);
                state.apply_settings(&settings);
                self.emit(SessionEvent::Model(Some(value.to_owned())));
            }
            "mode" => value.clone_into(&mut state.mode),
            "effort" => value.clone_into(&mut state.effort),
            "speed" => value.clone_into(&mut state.speed),
            "ultracode" => state.ultracode = Some(ultracode(value)?),
            _ => unreachable!(),
        }
        let options = state.options();
        self.emit(SessionEvent::Options(options.clone()));
        Ok(options)
    }

    async fn respond(&self, request_id: &str, resolution: RequestResolution) -> Result<()> {
        let _writes = self.writes.lock().await;
        let (permission, answer) = {
            let mut state = self.state.lock().unwrap();
            let permission = state.permissions.get(request_id).ok_or_else(|| {
                AgentError::new(
                    ErrorCode::NotFound,
                    "Claude permission request is no longer pending",
                )
            })?;
            let answer = permission.answer(&resolution)?;
            (state.permissions.remove(request_id).unwrap(), answer)
        };
        let sent = self
            .write(json!({"type":"control_response","response":{
                "subtype":"success","request_id":request_id,"response":answer
            }}))
            .await;
        let mut state = self.state.lock().unwrap();
        if sent.is_ok() {
            self.emit(resolved(permission, resolution));
            self.emit(SessionEvent::Status(state.status()));
        } else if !state.closed && !state.prompts.is_empty() {
            state.permissions.insert(request_id.into(), permission);
        }
        sent
    }

    async fn rewind_files(
        &self,
        user_message_id: &str,
        dry_run: bool,
    ) -> Result<RewindFilesResult> {
        history::validate_id(user_message_id)
            .map_err(|_| bad_request("Invalid Claude user-message UUID"))?;
        let _writes = self.writes.lock().await;
        if self.state.lock().unwrap().status() != ThreadStatus::Idle {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the current turn to finish before rewinding files",
            ));
        }
        let reply = self
            .control(
                json!({"subtype":"rewind_files","user_message_id":user_message_id,"dry_run":dry_run}),
                Duration::from_secs(30),
            )
            .await?;
        // A real rewind has already changed the files when Claude answers, so only `canRewind`
        // decides the outcome and a detail field Arco cannot read is dropped, not reported.
        let can_rewind = reply
            .get("canRewind")
            .and_then(Value::as_bool)
            .ok_or_else(|| AgentError::new(ErrorCode::Internal, "Invalid Claude rewind result"))?;
        let files_changed = reply
            .get("filesChanged")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(RewindFilesResult {
            can_rewind,
            dry_run,
            error: string(&reply, "error").map(str::to_owned),
            files_changed,
            insertions: reply.get("insertions").and_then(Value::as_u64),
            deletions: reply.get("deletions").and_then(Value::as_u64),
            skipped_links: reply
                .get("skippedLinks")
                .and_then(|links| {
                    links
                        .as_u64()
                        .or_else(|| links.as_array().map(|paths| paths.len() as u64))
                })
                .unwrap_or_default(),
        })
    }

    async fn side_question(&self, question: &str) -> Result<String> {
        let request = json!({"subtype":"side_question","question":question});
        let reply = self.side_control(request).await?;
        string(&reply, "response")
            .map(str::to_owned)
            .ok_or_else(|| AgentError::new(ErrorCode::Internal, "Claude Code gave no answer"))
    }

    async fn ask_side_chat(
        self: Arc<Self>,
        question: &str,
        history: &[arco_agent_api::SideExchange<'_>],
    ) -> Result<String> {
        let structured = {
            let state = self.state.lock().unwrap();
            string(&state.initialize, "claude_code_version").is_some_and(has_native_side_history)
        };
        let request = if structured && !history.is_empty() {
            json!({"subtype": "side_question", "question": question, "history": history})
        } else {
            let question = arco_agent_api::side_question_with_history(question, history);
            json!({"subtype": "side_question", "question": question})
        };
        let reply = self.side_control(request).await?;
        if reply["synthetic"] == true || !reply["refusal_fallback"].is_null() {
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "Claude Code did not return a side chat answer from its original model",
            ));
        }
        string(&reply, "response")
            .map(str::to_owned)
            .ok_or_else(|| {
                AgentError::new(ErrorCode::Internal, "Claude Code gave no side chat answer")
            })
    }

    async fn detach(&self) {
        let _ = self.process.stop().await;
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.process.wire_log()
    }

    fn child_launches(&self) -> Vec<(String, i64)> {
        self.process.child_launches()
    }

    fn runtime_pid(&self) -> Option<u32> {
        Some(self.process.id())
    }

    fn exit_background_count(&self) -> Option<usize> {
        self.process.exit_background_count(false)
    }

    fn background_processes(&self) -> usize {
        self.process.background_processes()
    }
}

impl ClaudeSession {
    async fn side_control(&self, request: Value) -> Result<Value> {
        let mut cancel = SideControl {
            session: self.weak.clone(),
            id: format!("{SIDE_CONTROL_PREFIX}{}", uuid()?),
            complete: false,
        };
        let reply = self
            .control_with_id(cancel.id.clone(), request, None)
            .await?;
        cancel.complete = true;
        Ok(reply)
    }
}
