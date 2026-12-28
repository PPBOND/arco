use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

impl Stream {
    pub(crate) fn notification(&self, method: &str, params: &Value) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        let now = Instant::now();
        let turn = params["turnId"].as_str();
        if method == "turn/completed" && !Self::accept_end(&mut state, &params["turn"]) {
            return;
        }
        if !state.time_output(method, params, now) {
            self.emit(SessionEvent::Usage(state.usage.clone()));
            return;
        }
        if !Self::observe_progress(&mut state, method, params, turn, now) {
            return;
        }
        match method {
            "turn/started" => self.turn_started(&mut state, params, now),
            "turn/completed" => self.finish_turn(&mut state, &params["turn"]),
            "thread/status/changed" => self.status_changed(&mut state, params),
            "error" => self.turn_failed(&mut state, params, now, turn),
            "thread/settings/updated" => self.settings_changed(&mut state, params),
            "thread/name/updated" => {
                if let Some(name) = string(params, "threadName") {
                    self.emit(SessionEvent::Title(name));
                }
            }
            "thread/tokenUsage/updated" => {
                self.emit(SessionEvent::Usage(state.usage.clone()));
            }
            "hook/started" | "hook/completed" => {
                self.stop_hook(&state, method, params, turn);
                self.item_notification(&mut state, method, params, turn);
            }
            _ => self.item_notification(&mut state, method, params, turn),
        }
    }

    fn accept_end(state: &mut State, end: &Value) -> bool {
        if let Some(active) = &state.active
            && end["id"].as_str().is_some_and(|id| id != active)
        {
            // Never publish an old end into the live timeline, even transiently:
            // the core drains queued prompts as soon as it receives a TurnEnd.
            if let Some(id) = end["id"].as_str() {
                state.closed_turns.insert(id.to_owned());
            }
            return false;
        }
        if end["id"].as_str().is_none()
            || !matches!(
                end["status"].as_str(),
                Some("completed" | "interrupted" | "failed")
            )
        {
            state.recovery.suspect();
            return false;
        }
        true
    }

    fn observe_progress(
        state: &mut State,
        method: &str,
        params: &Value,
        turn: Option<&str>,
        now: Instant,
    ) -> bool {
        if method.starts_with("item/") || method == "turn/plan/updated" {
            if turn.is_some_and(|id| {
                state.active.as_deref() != Some(id) && state.closed_turns.contains(id)
            }) {
                return false;
            }
            if turn.is_none() || turn == state.active.as_deref() {
                state.recovery.progress(now);
            }
        }
        if method == "model/rerouted"
            && turn == state.active.as_deref()
            && let Some(model) = string(params, "toModel")
            && let Some(inference) = &mut state.turn_inference
        {
            inference.model = Some(model);
        }
        true
    }

    fn turn_started(&self, state: &mut State, params: &Value, now: Instant) {
        let Some(id) = string(&params["turn"], "id") else {
            return;
        };
        state.recovery.progress(now);
        state.failed = false;
        self.emit(SessionEvent::Usage(state.usage.clone()));
        state.revision += 1;
        if state.turn_inference.is_none()
            || state.active.as_deref().is_some_and(|active| active != id)
        {
            state.turn_inference = Some(state.inference.clone());
        }
        state.activate_child_policy(id);
        self.emit(SessionEvent::Status(status(state, &Value::Null)));
    }

    fn status_changed(&self, state: &mut State, params: &Value) {
        let native = &params["status"];
        if state.active.is_some() && matches!(native["type"].as_str(), Some("idle" | "systemError"))
        {
            // An idle signal can race a new turn or precede its final items.
            state.recovery.suspect();
            return;
        }
        self.emit(SessionEvent::Status(status(state, native)));
    }

    /// Codex runs the user's Stop hooks once the model needs no further step, so its answer is
    /// complete from then on. The phase of a message does not say that, because more can follow a
    /// final one. A hook that blocks sends the model back to work.
    fn stop_hook(&self, state: &State, method: &str, params: &Value, turn: Option<&str>) {
        let run = &params["run"];
        if run["eventName"] != "stop"
            || run["executionMode"] == "async"
            || turn.is_none()
            || turn != state.active.as_deref()
        {
            return;
        }
        if method == "hook/started" {
            self.emit(SessionEvent::AfterAnswer(Some("Stop hook".into())));
        } else if run["status"] == "blocked" {
            self.emit(SessionEvent::AfterAnswer(None));
        }
    }

    fn turn_failed(&self, state: &mut State, params: &Value, now: Instant, turn: Option<&str>) {
        if turn.is_some() && state.active.as_deref() != turn {
            return;
        }
        if params["willRetry"] == true {
            state.recovery.progress(now);
            self.turn_notice(
                turn,
                arco_proto::NoticeLevel::Info,
                "Codex is retrying the request.",
            );
        } else {
            state.recovery.suspect();
            let text = params["error"]["message"].as_str().unwrap_or("Codex error");
            self.turn_error(state, turn, text);
        }
    }

    fn settings_changed(&self, state: &mut State, params: &Value) {
        let settings = &params["threadSettings"];
        if let Some(policy) = &mut state.child_policy {
            for (field, source) in [
                ("sandbox", "sandboxPolicy"),
                ("approvalPolicy", "approvalPolicy"),
                ("activePermissionProfile", "activePermissionProfile"),
                ("approvalsReviewer", "approvalsReviewer"),
                ("runtimeWorkspaceRoots", "runtimeWorkspaceRoots"),
                ("modelProvider", "modelProvider"),
                ("environments", "environments"),
                ("disabledPluginIds", "disabledPluginIds"),
                ("cwd", "cwd"),
            ] {
                if let Some(value) = settings.get(source) {
                    policy[field] = value.clone();
                }
            }
        }
        state.inference.observe(settings, "effort");
        for (id, value) in [
            ("model", &settings["model"]),
            ("effort", &settings["effort"]),
            ("serviceTier", &settings["serviceTier"]),
            ("mode", &settings["collaborationMode"]["mode"]),
        ] {
            if let Some(value) = value.as_str() {
                state.selected.insert(id.into(), value.into());
            } else if id != "model" && id != "mode" && settings.get(id).is_some() {
                state.selected.remove(id);
            }
        }
        update_access(&mut state.selected, settings, "sandboxPolicy");
        state.child_edits_at_start &= state.allows_child_edits();
        self.emit(SessionEvent::Model(state.selected.get("model").cloned()));
        self.emit(SessionEvent::Options(state.options()));
    }

    fn plan_delta(&self, state: &mut State, params: &Value, turn: Option<&str>) {
        let Some(id) = params["itemId"].as_str() else {
            return;
        };
        let Some(delta) = params["delta"].as_str() else {
            return;
        };
        let item = state.items.entry(id.into()).or_insert_with(|| {
            draft(
                id,
                turn,
                ItemKind::Plan {
                    entries: Vec::new(),
                },
            )
        });
        if let ItemKind::Plan { entries } = &mut item.kind {
            if let Some(entry) = entries.first_mut() {
                entry.content.push_str(delta);
            } else {
                *entries = mapping::plan_text(delta);
            }
            self.emit(SessionEvent::Item(item.clone()));
        }
    }

    fn resolve_request(&self, state: &mut State, params: &Value) {
        if let Ok(id) = serde_json::from_value::<Id>(params["requestId"].clone()) {
            let id = interaction::key(&id);
            if state
                .pending
                .get(&id)
                .is_some_and(|pending| !pending.responding)
            {
                let pending = state.pending.remove(&id).unwrap();
                self.emit(SessionEvent::Item(
                    pending.resolved(RequestResolution::Cancelled),
                ));
                self.emit(SessionEvent::Status(status(state, &Value::Null)));
            }
        }
    }

    fn patch_updated(&self, state: &mut State, params: &Value) {
        if let Some(item) = state
            .items
            .get_mut(params["itemId"].as_str().unwrap_or_default())
            && let ItemKind::ToolCall(tool) = &mut item.kind
        {
            tool.locations = mapping::locations(&params["changes"]);
            tool.content = mapping::diffs(&params["changes"]);
            self.emit(SessionEvent::Item(item.clone()));
        }
    }

    fn item_notification(
        &self,
        state: &mut State,
        method: &str,
        params: &Value,
        turn: Option<&str>,
    ) {
        match method {
            "item/started" | "item/completed" => {
                self.item_update(state, &params["item"], turn, method == "item/started")
            }
            "item/agentMessage/delta" => self.message_delta(state, params, turn),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.reasoning_delta(state, params, turn, method == "item/reasoning/textDelta");
            }
            "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "item/mcpToolCall/progress" => self.tool_delta(state, params),
            "item/fileChange/patchUpdated" => self.patch_updated(state, params),
            "item/plan/delta" => self.plan_delta(state, params, turn),
            "turn/plan/updated" => {
                if let Some(turn) = turn {
                    let plan = draft(
                        &format!("{turn}:plan"),
                        Some(turn),
                        ItemKind::Plan {
                            entries: mapping::plan_steps(&params["plan"]),
                        },
                    );
                    // No history holds it, so whoever listens later gets it from here.
                    state.items.insert(plan.id.clone(), plan.clone());
                    self.emit(SessionEvent::Item(plan));
                }
            }
            "serverRequest/resolved" => self.resolve_request(state, params),
            _ => {
                if let Some(kind) = mapping::notification_notice(method, params) {
                    self.emit(SessionEvent::Item(draft(&notice_id(), turn, kind)));
                }
            }
        }
    }

    pub(super) fn turn_notice(
        &self,
        turn: Option<&str>,
        level: arco_proto::NoticeLevel,
        message: &str,
    ) {
        let kind = mapping::notice(level, message, &Value::Null);
        self.emit(SessionEvent::Item(draft(&notice_id(), turn, kind)));
    }

    pub(super) fn turn_error(&self, state: &mut State, turn: Option<&str>, message: &str) {
        if state.reported_error.as_deref() != Some(message) {
            state.reported_error = Some(message.to_owned());
            let kind = mapping::notice(arco_proto::NoticeLevel::Error, message, &Value::Null);
            // The history gives the reason why a turn failed under the same id.
            let id = turn.map_or_else(notice_id, |turn| format!("{turn}:error"));
            self.emit(SessionEvent::Item(draft(&id, turn, kind)));
        }
    }

    // Both push notifications and verified recovery use this ordered terminal path.
    pub(super) fn finish_turn(&self, state: &mut State, turn: &Value) {
        let Some(id) = turn["id"].as_str() else {
            return;
        };
        let confirmed = state.active.as_deref() == Some(id);
        let usage = (state.usage_turn.as_deref() == Some(id))
            .then(|| state.usage.last_turn.clone())
            .flatten();
        let Some(end) = mapping::turn_end(turn, usage) else {
            return;
        };
        state.last_completed = Some(id.to_owned());
        if state
            .pending_start
            .as_ref()
            .is_some_and(|start| start.turn == id)
        {
            state.pending_start = None;
        }
        state.failed = turn["status"] == "failed";
        state.interrupted = turn["status"] == "interrupted";
        if state.failed
            && let Some(message) = turn["error"]["message"].as_str()
        {
            self.turn_error(state, Some(id), message);
        }
        // A terminal turn cannot still be awaiting one of its own permission replies.
        state.pending.retain(|_, pending| {
            if pending.item.turn_id.as_deref() == Some(id)
                || (confirmed && pending.item.turn_id.is_none())
            {
                self.emit(SessionEvent::Item(
                    pending.clone().resolved(RequestResolution::Cancelled),
                ));
                false
            } else {
                true
            }
        });
        state.finish_streams(Some(id), |item| self.emit(SessionEvent::Item(item)));
        let end_item_id = end.id.clone();
        self.emit(SessionEvent::Item(end));
        if confirmed {
            self.emit(SessionEvent::TurnConfirmed { end_item_id });
        }
        self.emit(SessionEvent::Usage(state.usage.clone()));
        state.revision += 1;
        if confirmed {
            state.active = None;
            state.turn_inference = None;
            state.cancelling = false;
            self.drop_steered(state);
        }
        self.emit(SessionEvent::Status(status(state, &Value::Null)));
    }

    /// Reports the messages that Codex forgot with the turn that has just ended.
    pub(super) fn drop_steered(&self, state: &mut State) {
        for item_id in state.forgotten() {
            self.emit(SessionEvent::Unread { item_id });
        }
    }
}

impl State {
    /// The messages that Codex had accepted for the last turn and not taken up, if somebody stopped
    /// that. After any other end Codex can have them all the same, so nobody may send them again.
    fn forgotten(&mut self) -> Vec<String> {
        let steered = std::mem::take(&mut self.steered);
        self.pending_users.retain(|id| !steered.contains(id));
        if self.interrupted {
            steered
        } else {
            Vec::new()
        }
    }
}

#[test]
fn only_a_turn_that_was_stopped_leaves_messages_unread() {
    for interrupted in [true, false] {
        let mut state = State {
            interrupted,
            steered: vec!["one".into(), "two".into()],
            pending_users: ["one", "two", "next"].map(str::to_owned).into(),
            ..State::default()
        };
        let forgotten = state.forgotten();
        assert_eq!(forgotten.len(), if interrupted { 2 } else { 0 });
        // The next message of the user is not taken for one of these.
        assert_eq!(state.pending_users, ["next"]);
        assert!(state.forgotten().is_empty());
    }
}

/// Notices are in no history. A stream can begin anew while the ones before it still show.
fn notice_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("notice:{}", NEXT.fetch_add(1, Ordering::Relaxed))
}
