use super::*;

impl HistoryTranscript {
    pub(super) fn new() -> Self {
        Self {
            timeline: Timeline::for_history(),
            ..Self::default()
        }
    }

    pub(super) fn read_sidechain(&mut self, file: File, parent: &str) -> io::Result<()> {
        let mut events = Vec::new();
        let turn_at_open = self.timeline.turn.clone();
        self.timeline.turn = self.timeline.tool_turn(parent);
        scan(file, |line| self.row(line, Some(parent), &mut events))?;
        self.timeline.turn = turn_at_open;
        Ok(())
    }

    pub(super) fn row(
        &mut self,
        line: &[u8],
        parent: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) {
        if Self::skip_task_record(line) {
            return;
        }
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let id = string(&row, "uuid");
        if id.is_some_and(|id| !self.seen.insert(id.into())) {
            return;
        }
        self.index_agent_calls(&row);
        let row_parent = self.parent_call(&row, id, parent);
        if let (Some(id), Some(parent)) = (id, &row_parent) {
            self.sidechain_parents.insert(id.into(), parent.clone());
        }
        let main = row_parent.is_none() && row["isSidechain"] != true;
        if self.skip_child_record(id, &row_parent, &row) {
            return;
        }
        match string(&row, "type") {
            Some("assistant" | "user") => {
                if row["type"] == "assistant" {
                    self.usage.assistant(&row, main);
                }
                self.timeline.message(&row, row_parent.as_deref(), events)
            }
            Some("system") => self.timeline.notice(&row, row_parent.as_deref(), events),
            Some("result") if main => self.usage.result(&row),
            Some("attachment") => {
                self.timeline
                    .queued_notification(&row, row_parent.as_deref(), events);
            }
            _ => {}
        }
        self.apply(events);
    }

    fn parent_call(&self, row: &Value, id: Option<&str>, parent: Option<&str>) -> Option<String> {
        string(row, "parent_tool_use_id")
            .or_else(|| string(row, "parentToolUseId"))
            .or_else(|| string(row, "parentToolUseID"))
            .or(parent)
            .map(str::to_owned)
            .or_else(|| {
                if row["isSidechain"] != true {
                    return None;
                }
                string(row, "agentId")
                    .and_then(|agent| self.agent_calls.get(agent).cloned())
                    .or_else(|| {
                        string(row, "parentUuid")
                            .and_then(|uuid| self.sidechain_parents.get(uuid).cloned())
                    })
                    .or_else(|| {
                        string(row, "agentId")
                            .or(id)
                            .map(|id| format!("subagent:{id}"))
                    })
            })
    }

    fn skip_task_record(line: &[u8]) -> bool {
        static TASK: std::sync::LazyLock<memmem::Finder<'static>> =
            std::sync::LazyLock::new(|| memmem::Finder::new(b"<task-notification>"));
        let queued = TASK.find(line).is_some() && has_type(line, |kind| kind == b"attachment");
        if !queued
            && !has_type(line, |kind| {
                matches!(kind, b"assistant" | b"user" | b"system" | b"result")
            })
        {
            if !has_type(line, |kind| {
                matches!(
                    kind,
                    b"file-history-snapshot"
                        | b"queue-operation"
                        | b"progress"
                        | b"summary"
                        | b"custom-title"
                        | b"ai-title"
                        | b"last-prompt"
                        | b"tools-used"
                        | b"derived-from"
                        | b"relocated"
                        | b"session-instructions"
                        | b"agent-name"
                        | b"agent-color"
                )
            }) && let Ok(row) = serde_json::from_slice::<Value>(line)
            {
                arco_agent_api::drift::report("claude", "history row", string(&row, "type"));
            }
            return true;
        }
        false
    }

    fn skip_child_record(
        &mut self,
        id: Option<&str>,
        row_parent: &Option<String>,
        row: &Value,
    ) -> bool {
        if id.is_some_and(|id| self.rewound.contains(id))
            || row_parent
                .as_ref()
                .is_some_and(|parent| self.rewound_calls.contains(parent))
        {
            self.skip_rewound(row);
            return true;
        }
        false
    }

    /// Removed turns still spent their tokens, and their calls own sub-agent records elsewhere.
    pub(super) fn skip_rewound(&mut self, row: &Value) {
        if row["type"] != "assistant" {
            return;
        }
        self.usage.assistant(row, false);
        for block in row["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool_use" {
                self.rewound_calls
                    .extend(string(block, "id").map(str::to_owned));
            }
        }
    }

    pub(super) fn apply(&mut self, events: &mut Vec<SessionEvent>) {
        for event in events.drain(..) {
            if let SessionEvent::Item(item) = event {
                if let Some(position) = self.positions.get(&item.id) {
                    self.items[*position] = item;
                } else {
                    self.positions.insert(item.id.clone(), self.items.len());
                    self.items.push(item);
                }
            }
        }
    }

    pub(super) fn index_agent_calls(&mut self, row: &Value) {
        let native = row
            .get("toolUseResult")
            .or_else(|| row.get("tool_use_result"));
        let Some(agent) = native.and_then(|native| string(native, "agentId")) else {
            return;
        };
        for result in row["message"]["content"].as_array().into_iter().flatten() {
            if result["type"] == "tool_result"
                && let Some(call) = string(result, "tool_use_id")
            {
                self.agent_calls.insert(agent.into(), call.into());
            }
        }
    }
}

impl HistoryUsage {
    pub(super) fn assistant(&mut self, row: &Value, main: bool) {
        let message = &row["message"];
        let model = string(message, "model");
        if row["isSynthetic"] == true || model.is_some_and(|model| model.starts_with('<')) {
            return;
        }
        let raw = &message["usage"];
        let mut usage = token_usage(raw);
        if usage == TokenUsage::default() {
            return;
        }
        if main {
            usage.context_used = add_tokens(usage.input, usage.output);
            usage.context_window = [raw, message, row]
                .into_iter()
                .find_map(context_window)
                .or_else(|| model.and_then(|model| default_context_window(model, usage.input)));
            self.last = Some(usage.clone());
            self.model = model.map(str::to_owned);
        }
        if let Some(id) = string(message, "id") {
            self.by_message.insert(id.into(), usage);
        } else {
            self.without_id = accumulate_usage(&self.without_id, &usage);
        }
    }

    pub(super) fn result(&mut self, row: &Value) {
        let window = context_window(row).or_else(|| {
            let model = self.model.as_deref()?;
            context_window(&row["modelUsage"][model])
        });
        if let (Some(last), Some(window)) = (&mut self.last, window) {
            last.context_window = Some(window);
        }
    }

    pub(super) fn finish(self) -> ThreadUsage {
        let mut total = self
            .by_message
            .values()
            .fold(self.without_id, |total, usage| {
                accumulate_usage(&total, usage)
            });
        let total = (total != TokenUsage::default()).then(|| {
            total.context_window = self.last.as_ref().and_then(|last| last.context_window);
            total
        });
        ThreadUsage {
            last_turn: self.last,
            total,
            ..ThreadUsage::default()
        }
    }
}

pub(super) fn context_window(value: &Value) -> Option<u64> {
    value["contextWindow"]
        .as_u64()
        .or_else(|| value["context_window"].as_u64())
        .filter(|window| *window > 0)
}

pub(super) fn default_context_window(model: &str, input: Option<u64>) -> Option<u64> {
    match model {
        "claude-opus-4-6" | "claude-sonnet-4-6" => {
            Some(if input.is_some_and(|input| input > 200_000) {
                1_000_000
            } else {
                200_000
            })
        }
        "claude-opus-4-6[1m]"
        | "claude-sonnet-4-6[1m]"
        | "claude-opus-4-7"
        | "claude-opus-4-8"
        | "claude-opus-5"
        | "claude-opus-5-5"
        | "claude-sonnet-5"
        | "claude-sonnet-5-5"
        | "claude-haiku-5-5"
        | "claude-fable-5-2" => Some(1_000_000),
        "claude-opus-4-5-20251101" | "claude-sonnet-4-5-20250929" | "claude-haiku-4-5-20251001" => {
            Some(200_000)
        }
        _ => None,
    }
}
