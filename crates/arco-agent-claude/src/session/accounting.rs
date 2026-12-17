use super::*;

impl State {
    pub(super) fn time_output(
        &mut self,
        row: &Value,
        now: Instant,
        events: &mut Vec<SessionEvent>,
    ) {
        if !main_lane(row) {
            return;
        }
        let event = &row["event"];
        match string(event, "type") {
            Some("message_start") => {
                self.usage.output_speed = None;
                events.push(SessionEvent::Usage(self.usage.clone()));
                let Some(id) = event["message"]["id"].as_str().filter(|id| !id.is_empty()) else {
                    self.request_timing = None;
                    return;
                };
                if !self.output_messages.insert(id.into()) {
                    self.request_timing = None;
                    return;
                }
                let Some(turn) = self.prompts.front().cloned().filter(|_| !self.interrupted) else {
                    self.request_timing = None;
                    return;
                };
                self.start_timing(event, turn, now);
            }
            Some("message_delta") => {
                self.finish_timing(event, now);
            }
            Some("message_stop") => {
                self.usage.output_speed = self.request_timing.take().and_then(|timing| {
                    if self.interrupted
                        || !timing.valid
                        || self.prompts.front() != Some(&timing.turn)
                    {
                        return None;
                    }
                    let (tokens, ended) = timing.last?;
                    output_speed::sample_delta(
                        timing.start_tokens?,
                        tokens,
                        timing.started_at,
                        ended,
                        arco_proto::OutputSpeedBasis::CounterWindow,
                    )
                });
                events.push(SessionEvent::Usage(self.usage.clone()));
            }
            Some("error") => {
                self.request_timing = None;
                self.usage.output_speed = None;
                events.push(SessionEvent::Usage(self.usage.clone()));
            }
            _ => {}
        }
    }

    fn finish_timing(&mut self, event: &Value, now: Instant) {
        if let (Some(request), Some(output)) = (
            &mut self.last_request,
            event["usage"]["output_tokens"].as_u64(),
        ) {
            request.output = Some(output);
        }
        if let (Some(timing), Some(tokens)) = (
            &mut self.request_timing,
            event["usage"]["output_tokens"].as_u64(),
        ) {
            let previous = timing.last.map(|p| p.0).or(timing.start_tokens);
            if now < timing.started_at
                || timing.last.is_some_and(|(_, at)| now < at)
                || previous.is_some_and(|previous| tokens < previous)
            {
                timing.valid = false;
            } else if previous.is_some_and(|previous| tokens > previous) && now >= timing.started_at
            {
                if timing.last.is_some_and(|(_, at)| now < at) {
                    timing.valid = false;
                } else {
                    timing.last = Some((tokens, now));
                }
            }
        }
    }

    fn start_timing(&mut self, event: &Value, turn: String, now: Instant) {
        self.last_request = Some(token_usage(&event["message"]["usage"]));
        let valid = self.request_timing.is_none();
        self.request_timing = Some(RequestTiming {
            turn,
            started_at: now,
            start_tokens: event["message"]["usage"]["output_tokens"].as_u64(),
            last: None,
            valid,
        });
    }

    pub(super) fn model_deltas(
        &mut self,
        raw: &Value,
    ) -> (Option<TokenUsage>, BTreeMap<String, TokenUsage>) {
        let Some(models) = raw.as_object().filter(|m| !m.is_empty()) else {
            self.counter_gap = true;
            return (None, BTreeMap::new());
        };
        // The first sample can include the entire resumed session.
        let first = self.model_counters.is_empty();
        let mut total = TokenUsage::default();
        let mut deltas = BTreeMap::new();
        for (name, model) in models {
            let read = model["cacheReadInputTokens"].as_u64();
            let usage = TokenUsage {
                input: add_tokens(
                    add_tokens(model["inputTokens"].as_u64(), read),
                    model["cacheCreationInputTokens"].as_u64(),
                ),
                cached_input: read,
                output: model["outputTokens"].as_u64(),
                reasoning: model["thinkingTokens"].as_u64(),
                ..Default::default()
            };
            total = accumulate_usage(&total, &usage);
            let previous = self.model_counters.insert(name.clone(), usage.clone());
            let diff = |now: Option<u64>, old: Option<u64>| {
                now.and_then(|n| n.checked_sub(old.unwrap_or(0)))
            };
            let prior = previous.unwrap_or_default();
            let delta = TokenUsage {
                input: diff(usage.input, prior.input),
                output: diff(usage.output, prior.output),
                cached_input: diff(usage.cached_input, prior.cached_input),
                reasoning: diff(usage.reasoning, prior.reasoning),
                ..Default::default()
            };
            if delta.input.is_none() || delta.output.is_none() {
                self.counter_gap = true;
            }
            deltas.insert(name.clone(), delta);
        }
        if std::mem::take(&mut self.counter_gap) || first {
            deltas.clear();
        }
        (Some(total), deltas)
    }

    pub(super) fn result(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        self.request_timing = None;
        // Claude emits an aborted result before replaying a priority message.
        if !self.interrupted
            && self.prompts.len() > 1
            && matches!(
                string(row, "terminal_reason"),
                Some("aborted_streaming" | "aborted_tools")
            )
        {
            self.timeline.finish_streams(events);
            self.timeline.take_interrupted();
            if row["usage"].is_object() {
                let previous = self.steered_usage.take().unwrap_or_default();
                self.steered_usage = Some(accumulate_usage(&previous, &token_usage(&row["usage"])));
            }
            self.steered_ms = add_tokens(self.steered_ms, row["duration_ms"].as_u64());
            return;
        }
        self.match_prompt(row);
        let (managed, confirmed) = self.confirmation_state(row);
        self.refresh_speed(row, events);
        self.timeline.finish_streams(events);
        self.cancel_permissions(events);
        let (reason, failed) = self.stop_reason(row, events);
        let (usage_this_turn, breakdown) = self.finish_usage(row, events);
        let assistant_uuid = self.timeline.take_last_assistant_uuid();
        let id = string(row, "uuid")
            .or(self.timeline.turn.as_deref())
            .unwrap_or("claude");
        if failed {
            self.report_failure(row, id, events);
        }
        let turn = assistant_uuid
            .as_deref()
            .or_else(|| {
                self.timeline
                    .turn
                    .as_deref()
                    .filter(|_| reason == StopReason::Cancelled)
            })
            .unwrap_or(id);
        let mut turn_end = self.timeline.draft(
            format!("turn:{turn}"),
            None,
            ItemKind::TurnEnd {
                stop_reason: reason,
                usage: usage_this_turn,
                duration_ms: add_tokens(self.steered_ms.take(), row["duration_ms"].as_u64()),
            },
        );
        turn_end.turn_id = assistant_uuid.or_else(|| self.timeline.turn.clone());
        let end_item_id = confirmed.then(|| turn_end.id.clone());
        if managed {
            events.push(SessionEvent::TurnBreakdown {
                prompt: self.prompts.front().cloned().unwrap_or_default(),
                turn: turn_end
                    .turn_id
                    .clone()
                    .unwrap_or_else(|| turn_end.id.clone()),
                models: breakdown,
            });
        }
        events.push(SessionEvent::Item(turn_end));
        if let Some(end_item_id) = end_item_id {
            events.push(SessionEvent::TurnConfirmed { end_item_id });
        }
        self.prompts.pop_front();
        self.timeline.turn = self.prompts.front().cloned();
        events.push(SessionEvent::Status(if failed && self.prompts.is_empty() {
            ThreadStatus::Error
        } else {
            self.status()
        }));
    }

    fn confirmation_state(&mut self, row: &Value) -> (bool, bool) {
        let managed = self
            .prompts
            .front()
            .is_some_and(|id| self.managed_prompts.remove(id));
        let confirmed = !self.prompts.is_empty()
            && (row["subtype"] == "success"
                || managed
                    && row["usage"]["output_tokens"]
                        .as_u64()
                        .is_some_and(|n| n > 0));
        (managed, confirmed)
    }

    fn refresh_speed(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        if let Some(state) = row.get("fast_mode_state").filter(|state| state.is_string()) {
            let fast_before = self.fast_mode_report();
            self.initialize["fast_mode_state"] = state.clone();
            self.initialize["fast_mode_disabled_reason"] = row["fast_mode_disabled_reason"].clone();
            if self.fast_mode_report() != fast_before {
                events.push(SessionEvent::Options(self.options()));
            }
        }
    }

    fn stop_reason(&mut self, row: &Value, events: &mut Vec<SessionEvent>) -> (StopReason, bool) {
        let error = row["is_error"] == true
            || string(row, "subtype").is_some_and(|kind| kind.starts_with("error"));
        let interrupted = self.timeline.take_interrupted();
        let cancelled = std::mem::take(&mut self.interrupted)
            || interrupted
            || row["stop_reason"] == "cancelled";
        if cancelled || error {
            self.usage.output_speed = None;
            events.push(SessionEvent::Usage(self.usage.clone()));
        }
        let reason = if cancelled {
            StopReason::Cancelled
        } else {
            match string(row, "stop_reason") {
                Some("max_tokens" | "model_context_window_exceeded") => StopReason::MaxTokens,
                Some("refusal") => StopReason::Refusal,
                _ if error => StopReason::Error,
                _ => StopReason::EndTurn,
            }
        };
        (reason, error && !cancelled)
    }

    fn finish_usage(
        &mut self,
        row: &Value,
        events: &mut Vec<SessionEvent>,
    ) -> (Option<TokenUsage>, BTreeMap<String, TokenUsage>) {
        let mut usage_this_turn = row["usage"].as_object().map(|_| token_usage(&row["usage"]));
        if let Some(previous) = self.steered_usage.take() {
            usage_this_turn = Some(accumulate_usage(
                &previous,
                &usage_this_turn.unwrap_or_default(),
            ));
        }
        if let Some(last) = &mut usage_this_turn {
            last.context_used = self
                .last_request
                .take()
                .and_then(|u| u.input.map(|n| n.saturating_add(u.output.unwrap_or(0))));
        }
        let (total, breakdown) = self.model_deltas(&row["modelUsage"]);
        if total.is_some() || usage_this_turn.is_some() {
            self.usage.total = total.or_else(|| {
                let turn = usage_this_turn.as_ref()?;
                Some(accumulate_usage(
                    self.usage.total.as_ref().unwrap_or(&TokenUsage::default()),
                    turn,
                ))
            });
            if usage_this_turn.is_some() {
                self.usage.last_turn.clone_from(&usage_this_turn);
            }
            events.push(SessionEvent::Usage(self.usage.clone()));
        }
        (usage_this_turn, breakdown)
    }

    fn report_failure(&self, row: &Value, id: &str, events: &mut Vec<SessionEvent>) {
        let errors = row["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let text = if errors.is_empty() {
            string(row, "result")
                .unwrap_or("Claude Code turn failed")
                .into()
        } else {
            errors.join("\n")
        };
        events.push(SessionEvent::Item(self.timeline.draft(
            format!("error:{id}"),
            None,
            ItemKind::Notice {
                level: NoticeLevel::Error,
                text,
                detail: None,
            },
        )));
    }

    pub(super) fn rate_limit(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        let rate = &row["rate_limit_info"];
        let windows: Vec<(&str, &Value)> = match rate["unifiedWindows"].as_object() {
            Some(windows) => windows
                .iter()
                .map(|(label, window)| (label.as_str(), window))
                .collect(),
            None => string(rate, "rateLimitType")
                .map(|label| vec![(label, rate)])
                .unwrap_or_default(),
        };
        let mut changed = false;
        for (label, window) in windows {
            let Some(used_percent) = window["utilization"]
                .as_f64()
                .map(|fraction| fraction.clamp(0.0, 1.0) * 100.0)
                .or_else(|| (window["status"] == "rejected").then_some(100.0))
            else {
                continue;
            };
            self.usage.rate_limits.retain(|entry| entry.label != label);
            self.usage.rate_limits.push(RateLimit {
                label: label.into(),
                used_percent,
                resets_at: window["resetsAt"]
                    .as_i64()
                    .map(|seconds| seconds.saturating_mul(1000)),
                detail: None,
            });
            changed = true;
        }
        if changed {
            events.push(SessionEvent::Usage(self.usage.clone()));
        } else {
            let shape = match rate.get("unifiedWindows") {
                Some(windows) if windows.is_object() => "unifiedWindows",
                Some(_) => "invalid-unifiedWindows",
                None if rate.is_object() => "legacy",
                None => "missing-rate-limit-info",
            };
            arco_agent_api::drift::report("claude", "rate_limit_event", Some(shape));
        }
    }
}
