use super::*;

impl Timeline {
    pub(super) fn injected_notice(
        &mut self,
        injected: InjectedUser,
        row_id: Option<&str>,
        parent: Option<&str>,
        ts: Option<i64>,
        events: &mut Vec<SessionEvent>,
    ) {
        let (id, level, text, detail) = match injected {
            InjectedUser::Task(body) => {
                let detail: Map<String, Value> =
                    ["task-id", "tool-use-id", "status", "summary", "output-file"]
                        .into_iter()
                        .filter_map(|tag| {
                            let (_, field) = body.split_once(&format!("<{tag}>"))?;
                            let (field, _) = field.split_once(&format!("</{tag}>"))?;
                            let field = field.trim();
                            (!field.is_empty()).then(|| (tag.into(), json!(field)))
                        })
                        .collect();
                let [call, status, summary] = ["tool-use-id", "status", "summary"]
                    .map(|key| detail.get(key).and_then(Value::as_str));
                let tasks = xml_values(&body, "task-id");
                let (id, level, text) = self.task_outcome(&tasks, call, status, summary, events);
                (id, level, text, Some(Value::Object(detail)))
            }
            InjectedUser::Stdout(body) if !body.trim().is_empty() => {
                (None, NoticeLevel::Info, body, None)
            }
            InjectedUser::Interrupted => {
                self.interrupted |= parent.is_none();
                return;
            }
            InjectedUser::Stdout(_) | InjectedUser::Silent => return,
        };
        let id = id.or_else(|| row_id.map(str::to_owned)).unwrap_or_else(|| {
            self.notice_sequence += 1;
            format!("claude-notice:{}", self.notice_sequence)
        });
        self.emit(
            self.draft(
                id,
                ts,
                ItemKind::Notice {
                    level,
                    text,
                    detail,
                },
            ),
            parent,
            events,
        );
    }

    /// Settles the call that started a background task and describes the outcome. The live stream
    /// and the transcript report it in different rows, so the notice id comes from the task.
    pub(super) fn task_outcome(
        &mut self,
        tasks: &[&str],
        call: Option<&str>,
        status: Option<&str>,
        summary: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) -> (Option<String>, NoticeLevel, String) {
        let (label, settled) = match status {
            Some("failed" | "error") => ("Background task failed", Some(ToolStatus::Failed)),
            Some("killed" | "stopped") => ("Background task stopped", Some(ToolStatus::Cancelled)),
            Some("completed" | "success") => {
                ("Background task completed", Some(ToolStatus::Completed))
            }
            _ => ("Background task", None),
        };
        if let Some(status) = settled {
            let calls: Vec<_> = match call {
                Some(call) => vec![call.to_owned()],
                None => tasks
                    .iter()
                    .filter_map(|task| self.tasks.get(*task).cloned())
                    .collect(),
            };
            let exit_code = summary.and_then(trailing_exit_code);
            for call in calls {
                self.settle(&call, Outcome { status, exit_code }, events);
            }
        }
        let mut text = label.to_owned();
        if let Some(status) = status.filter(|_| settled.is_none()) {
            text.push_str(&format!(" ({status})"));
        }
        match summary {
            Some(summary) if status.is_none() => text = summary.to_owned(),
            Some(summary) => {
                text.push_str(": ");
                text.push_str(summary);
            }
            None => {}
        }
        let level = if settled == Some(ToolStatus::Failed) {
            NoticeLevel::Warning
        } else {
            NoticeLevel::Info
        };
        let id = tasks
            .first()
            .filter(|_| settled.is_some())
            .map(|task| format!("task:{task}:{}", status.unwrap_or_default()));
        (id, level, text)
    }

    /// What Claude took up during a turn is stored as a queued prompt: notifications, and what the
    /// user or Arco wrote.
    pub fn queued_prompt(
        &mut self,
        row: &Value,
        parent: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) {
        let queued = &row["attachment"];
        if queued["type"] != "queued_command" {
            return;
        }
        let blocks = user_content(&queued["prompt"]);
        let (id, ts) = (string(row, "uuid"), timestamp(row));
        match injected_user(&queued["prompt"], &blocks) {
            Some(task @ InjectedUser::Task(_)) => {
                self.injected_notice(task, id, parent, ts, events);
            }
            None if parent.is_none() && typed(queued) && !blocks.is_empty() => {
                let Some(id) = string(queued, "source_uuid").or(id) else {
                    return;
                };
                if self.users.insert(id.into()) {
                    let draft = self.draft(id.into(), ts, ItemKind::user(blocks));
                    self.emit(draft, None, events);
                }
            }
            _ => {}
        }
    }

    /// The stream also reports foreground agents here. Their own result already closes the call.
    pub(super) fn task_notification(
        &mut self,
        row: &Value,
        parent: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) {
        let fields = ["task_id", "tool_use_id", "status", "summary"].map(|key| string(row, key));
        let [task, call, status, summary] = fields;
        let tasks: Vec<_> = task.into_iter().collect();
        let (id, level, text) = self.task_outcome(&tasks, call, status, summary, events);
        let background = call
            .and_then(|call| self.calls.get(call))
            .is_some_and(|call| call.background);
        let orphaned = status == Some("stopped")
            && (string(row, "reason") == Some("worker_restart")
                || summary.is_some_and(|summary| {
                    summary.starts_with("Orphaned by a previous Claude Code process exit")
                }));
        let Some(id) = id.filter(|_| background || orphaned) else {
            return;
        };
        let detail: Map<String, Value> =
            ["task-id", "tool-use-id", "status", "summary", "output-file"]
                .into_iter()
                .zip(fields.into_iter().chain([string(row, "output_file")]))
                .filter_map(|(key, value)| {
                    let value = value?.trim();
                    (!value.is_empty()).then(|| (key.into(), json!(value)))
                })
                .collect();
        let draft = self.draft(
            id,
            timestamp(row),
            ItemKind::Notice {
                level,
                text,
                detail: Some(Value::Object(detail)),
            },
        );
        self.emit(draft, parent, events);
    }

    pub(super) fn settle(&mut self, id: &str, outcome: Outcome, events: &mut Vec<SessionEvent>) {
        let Some(call) = self.calls.get_mut(id) else {
            if !self.historical {
                events.push(SessionEvent::ToolOutcome {
                    call_id: id.into(),
                    status: outcome.status,
                    exit_code: outcome.exit_code,
                });
            }
            return;
        };
        if !call.background {
            call.outcome = Some(outcome);
            return;
        }
        let ItemKind::ToolCall(tool) = &mut call.draft.kind else {
            return;
        };
        if tool.status == ToolStatus::InProgress {
            outcome.apply(tool);
            self.emit_call(id, events);
        }
    }

    pub fn notice(&mut self, row: &Value, parent: Option<&str>, events: &mut Vec<SessionEvent>) {
        let Some(id) = string(row, "uuid") else {
            return;
        };
        let subtype = string(row, "subtype").unwrap_or_default();
        if subtype == "task_notification" {
            self.task_notification(row, parent, events);
            return;
        }
        let (text, detail) = match subtype {
            "hook_started" | "hook_progress" | "hook_response" => Self::hook_message(row, subtype),
            "compact_boundary" | "microcompact_boundary" => (
                "Claude Code compacted the conversation".into(),
                row.get("compact_metadata")
                    .or_else(|| row.get("compactMetadata"))
                    .cloned(),
            ),
            "status" if row["status"] == "compacting" => {
                ("Claude Code is compacting the conversation".into(), None)
            }
            "local_command_output" | "informational" | "stop_hook_summary" | "api_error" => {
                let Some(text) = string(row, "content").or_else(|| string(row, "output")) else {
                    return;
                };
                (text.to_owned(), None)
            }
            _ => return,
        };
        let level = match string(row, "level").or_else(|| string(row, "outcome")) {
            Some("error") => NoticeLevel::Error,
            Some("warning" | "cancelled") => NoticeLevel::Warning,
            _ => NoticeLevel::Info,
        };
        self.emit(
            self.draft(
                id.into(),
                timestamp(row),
                ItemKind::Notice {
                    level,
                    text,
                    detail,
                },
            ),
            parent,
            events,
        );
    }

    fn hook_message(row: &Value, subtype: &str) -> (String, Option<Value>) {
        let name = string(row, "hook_name").unwrap_or("Hook");
        let output = ["output", "stdout", "stderr"]
            .into_iter()
            .filter_map(|key| string(row, key))
            .find(|text| !text.trim().is_empty());
        let text = match output {
            Some(output) => format!("{name}: {}", output.trim_end()),
            None => format!("{name} ({})", subtype.trim_start_matches("hook_")),
        };
        (
            text,
            Some(
                json!({"event": row["hook_event"], "outcome": row["outcome"], "exitCode": row["exit_code"]}),
            ),
        )
    }
}
