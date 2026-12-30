use super::*;

impl State {
    pub(super) fn is_late_terminal_tool_update(&self, value: &Value) -> bool {
        let Some(call_id) = value["toolCallId"].as_str() else {
            return false;
        };
        let Some(draft) = self.tools.get(&format!("tool:{call_id}")) else {
            return false;
        };
        let prev_active = matches!(
            &draft.kind,
            ItemKind::ToolCall(tool)
                if matches!(tool.status, ToolStatus::Pending | ToolStatus::InProgress)
        );
        match value["status"].as_str() {
            Some("completed" | "failed" | "cancelled") => true,
            None => !prev_active,
            _ => false,
        }
    }

    pub(super) fn start_autonomous_turn(&mut self) {
        if self.turn.is_some() || self.replay.is_some() || self.closed {
            return;
        }
        self.turn = Some(Turn {
            id: self.id("turn"),
            since: Instant::now(),
            pending: 0,
            observed: false,
            autonomous: true,
            stopping: false,
            reply_closed: false,
            settle_gen: 0,
            settle_timer: None,
            active_tools: HashSet::new(),
            user: None,
            user_item_id: None,
            usage: None,
            steering: Steering::default(),
        });
        self.status_after_input(false);
    }

    pub(super) fn accepts_suggestion(&self, end: &str) -> bool {
        self.turn.is_none() && self.interactions.is_empty() && self.last_end.as_deref() == Some(end)
    }

    pub(super) fn schedule_autonomous_settle(
        &mut self,
        update: Option<&str>,
    ) -> Option<(u64, Duration)> {
        {
            let open_message = self.open.is_some();
            let interactions_empty = self.interactions.is_empty();
            let timings = self.timings;
            let turn = self
                .turn
                .as_mut()
                .filter(|turn| turn.autonomous && turn.pending == 0)?;
            match update {
                Some(
                    "agent_message_chunk"
                    | "agent_thought_chunk"
                    | "tool_call"
                    | "tool_call_update"
                    | "plan",
                ) => {
                    turn.reply_closed = false;
                    turn.settle_gen = turn.settle_gen.wrapping_add(1);
                }
                Some("usage_update") => {
                    turn.reply_closed = true;
                    turn.settle_gen = turn.settle_gen.wrapping_add(1);
                }
                _ => return None,
            }
            if !interactions_empty {
                return None;
            }
            let delay = if turn.reply_closed {
                if turn.active_tools.is_empty() {
                    timings.reply_closed
                } else {
                    // Bound waiting if usage_update arrived without a final tool completion event.
                    timings.tool_quiet
                }
            } else if !turn.active_tools.is_empty() {
                return None;
            } else if open_message {
                timings.message_quiet
            } else {
                timings.tool_quiet
            };
            Some((turn.settle_gen, delay))
        }
    }

    pub(super) fn sync_turbo(&mut self) {
        if self.turbo
            && (self
                .config
                .has_native_mode_value(mapping::ANTIGRAVITY_TURBO)
                || self.config.native_mode_value() != Some(mapping::ANTIGRAVITY_DEFAULT_MODE))
        {
            self.turbo = false;
        }
    }

    pub(super) fn options(&self) -> Vec<ConfigOption> {
        let mut options = self.config.options();
        if self.antigravity {
            mapping::ensure_antigravity_turbo_option(&mut options);
            if self.turbo
                && !self
                    .config
                    .has_native_mode_value(mapping::ANTIGRAVITY_TURBO)
                && let Some(mode) = options
                    .iter_mut()
                    .find(|option| option.category == ConfigCategory::Mode)
            {
                mode.current_value = mapping::ANTIGRAVITY_TURBO.into();
            }
        }
        if self.goose {
            arco_agent_api::normalize_goose_modes(&mut options);
        }
        options.extend(self.permission_preset.clone());
        if let Some(allowed) = self.child_tools {
            children::show(&mut options, allowed);
        }
        options
    }

    pub(super) fn steering_receipt(&mut self, id: &str, injected: bool) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if let Some(content) = turn.steering.queued.remove(id) {
            if injected {
                self.end_message();
                let draft = self.draft(Role::User.message_id(id), ItemKind::user(content));
                self.upsert(draft);
            } else {
                self.undelivered_steering(content);
            }
        } else if let Some(early) = &mut turn.steering.early
            && early.len() < 32
        {
            early.entry(id.to_owned()).or_insert(injected);
        }
    }

    pub(super) fn clear_steering(&mut self) {
        if let Some(turn) = self.turn.as_mut() {
            let queued = std::mem::take(&mut turn.steering.queued);
            for content in queued.into_values() {
                self.undelivered_steering(content);
            }
        }
    }

    pub(super) fn undelivered_steering(&mut self, content: Vec<ContentBlock>) {
        let id = self.id("notice");
        let draft = self.draft(
            id,
            ItemKind::Notice {
                level: NoticeLevel::Warning,
                text: "Kiro did not confirm delivery of the steering message".into(),
                detail: Some(json!(content)),
            },
        );
        self.upsert(draft);
    }

    pub(super) fn ensure_open(&self) -> Result<()> {
        if self.closed {
            Err(agent_error(Error::Closed))
        } else {
            Ok(())
        }
    }

    pub(super) fn id(&mut self, kind: &str) -> String {
        self.counter += 1;
        format!("acp:{}:{kind}:{}", self.instance, self.counter)
    }

    pub(super) fn draft(&self, id: String, kind: ItemKind) -> ItemDraft {
        ItemDraft {
            id,
            ts: None,
            turn_id: self
                .turn
                .as_ref()
                .map(|turn| turn.id.clone())
                .or_else(|| self.native_replay_turn.clone()),
            kind,
        }
    }

    pub(super) fn emit(&self, event: SessionEvent) {
        if let Some(sink) = &self.sink {
            let _ = sink.send(event);
        }
    }

    pub(super) fn upsert(&mut self, draft: ItemDraft) {
        let Some(replay) = &mut self.replay else {
            self.emit(SessionEvent::Item(draft));
            return;
        };
        let event = self
            .sink
            .as_ref()
            .map(|_| SessionEvent::Item(draft.clone()));
        if let Some(index) = replay.index.get(&draft.id) {
            replay.transcript.items[*index] = draft;
        } else {
            replay
                .index
                .insert(draft.id.clone(), replay.transcript.items.len());
            replay.transcript.items.push(draft);
        }
        if let Some(event) = event {
            self.emit(event);
        }
    }

    pub(super) fn emit_options(&self) {
        let options = self.options();
        let model = options
            .iter()
            .find(|option| option.category == ConfigCategory::Model)
            .map(|option| option.current_value.clone());
        if model.is_some() {
            self.emit(SessionEvent::Model(model));
        }
        self.emit(SessionEvent::Options(options));
    }

    pub(super) fn set_commands(&mut self, commands: &Value) {
        self.commands = array(commands).filter_map(mapping::command).collect();
        self.emit(SessionEvent::Commands(self.commands.clone()));
    }

    pub(super) fn status_after_input(&self, error: bool) {
        let status = if !self.interactions.is_empty() {
            ThreadStatus::AwaitingInput
        } else if self.turn.is_some() {
            ThreadStatus::Running
        } else if error {
            ThreadStatus::Error
        } else {
            ThreadStatus::Idle
        };
        self.emit(SessionEvent::Status(status));
    }

    pub(super) fn flush_user(&mut self) {
        if let Some(content) = self.turn.as_mut().and_then(|turn| turn.user.take()) {
            self.end_message();
            let id = self.id("user");
            if let Some(turn) = self.turn.as_mut() {
                turn.user_item_id = Some(id.clone());
            }
            let draft = self.draft(id, ItemKind::user(content));
            if arco_agent_api::SUGGESTED_INPUT.try_with(|_| ()).is_ok() {
                self.emit(SessionEvent::SuggestedEcho(draft));
            } else {
                self.upsert(draft);
            }
        }
    }

    // A stopped reply can have visible text. Supply an explicit ending so replay_turns
    // cannot infer a successful answer when the next user message arrives.
    pub(super) fn replay_interruption(&mut self, text: String, stop_reason: StopReason) {
        self.end_message();
        let id = self.id("notice");
        let notice = self.draft(
            id,
            ItemKind::Notice {
                level: if stop_reason == StopReason::Cancelled {
                    NoticeLevel::Warning
                } else {
                    NoticeLevel::Error
                },
                text,
                detail: None,
            },
        );
        self.upsert(notice);
        self.replay_native_end(stop_reason);
    }

    pub(super) fn replay_native_end(&mut self, stop_reason: StopReason) {
        self.end_message();
        let end = if let Some(turn) = &self.native_replay_turn {
            ItemDraft::turn_end(turn, stop_reason, None, None, None)
        } else {
            let id = self.id("end");
            self.draft(
                id,
                ItemKind::TurnEnd {
                    stop_reason,
                    duration_ms: None,
                    usage: None,
                },
            )
        };
        self.upsert(end);
        self.native_replay_turn = None;
    }

    pub(super) fn message(&mut self, role: Role, value: &Value, agent: &str) {
        let Some(block) = mapping::content(&value["content"]) else {
            arco_agent_api::drift::report(
                agent,
                "ACP message content",
                value["content"]["type"].as_str(),
            );
            return;
        };
        if role == Role::User {
            if let Some(turn) = &mut self.turn {
                turn.user = None;
            }
        } else {
            self.flush_user();
            if let Some(turn) = &mut self.turn {
                turn.user_item_id = None;
            }
            if !matches!(block, ContentBlock::Text { .. }) {
                let id = self.id("content");
                let draft = self.draft(
                    id,
                    ItemKind::Notice {
                        level: NoticeLevel::Info,
                        text: "Agent content".into(),
                        detail: Some(value["content"].clone()),
                    },
                );
                self.end_message();
                self.upsert(draft);
                return;
            }
        }
        let native_id = value["messageId"].as_str();
        let is_same_message = self.open_message(role, native_id, value);
        self.append_message(block, is_same_message)
    }

    fn open_message(&mut self, role: Role, native_id: Option<&str>, value: &Value) -> bool {
        let is_same_message = self.open.as_ref().is_some_and(|message| {
            message.role == role && message.native_id.as_deref() == native_id
        });
        if !is_same_message {
            self.end_message();
            let echoed_id = if role == Role::User && self.replay.is_none() {
                self.turn.as_mut().and_then(|turn| turn.user_item_id.take())
            } else {
                None
            };
            let id = echoed_id.unwrap_or_else(|| {
                if role == Role::User
                    && self.native_replay_turn.is_some()
                    && let Some(id) = string(&value["_meta"]["arco.dev/history"], "userId")
                {
                    return id;
                }
                let Some(id) = native_id else {
                    return self.id("message");
                };
                // Goose forwards provider response IDs. Some endpoints reuse them across
                // prompts, while interleaved chunks within one turn still belong together.
                if self.goose && role != Role::User {
                    let kind = if role == Role::Thought {
                        "thought"
                    } else {
                        "agent"
                    };
                    if let Some(turn) = &self.turn {
                        return format!("goose:{}:{kind}:{id}", turn.id);
                    }
                    return format!("goose:replay:{}:{kind}:{id}", self.replay_turn);
                }
                role.message_id(id)
            });
            if role == Role::User && self.replay.is_some() && !self.ended_messages.contains_key(&id)
            {
                self.replay_turn += 1;
            }
            let kind = match role {
                Role::User => ItemKind::user(Vec::new()),
                Role::Agent => ItemKind::AgentMessage {
                    text: String::new(),
                    streaming: true,
                },
                Role::Thought => ItemKind::Reasoning {
                    text: String::new(),
                    streaming: true,
                },
            };
            let mut draft = self
                .ended_messages
                .remove(&id)
                .unwrap_or_else(|| self.draft(id, kind));
            if let ItemKind::AgentMessage { streaming, .. }
            | ItemKind::Reasoning { streaming, .. } = &mut draft.kind
            {
                *streaming = true;
            }
            draft.ts = draft.ts.or_else(|| mapping::update_timestamp(value));
            self.open = Some(Message {
                role,
                native_id: native_id.map(str::to_owned),
                draft,
            });
        }
        is_same_message
    }

    fn append_message(&mut self, block: arco_proto::ContentBlock, is_same_message: bool) {
        let message = self.open.as_mut().unwrap();
        let delta = match (&mut message.draft.kind, block) {
            (ItemKind::UserMessage { content, .. }, block) => {
                if let (Some(ContentBlock::Text { text }), ContentBlock::Text { text: delta }) =
                    (content.last_mut(), &block)
                {
                    text.push_str(delta);
                } else {
                    content.push(block);
                }
                None
            }
            (
                ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. },
                ContentBlock::Text { text: delta },
            ) => {
                text.push_str(&delta);
                Some(delta)
            }
            _ => return,
        };
        if let Some(delta) = delta.filter(|_| is_same_message && self.replay.is_none()) {
            let item_id = message.draft.id.clone();
            self.emit(SessionEvent::TextDelta { item_id, delta });
        } else {
            let draft = message.draft.clone();
            self.upsert(draft);
        }
    }

    pub(super) fn end_message(&mut self) {
        let Some(mut message) = self.open.take() else {
            return;
        };
        if let ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } =
            &mut message.draft.kind
        {
            *streaming = false;
            self.upsert(message.draft.clone());
        }
        if message.native_id.is_some() {
            self.ended_messages
                .insert(message.draft.id.clone(), message.draft);
        }
    }

    pub(super) fn tool(&mut self, value: &Value, announced: bool, agent: &str) {
        let Some(call_id) = value["toolCallId"].as_str() else {
            arco_agent_api::drift::report(
                agent,
                "ACP tool without id",
                value["sessionUpdate"].as_str(),
            );
            return;
        };
        let id = format!("tool:{call_id}");
        let previous = self.tools.remove(&id);
        if announced || previous.is_none() {
            self.end_message();
        }
        let mut draft = previous.unwrap_or_else(|| {
            // A gateway can use an ID again in a later turn. That step must not replace the
            // earlier one in the replayed history.
            let item_id = match (&self.native_replay_turn, &self.replay) {
                (Some(turn), Some(replay)) if replay.index.contains_key(&id) => {
                    [id.as_str(), turn].join("@")
                }
                _ => id.clone(),
            };
            self.draft(
                item_id,
                ItemKind::ToolCall(mapping::new_tool(call_id.to_owned())),
            )
        });
        draft.ts = draft.ts.or_else(|| mapping::update_timestamp(value));
        if let ItemKind::ToolCall(tool) = &mut draft.kind {
            mapping::patch_tool(tool, value);
            if let Some(turn) = &mut self.turn {
                if matches!(tool.status, ToolStatus::Pending | ToolStatus::InProgress) {
                    turn.active_tools.insert(id.clone());
                } else {
                    turn.active_tools.remove(&id);
                }
            }
        }
        self.tools.insert(id, draft.clone());
        self.upsert(draft);
    }

    /// Whether the agent asks to use a child tool. The user allowed these for the conversation, and
    /// a child does no more than the conversation may.
    pub(super) fn asks_for_child_tool(&self, params: &Value) -> bool {
        let call = &params["toolCall"];
        let shown = call["toolCallId"].as_str().and_then(|id| {
            let ItemKind::ToolCall(call) = &self.tools.get(&format!("tool:{id}"))?.kind else {
                return None;
            };
            call.name.as_deref()
        });
        let asked = mapping::tool_name(call);
        let mut names = asked.as_deref().into_iter().chain(shown);
        self.child_tools == Some(true) && names.any(children::is_own)
    }

    pub(super) fn update_usage(&mut self, value: &Value) {
        let usage = TokenUsage {
            context_used: value["used"].as_u64(),
            context_window: value["size"].as_u64(),
            input: value["inputTokens"].as_u64(),
            cached_input: value["cachedInputTokens"].as_u64(),
            output: value["outputTokens"].as_u64(),
            reasoning: value["reasoningTokens"].as_u64(),
        };
        if usage == TokenUsage::default() {
            return;
        }
        self.usage.total = Some(usage.clone());
        if let Some(turn) = &mut self.turn {
            turn.usage = Some(usage.clone());
            self.usage.last_turn = Some(usage);
            if !turn.autonomous && !turn.stopping {
                let sample = &value["_meta"]["arco.dev/outputSpeed"];
                self.usage.output_speed = (|| {
                    let tokens = sample["tokens"].as_u64().filter(|n| *n > 0)?;
                    let micros = sample["elapsedMicros"].as_u64().filter(|n| *n > 0)?;
                    Some(arco_proto::OutputSpeed {
                        tokens,
                        ms: (micros / 1000).max(1),
                        approximate: true,
                        basis: Some(serde_json::from_value(sample["basis"].clone()).ok()?),
                        elapsed_micros: Some(micros),
                    })
                })();
            }
        }
        self.emit(SessionEvent::Usage(self.usage.clone()));
    }

    pub(super) fn clear_output_speed(&mut self) {
        if self.usage.output_speed.take().is_some() {
            self.emit(SessionEvent::Usage(self.usage.clone()));
        }
    }
}
