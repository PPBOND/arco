use super::*;

pub(super) fn rollout_item(
    event: &Value,
    ts: Option<i64>,
    active_turn: Option<&str>,
) -> Option<ItemDraft> {
    let item = &event["item"];
    let item_type = item["type"].as_str();
    let Some(native_id) = string(item, "id") else {
        arco_agent_api::drift::report("codex", "rollout item without id", item_type);
        return None;
    };
    let done = event["type"] == "item_completed";
    let turn_id = || string(event, "turn_id").or_else(|| active_turn.map(str::to_owned));
    let mapped = match item_type? {
        "ImageGeneration" | "imageGeneration" | "ImageView" | "imageView" if done => {
            return Some(ItemDraft {
                id: native_id.clone(),
                ts,
                turn_id: turn_id(),
                kind: ItemKind::ToolCall(arco_agent_codex::recorded_image(
                    &native_id,
                    matches!(item_type, Some("ImageGeneration" | "imageGeneration")),
                    item,
                    false,
                )),
            });
        }
        "FileChange" | "fileChange" if done && completed_file_change(item) => {
            return arco_agent_codex::recorded_file_change(
                native_id,
                turn_id(),
                ts,
                &item["changes"],
            );
        }
        "UserMessage" if done => json!({
            "id": native_id, "type": "userMessage", "content": item["content"],
        }),
        "AgentMessage" if done => {
            let text = text_blocks(&item["content"]).collect::<Vec<_>>().join("\n");
            json!({ "id": native_id, "type": "agentMessage", "text": text })
        }
        "CommandExecution" => json!({
            "id": native_id, "type": "commandExecution", "command": item["command"],
            "cwd": item["cwd"], "aggregatedOutput": item["aggregated_output"], "exitCode": item["exit_code"],
            "status": if done { item["status"].as_str().unwrap_or("completed") } else { "inProgress" },
            "completedAtMs": if done { ts } else { None },
        }),
        "UserMessage" | "AgentMessage" | "FileChange" | "fileChange" => return None,
        other => {
            arco_agent_api::drift::report("codex", "rollout item", Some(other));
            return None;
        }
    };
    projected_item(mapped, ts, turn_id(), true)
}

pub(super) fn completed_file_change(item: &Value) -> bool {
    matches!(item["status"].as_str(), None | Some("completed"))
}

pub(super) fn upsert_rollout_item(
    items: &mut Vec<ItemDraft>,
    positions: &mut HashMap<String, usize>,
    mut item: ItemDraft,
) {
    if let Some(previous) = positions.get(&item.id).map(|index| &mut items[*index]) {
        let ts = item.ts;
        item.ts = previous.ts.or(ts);
        if let ItemKind::ToolCall(tool) = &mut item.kind {
            if let ItemKind::ToolCall(old) = &previous.kind
                && let (
                    Some(ToolContent::Terminal { command, cwd, .. }),
                    Some(ToolContent::Terminal {
                        command: old_command,
                        cwd: old_cwd,
                        ..
                    }),
                ) = (tool.content.first_mut(), old.content.first())
            {
                if command.is_none() {
                    command.clone_from(old_command);
                }
                if cwd.is_none() {
                    cwd.clone_from(old_cwd);
                }
            }
            if tool.status != ToolStatus::InProgress {
                tool.input = Some(json!({ "completedAtMs": ts }));
            }
        }
        *previous = item;
    } else {
        positions.insert(item.id.clone(), items.len());
        items.push(item);
    }
}

pub(super) fn text_blocks(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
}

pub(super) fn has_typed_items(conn: &Connection) -> Result<bool> {
    conn.prepare_cached("SELECT 1 FROM pragma_table_info('thread_items') WHERE name='item_type'")
        .map_err(internal)?
        .query_row([], |_| Ok(()))
        .optional()
        .map(|present| present.is_some())
        .map_err(internal)
}

/// Full and paged reads must agree on which payloads can produce a visible item.
/// Let SQLite skip large unsupported payloads before fetching their JSON.
pub(super) fn projection_statement(
    conn: &Connection,
    paged: bool,
) -> Result<rusqlite::CachedStatement<'_>> {
    const SELECT: &str = "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms),
        completed_at_ms, rollout_ordinal FROM thread_items WHERE thread_id=?1";
    const TYPES: &str = " AND (coalesce(item_type, '') IN ('userMessage', 'agentMessage',
        'reasoning', 'subAgentActivity', 'commandExecution', 'collabAgentToolCall',
        'fileChange', 'FileChange', 'imageView', 'ImageView', '')
        OR (item_type IN ('imageGeneration','ImageGeneration') AND typeof(item_json)='text'))";
    let filter = if has_typed_items(conn)? { TYPES } else { "" };
    let order = if paged {
        " AND rollout_ordinal >= 0 AND rollout_ordinal < ?2 ORDER BY rollout_ordinal DESC"
    } else {
        " ORDER BY rollout_ordinal"
    };
    conn.prepare_cached(&[SELECT, filter, order].concat())
        .map_err(internal)
}

pub(super) fn read_projection(conn: &Connection, id: &str) -> Result<Transcript> {
    let mut stmt = projection_statement(conn, false)?;
    let mut rows = stmt.query([id]).map_err(internal)?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        if let Some(item) = projection_item(row, false)? {
            items.push(item);
        }
    }
    Ok(Transcript {
        items,
        ..Transcript::default()
    })
}

pub(super) fn command_summary(raw: &str) -> Option<Value> {
    use crate::transcript::page::INLINE_OUTPUT_BYTES;
    if raw.len() <= INLINE_OUTPUT_BYTES {
        return None;
    }
    let probe = serde_json::from_str::<OutputProbe<'_>>(raw).ok()?;
    let fields = Value::Object(probe.fields);
    if fields["type"] != "commandExecution"
        || matches!(
            fields["status"].as_str(),
            Some("inProgress" | "in_progress")
        )
    {
        return None;
    }
    let token = probe.output.get();
    let body = token.strip_prefix('"')?.strip_suffix('"')?;
    // Each ordinary escape removes one byte. Counting even escaped backslashes
    // is a lower bound, so a short decoded value can never be deferred here.
    if body.len() <= INLINE_OUTPUT_BYTES
        || body.contains("\\u")
        || body.len() - memchr::memchr_iter(b'\\', body.as_bytes()).count() <= INLINE_OUTPUT_BYTES
        || body.trim_start().chars().next().is_none_or(|ch| ch == '\\')
    {
        return None;
    }
    Some(fields)
}

#[derive(serde::Deserialize)]
struct SavedImage {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    #[serde(rename = "savedPath", alias = "saved_path")]
    path: String,
    status: Option<String>,
}

pub(super) fn projection_item(row: &Row<'_>, defer: bool) -> Result<Option<ItemDraft>> {
    let raw = row
        .get_ref(0)
        .and_then(|value| Ok(value.as_str()?))
        .map_err(internal)?;
    // Most rows are plain answers. Avoid a dynamic map and its field-name
    // allocations. The common decoder below still handles every other shape.
    if raw.len() < crate::transcript::page::INLINE_OUTPUT_BYTES
        && raw.contains("\"agentMessage\"")
        && let Ok(header) = serde_json::from_str::<SearchHeader<'_>>(raw)
        && header.kind == "agentMessage"
        && !header.id.trim().is_empty()
        && !header.text.trim().is_empty()
    {
        return Ok(Some(ItemDraft {
            id: header.id.into_owned(),
            ts: row.get(2).map_err(internal)?,
            turn_id: row.get(1).map_err(internal)?,
            kind: ItemKind::AgentMessage {
                text: header.text.into_owned(),
                streaming: false,
            },
        }));
    }
    // Skip the potentially multi-megabyte result string when Codex persisted
    // a file. Never materialize a Value tree for that inline copy.
    if raw.len() > 4096
        && raw.contains("\"imageGeneration\"")
        && let Ok(header) = serde_json::from_str::<SavedImage>(raw)
        && header.kind == "imageGeneration"
        && !header.path.trim().is_empty()
        && !header.id.is_empty()
    {
        let tool = arco_agent_codex::recorded_image(
            &header.id,
            true,
            &json!({"savedPath":header.path,"status":header.status}),
            false,
        );
        return Ok(Some(ItemDraft {
            id: header.id,
            ts: row.get(2).map_err(internal)?,
            turn_id: row.get(1).map_err(internal)?,
            kind: ItemKind::ToolCall(tool),
        }));
    }
    let summary = defer.then(|| command_summary(raw)).flatten();
    let omitted = summary.is_some();
    let Some(mut raw) = summary.or_else(|| serde_json::from_str::<Value>(raw).ok()) else {
        return Ok(None);
    };
    if let Some(completed) = row.get::<_, Option<i64>>(3).map_err(internal)? {
        raw["completedAtMs"] = json!(completed);
    }
    let mut draft = projected_item(
        raw,
        row.get(2).map_err(internal)?,
        row.get(1).map_err(internal)?,
        true,
    );
    if let Some(ItemDraft {
        kind: ItemKind::ToolCall(tool),
        ..
    }) = &mut draft
        && defer
        && matches!(
            tool.status,
            ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
        )
    {
        defer_terminal(tool, omitted);
    }
    Ok(draft)
}

fn defer_terminal(tool: &mut arco_proto::ToolCall, omitted: bool) {
    for block in &mut tool.content {
        if let ToolContent::Terminal {
            output,
            output_deferred,
            ..
        } = block
            && (omitted || output.len() > crate::transcript::page::INLINE_OUTPUT_BYTES)
        {
            *output = String::new();
            *output_deferred = Some(true);
        }
    }
}

pub(super) fn take_text(raw: &mut Value, key: &str) -> Option<String> {
    match raw.get_mut(key)?.take() {
        Value::String(text) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

pub(super) fn projected_item(
    mut raw: Value,
    ts: Option<i64>,
    turn_id: Option<String>,
    include_attachments: bool,
) -> Option<ItemDraft> {
    let id = take_text(&mut raw, "id")?;
    let item_type = raw.get_mut("type")?.take();
    let kind = match item_type.as_str()? {
        "fileChange" | "FileChange" if completed_file_change(&raw) => {
            return arco_agent_codex::recorded_file_change(id, turn_id, ts, &raw["changes"]);
        }
        "imageGeneration" | "ImageGeneration" | "imageView" | "ImageView" => {
            ItemKind::ToolCall(arco_agent_codex::recorded_image(
                &id,
                matches!(
                    item_type.as_str(),
                    Some("imageGeneration" | "ImageGeneration")
                ),
                &raw,
                false,
            ))
        }
        "userMessage" => ItemKind::UserMessage {
            content: raw["content"]
                .as_array()?
                .iter()
                .filter_map(|part| {
                    if include_attachments && let Some(block) = arco_agent_codex::user_content(part)
                    {
                        return Some(block);
                    }
                    string(part, "text").map(|text| ContentBlock::Text { text })
                })
                .collect(),
        },
        "agentMessage" => ItemKind::AgentMessage {
            text: take_text(&mut raw, "text")?,
            streaming: false,
        },
        "reasoning" => ItemKind::Reasoning {
            text: raw["summary"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            streaming: false,
        },
        "subAgentActivity" => subagent_activity(&id, &raw)?,
        "commandExecution" | "collabAgentToolCall" => {
            projected_tool(&id, raw, item_type == "collabAgentToolCall")
        }
        _ => return None,
    };
    Some(ItemDraft {
        id,
        ts,
        turn_id,
        kind,
    })
}

fn subagent_activity(id: &str, raw: &Value) -> Option<ItemKind> {
    Some(ItemKind::ToolCall(ToolCall {
        call_id: id.to_owned(),
        kind: ToolKind::Agent,
        name: None,
        title: string(raw, "kind")?,
        status: ToolStatus::Completed,
        input: None,
        output: Some(json!({ "agentThreadId": raw["agentThreadId"] })),
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    }))
}
fn projected_tool(id: &str, mut raw: Value, collab: bool) -> ItemKind {
    let command = string(&raw, "command");
    let name = string(&raw, "tool");
    let title = if collab {
        name.clone()
            .unwrap_or_else(|| "Collaborate with agent".into())
    } else {
        command.clone().unwrap_or_else(|| "Run command".into())
    };
    ItemKind::ToolCall(ToolCall {
        call_id: id.to_owned(),
        kind: if collab {
            ToolKind::Agent
        } else {
            ToolKind::Execute
        },
        name,
        title,
        status: match raw["status"].as_str() {
            Some("inProgress" | "in_progress") => ToolStatus::InProgress,
            Some("failed" | "declined" | "interrupted") => ToolStatus::Failed,
            _ => ToolStatus::Completed,
        },
        input: Some(json!({ "prompt": raw["prompt"], "completedAtMs": raw["completedAtMs"] })),
        output: collab.then(|| json!({ "receiverThreadIds": raw["receiverThreadIds"] })),
        content: if collab {
            Vec::new()
        } else {
            vec![ToolContent::Terminal {
                command,
                cwd: string(&raw, "cwd"),
                output: take_text(&mut raw, "aggregatedOutput").unwrap_or_default(),
                output_deferred: None,
                exit_code: raw["exitCode"]
                    .as_i64()
                    .and_then(|code| i32::try_from(code).ok()),
            }]
        },
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    })
}
