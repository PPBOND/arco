use super::*;

pub(super) fn state_rollout(root: &Path, id: &str, profile: bool) -> Result<Option<PathBuf>> {
    let Some(path) = databases(root)?.state else {
        return Ok(None);
    };
    let conn = open_readonly(&path).map_err(internal)?;
    let path = conn
        .query_row(
            "SELECT rollout_path FROM threads WHERE id=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(internal)?
        .map(PathBuf::from);
    Ok(path.filter(|path| valid_state_rollout(path, id, profile.then_some(root))))
}

impl RolloutMeter {
    // Returns true only when the event supplied a new usage snapshot.
    pub(super) fn observe(
        &mut self,
        kind: &str,
        turn: Option<&str>,
        ms: Option<u64>,
        info: &Value,
    ) -> bool {
        match kind {
            "task_started" | "turn_started" => {
                self.usage.output_speed = None;
                self.active = turn
                    .zip(self.previous.take())
                    .map(|(id, count)| (id.to_owned(), count));
            }
            "token_count" => {
                let Some(snapshot) = rollout_usage(info) else {
                    return false;
                };
                self.record_usage(snapshot, turn);
                return true;
            }
            "task_complete" | "turn_complete" => {
                let Some((id, start)) = self.active.take() else {
                    return false;
                };
                if Some(id.as_str()) == turn
                    && let Some(ms) = ms.filter(|ms| *ms > 0)
                    && let Some(tokens) = self
                        .previous
                        .and_then(|end| end.checked_sub(start))
                        .filter(|n| *n > 0)
                {
                    self.usage.output_speed = Some(arco_proto::OutputSpeed {
                        tokens,
                        ms,
                        approximate: true,
                        basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
                        elapsed_micros: ms.checked_mul(1000),
                    });
                }
            }
            "turn_aborted" | "turn_failed" => {
                self.active = None;
                self.usage.output_speed = None;
                self.previous = None;
            }
            _ => {}
        }
        false
    }

    fn record_usage(&mut self, mut snapshot: arco_proto::ThreadUsage, turn: Option<&str>) {
        let count = snapshot.total.as_ref().and_then(|t| t.output);
        if let Some((id, start)) = &self.active
            && (turn.is_some_and(|t| t != id)
                || count.is_none_or(|n| n < self.previous.unwrap_or(*start)))
        {
            self.active = None;
        }
        if count.is_some() && count == self.previous {
            snapshot.output_speed = self.usage.output_speed;
        }
        self.previous = count;
        self.usage = snapshot;
    }
}

/// Reads a conversation from its files alone.
pub(super) fn read_rollouts(spans: &[Span], id: &str) -> Result<Transcript> {
    let mut projection = RolloutProjection::default();
    for span in spans {
        arco_agent_api::blocking::check()?;
        projection.read_part(span, id)?;
    }
    arco_agent_api::blocking::check()?;
    Ok(Transcript {
        items: projection.items,
        usage: projection.meter.usage,
        ..Transcript::default()
    })
}

/// The items and ends of turns that a file holds from a byte on, each with its line, and the byte
/// where the first line that counts begins. The file can end in half a line.
pub(super) fn read_on(path: &Path, from: u64, span: &Span) -> Result<(Vec<Placed>, Option<u64>)> {
    static EVENT: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\"event_msg\""));
    let mut found = Vec::new();
    let mut start = None;
    let mut next = from;
    for line in lines_from(path, from, u64::MAX)? {
        let line = line?;
        let at = next;
        next += line.len() as u64 + 1;
        let Some(number) = line_number(&line).filter(|number| span.holds(*number)) else {
            continue;
        };
        start.get_or_insert(at);
        // The kind of a record stands at its start. Most of them are no events.
        if EVENT.find(&line[..line.len().min(256)]).is_none() {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        // One record is one item here, or the end of a turn with the reason why it failed.
        let mut one = RolloutProjection::default();
        one.update_turn(&row["payload"], timestamp(&row["timestamp"]));
        found.extend(one.items.into_iter().map(|item| (number, item)));
    }
    Ok((found, start))
}

#[derive(Default)]
struct RolloutProjection {
    items: Vec<ItemDraft>,
    positions: HashMap<String, usize>,
    meter: RolloutMeter,
    turn_usage: Option<arco_proto::TokenUsage>,
    active_turn: Option<String>,
}

impl RolloutProjection {
    fn read_part(&mut self, span: &Span, id: &str) -> Result<()> {
        let Some(path) = &span.path else {
            return Ok(());
        };
        let part = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        for (index, line) in lines(path, u64::MAX)?.enumerate() {
            arco_agent_api::blocking::check()?;
            let line = line?;
            if line_number(&line).is_none_or(|number| span.holds(number))
                && let Ok(row) = serde_json::from_slice(&line)
            {
                self.observe(row, id, part, index);
            }
        }
        Ok(())
    }

    fn observe(&mut self, mut row: Value, id: &str, part: &str, index: usize) {
        let payload = &row["payload"];
        if row["type"] == "event_msg" && self.usage_event(payload) {
            return;
        }
        if row["type"] == "turn_context" {
            if let Some(turn_id) = string(payload, "turn_id") {
                self.active_turn = Some(turn_id);
            }
            return;
        }
        let ts = timestamp(&row["timestamp"]);
        if matches!(
            payload["type"].as_str(),
            Some(
                "image_generation_call"
                    | "image_generation_end"
                    | "view_image_tool_call"
                    | "view_image_tool_call_end"
            )
        ) {
            let generated = matches!(
                payload["type"].as_str(),
                Some("image_generation_call" | "image_generation_end")
            );
            let call_id = string(payload, "call_id")
                .or_else(|| string(payload, "id"))
                .unwrap_or_else(|| format!("{id}:{part}:{index}"));
            let draft = ItemDraft {
                id: call_id.clone(),
                ts,
                turn_id: string(payload, "turn_id").or_else(|| self.active_turn.clone()),
                kind: ItemKind::ToolCall(arco_agent_codex::recorded_image(
                    &call_id, generated, payload, false,
                )),
            };
            upsert_rollout_item(&mut self.items, &mut self.positions, draft);
            return;
        }
        if row["type"] == "event_msg" && self.update_turn(payload, ts) {
            return;
        }
        if matches!(
            payload["type"].as_str(),
            Some("exec_command_begin" | "exec_command_end")
        ) {
            self.command(&mut row["payload"], ts);
            return;
        }
        let kind = match payload["type"].as_str() {
            Some("user_message") if row["type"] == "event_msg" => ItemKind::user(
                string(payload, "message")
                    .into_iter()
                    .map(|text| ContentBlock::Text { text })
                    .chain(
                        payload["images"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(arco_agent_codex::image_content),
                    )
                    .collect(),
            ),
            Some("agent_message") if row["type"] == "event_msg" => ItemKind::AgentMessage {
                text: string(payload, "message").unwrap_or_default(),
                streaming: false,
            },
            _ => return,
        };
        self.items.push(ItemDraft {
            id: format!("{id}:{part}:{index}"),
            ts,
            turn_id: string(payload, "turn_id").or_else(|| self.active_turn.clone()),
            kind,
        });
    }

    fn usage_event(&mut self, payload: &Value) -> bool {
        let Some(kind) = payload["type"].as_str() else {
            return false;
        };
        let counted = self.meter.observe(
            kind,
            payload["turn_id"].as_str(),
            payload["duration_ms"].as_u64(),
            &payload["info"],
        );
        if kind == "token_count" {
            if counted {
                self.turn_usage.clone_from(&self.meter.usage.last_turn);
            }
            return true;
        }
        false
    }

    fn update_turn(&mut self, payload: &Value, ts: Option<i64>) -> bool {
        match payload["type"].as_str() {
            Some("task_started" | "turn_started") => {
                self.active_turn = string(payload, "turn_id");
                self.turn_usage = None;
            }
            Some("task_complete" | "turn_complete" | "turn_aborted" | "turn_failed") => {
                self.finish_turn(payload, ts)
            }
            Some("item_started" | "item_completed") => {
                if let Some(item) = rollout_item(payload, ts, self.active_turn.as_deref()) {
                    upsert_rollout_item(&mut self.items, &mut self.positions, item);
                }
            }
            Some("patch_apply_end") => {
                if payload["success"] == true
                    && let Some(item) = string(payload, "call_id").and_then(|id| {
                        arco_agent_codex::recorded_file_change(
                            id,
                            string(payload, "turn_id").or_else(|| self.active_turn.clone()),
                            ts,
                            &payload["changes"],
                        )
                    })
                {
                    upsert_rollout_item(&mut self.items, &mut self.positions, item);
                }
            }
            _ => return false,
        }
        true
    }

    fn finish_turn(&mut self, payload: &Value, ts: Option<i64>) {
        let error = &payload["error"];
        let reason = match payload["type"].as_str() {
            Some("turn_failed") => StopReason::Error,
            Some("turn_aborted") => StopReason::Cancelled,
            _ if !error.is_null() => StopReason::Error,
            _ => StopReason::EndTurn,
        };
        let previous = self.active_turn.take();
        if let Some(turn) = string(payload, "turn_id").or(previous) {
            if reason == StopReason::Error
                && let Some(error) = turn_error(&turn, ts, error)
            {
                upsert_rollout_item(&mut self.items, &mut self.positions, error);
            }
            let item = ItemDraft::turn_end(
                &turn,
                reason,
                ts,
                payload["duration_ms"].as_u64(),
                self.turn_usage.take(),
            );
            upsert_rollout_item(&mut self.items, &mut self.positions, item);
        } else if reason == StopReason::EndTurn {
            arco_agent_api::drift::report(
                "codex",
                "rollout task_complete",
                Some("missing-turn-id"),
            );
        }
    }

    fn command(&mut self, payload: &mut Value, ts: Option<i64>) {
        let Some(id) = string(payload, "call_id") else {
            return;
        };
        let command = payload["command"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .or_else(|| string(payload, "command"));
        let mut raw = json!({
            "id": id, "type": "commandExecution", "command": command,
            "cwd": payload["cwd"],
            "exitCode": payload["exit_code"],
            "status": if payload["type"] == "exec_command_begin" { "inProgress" } else { "completed" },
        });
        raw["aggregatedOutput"] = payload
            .get_mut("aggregated_output")
            .map(Value::take)
            .unwrap_or_default();
        if let Some(item) = projected_item(
            raw,
            ts,
            string(payload, "turn_id").or_else(|| self.active_turn.clone()),
            true,
        ) {
            upsert_rollout_item(&mut self.items, &mut self.positions, item);
        }
    }
}

pub(super) fn rollout_usage(info: &Value) -> Option<ThreadUsage> {
    let window = info["model_context_window"]
        .as_u64()
        .filter(|window| *window > 0);
    let tokens = |raw: &Value, active_context: bool| {
        let input = raw["input_tokens"].as_u64();
        let output = raw["output_tokens"].as_u64();
        let mut usage = TokenUsage {
            input,
            cached_input: raw["cached_input_tokens"].as_u64(),
            output,
            reasoning: raw["reasoning_output_tokens"].as_u64(),
            context_used: if active_context {
                raw["total_tokens"]
                    .as_u64()
                    .or_else(|| Some(input?.saturating_add(output?)))
            } else {
                None
            },
            context_window: None,
        };
        (usage != TokenUsage::default()).then(|| {
            usage.context_window = window;
            usage
        })
    };
    let last_turn = tokens(&info["last_token_usage"], true);
    let total = tokens(&info["total_token_usage"], false);
    (last_turn.is_some() || total.is_some()).then_some(ThreadUsage {
        last_turn,
        total,
        ..ThreadUsage::default()
    })
}

#[path = "tail.rs"]
mod tail;
pub(in crate::history) use tail::read_tail;
