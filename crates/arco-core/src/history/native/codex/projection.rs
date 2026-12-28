use super::*;
use std::sync::Arc;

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
        visit_events(span, |part, at, row| {
            // Without a prepared history there is no separate mailbox merge.
            if span.of_child
                && row["type"] == "response_item"
                && row["payload"]["type"] == "agent_message"
            {
                if let Some(mail) = Mail::from_row(row) {
                    projection.put(mail.into_item());
                }
            } else {
                projection.observe(row, id, part, at.index);
            }
        })?;
    }
    Ok(Transcript {
        items: projection.items,
        usage: projection.meter.usage,
        ..Transcript::default()
    })
}

/// Where a file holds an item: the line, and which of the items that the line makes it is.
pub(super) type FoundAt = (LineAt, usize);

/// Finds the items and ends of turns that a file holds from a byte on, each with the number of its
/// line. Returns the byte where the first line that counts begins. The file can end in half a line.
pub(super) fn read_on(
    path: &Path,
    from: u64,
    span: &Span,
    mut found: impl FnMut(i64, FoundAt, ItemDraft) -> Result<()>,
) -> Result<Option<u64>> {
    static EVENT: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
        std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\"event_msg\""));
    let counted = |line: &[u8]| line_number(line).filter(|number| span.holds(*number));
    let mut start = None;
    // The kind of a record stands at its start. Most of them are no events.
    let wants = |at, line: &[u8]| {
        counted(line).is_some_and(|number| {
            // A read from the projection cursor can begin well past the first usage or mail.
            if number == span.first {
                start = Some(at);
            }
            EVENT.find(&line[..line.len().min(256)]).is_some()
        })
    };
    visit_lines(path, from, wants, |at, line| {
        let number = counted(line).unwrap_or_default();
        for (nth, item) in items_of(line).into_iter().enumerate() {
            found(number, (at, nth), item)?;
        }
        Ok(())
    })?;
    Ok(start)
}

/// One record is one item here, or the end of a turn with the reason why it failed.
fn items_of(line: &[u8]) -> Vec<ItemDraft> {
    let mut one = RolloutProjection::default();
    if let Ok(row) = serde_json::from_slice::<Value>(line) {
        one.update_turn(&row["payload"], timestamp(&row["timestamp"]));
    }
    one.items
}

/// Reads an item again that `read_on` found.
pub(super) fn read_again(file: &mut Again<'_>, (at, nth): FoundAt) -> Result<ItemDraft> {
    let items = items_of(&file.line(at)?);
    let item = items.into_iter().nth(nth);
    item.ok_or_else(|| internal("The history file has changed"))
}

/// The lines of files that an item comes from. The last one can make two, of which this is one.
/// Files of older versions hold only events, so the turn that ran at that line belongs to it.
#[derive(Default)]
pub(super) struct Made {
    /// Each with the number of its file.
    lines: Vec<(usize, LineAt)>,
    nth: usize,
    turn: Option<Arc<str>>,
}

impl Made {
    pub fn bytes(&self) -> usize {
        size_of::<Self>() + self.lines.capacity() * size_of::<(usize, LineAt)>()
    }
}

/// Finds the items that `read_rollouts` reads, in the same order.
pub(super) fn find_items(spans: &[Span], id: &str) -> Result<Vec<Made>> {
    let mut reader = RolloutProjection::default();
    let mut found: Vec<Made> = Vec::new();
    let mut turn: Option<Arc<str>> = None;
    // The end of a turn also says how many tokens an earlier line counted.
    let mut counted = None;
    for (file, span) in spans.iter().enumerate() {
        visit_events(span, |part, at, row| {
            if reader.active_turn.as_deref() != turn.as_deref() {
                turn = reader.active_turn.as_deref().map(Arc::from);
            }
            let payload = &row["payload"];
            let counts = row["type"] == "event_msg"
                && payload["type"] == "token_count"
                && rollout_usage(&payload["info"]).is_some();
            reader.observe(row, id, part, at.index);
            for (nth, item) in reader.touched.iter().copied().enumerate() {
                if item == found.len() {
                    found.push(Made::default());
                }
                let (made, draft) = (&mut found[item], &mut reader.items[item]);
                if matches!(draft.kind, ItemKind::TurnEnd { .. }) {
                    made.lines.extend(counted);
                }
                made.lines.push((file, at));
                (made.nth, made.turn) = (nth, turn.clone());
                // Nobody reads it here, and all of them together can be as long as the files.
                draft.kind = ItemKind::user(Vec::new());
            }
            if counts {
                counted = Some((file, at));
            } else if reader.turn_usage.is_none() {
                counted = None;
            }
        })?;
    }
    Ok(found)
}

/// Reads items again that `find_items` found.
pub(super) fn read_made(
    spans: &[Span],
    id: &str,
    made: &[Made],
    defer: bool,
) -> Result<Vec<ItemDraft>> {
    let changed = || internal("The history file has changed");
    // A compressed file can only be read forwards.
    let lines = made.iter().enumerate();
    let lines = lines.flat_map(|(item, made)| made.lines.iter().map(move |at| (*at, item)));
    let mut lines: Vec<_> = lines.collect();
    lines.sort_by_key(|((file, at), _)| (*file, at.offset));
    let mut readers: Vec<_> = made.iter().map(|_| RolloutProjection::default()).collect();
    let mut items: Vec<Option<ItemDraft>> = made.iter().map(|_| None).collect();
    let mut open: Option<(usize, Again<'_>)> = None;
    let mut read = (None, Vec::new());
    for ((file, at), item) in lines {
        arco_agent_api::blocking::check()?;
        let path = spans[file].path.as_ref().ok_or_else(changed)?;
        if read.0 != Some((file, at.offset)) {
            let (_, again) = match &mut open {
                Some(open) if open.0 == file => open,
                open => open.insert((file, Again::new(path))),
            };
            read = (Some((file, at.offset)), again.line(at)?);
        }
        let row = serde_json::from_slice(&read.1).map_err(internal)?;
        let (reader, made) = (&mut readers[item], &made[item]);
        reader.active_turn = made.turn.as_deref().map(str::to_owned);
        reader.observe(row, id, part_name(path), at.index);
        let last = made.lines.last();
        if last.is_some_and(|(last, line)| (*last, line.offset) == (file, at.offset)) {
            let reader = std::mem::take(reader);
            let at = *reader.touched.get(made.nth).ok_or_else(changed)?;
            let mut draft = reader.items.into_iter().nth(at).ok_or_else(changed)?;
            if defer && let ItemKind::ToolCall(tool) = &mut draft.kind {
                crate::transcript::page::defer_output(tool);
            }
            items[item] = Some(draft);
        }
    }
    items.into_iter().collect::<Option<_>>().ok_or_else(changed)
}

fn part_name(path: &Path) -> &str {
    let name = path.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

/// Goes through the lines of a file that count, and past those of which the start tells that
/// `observe` makes nothing of them. These are about half of a file.
fn visit_events(span: &Span, mut visit: impl FnMut(&str, LineAt, Value)) -> Result<()> {
    /// What the model gets and gives. A reader sees only the pictures among it.
    const SILENT: [&[u8]; 6] = [
        b"message",
        b"reasoning",
        b"function_call",
        b"function_call_output",
        b"custom_tool_call",
        b"custom_tool_call_output",
    ];
    let Some(path) = &span.path else {
        return Ok(());
    };
    let tells = |line: &[u8]| {
        let kinds = kinds(line);
        !kinds.is_some_and(|(record, held)| record == b"response_item" && SILENT.contains(&held))
    };
    visit_lines(
        path,
        0,
        |_, line| tells(line),
        |at, line| {
            if line_number(line).is_none_or(|number| span.holds(number))
                && let Ok(row) = serde_json::from_slice(line)
            {
                visit(part_name(path), at, row);
            }
            Ok(())
        },
    )
}

#[derive(Default)]
struct RolloutProjection {
    items: Vec<ItemDraft>,
    positions: HashMap<String, usize>,
    /// The items that the last line made or changed.
    touched: Vec<usize>,
    meter: RolloutMeter,
    turn_usage: Option<arco_proto::TokenUsage>,
    active_turn: Option<String>,
}

impl RolloutProjection {
    fn put(&mut self, item: ItemDraft) {
        let at = upsert_rollout_item(&mut self.items, &mut self.positions, item);
        self.touched.push(at);
    }

    fn observe(&mut self, mut row: Value, id: &str, part: &str, index: usize) {
        self.touched.clear();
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
            self.put(draft);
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
        self.touched.push(self.items.len());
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
                    self.put(item);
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
                    self.put(item);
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
                self.put(error);
            }
            let item = ItemDraft::turn_end(
                &turn,
                reason,
                ts,
                payload["duration_ms"].as_u64(),
                self.turn_usage.take(),
            );
            self.put(item);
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
            self.put(item);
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
