use super::*;

pub(super) fn rollout_item(
    event: &Value,
    ts: Option<i64>,
    active_turn: Option<&str>,
) -> Option<ItemDraft> {
    let item = &event["item"];
    let item_type = match item["type"].as_str() {
        // An extension names its kind apart from the others.
        Some("Extension") => match item["kind"].as_str().unwrap_or_default() {
            "image_gen.generation" => Some("ImageGeneration"),
            "clock.sleep" => Some("Sleep"),
            kind if kind.starts_with("web") => Some("WebSearch"),
            _ => Some("Extension"),
        },
        kind => kind,
    };
    let Some(native_id) = string(item, "id") else {
        arco_agent_api::drift::report("codex", "rollout item without id", item_type);
        return None;
    };
    let done = event["type"] == "item_completed";
    let turn_id = || string(event, "turn_id").or_else(|| active_turn.map(str::to_owned));
    let mapped = match item_type? {
        "ImageGeneration" | "imageGeneration" | "ImageView" | "imageView" if done => {
            let viewed = json!({"path":local(&item["path"]),"status":item["status"]});
            let generated = matches!(item_type, Some("ImageGeneration" | "imageGeneration"));
            let item = if generated { item } else { &viewed };
            return Some(ItemDraft {
                id: native_id.clone(),
                ts,
                turn_id: turn_id(),
                kind: ItemKind::ToolCall(arco_agent_codex::recorded_image(
                    &native_id, generated, item, false,
                )),
            });
        }
        "FileChange" | "fileChange" if done => {
            return file_change(native_id, turn_id(), ts, item);
        }
        "UserMessage" if done => json!({
            "id": native_id, "type": "userMessage", "content": message_parts(&item["content"]),
        }),
        "AgentMessage" if done => {
            let text = text_blocks(&item["content"]).collect::<Vec<_>>().join("\n");
            json!({ "id": native_id, "type": "agentMessage", "text": text })
        }
        // Codex hides what looks like a secret when it prepares an item.
        "CommandExecution" => json!({
            "id": native_id, "type": "commandExecution",
            "command": arco_agent_codex::command_line(&item["command"])
                .map(|line| crate::redaction::redact(&line).into_owned()),
            "cwd": local(&item["cwd"]), "aggregatedOutput": item["aggregated_output"],
            "exitCode": item["exit_code"],
            "status": if done { item["status"].as_str().unwrap_or("completed") } else { "inProgress" },
            "completedAtMs": if done { ts } else { None },
        }),
        "UserMessage" | "AgentMessage" | "FileChange" | "fileChange" => return None,
        "Reasoning"
        | "McpToolCall"
        | "WebSearch"
        | "Plan"
        | "HookPrompt"
        | "ContextCompaction"
        | "EnteredReviewMode"
        | "ExitedReviewMode"
        | "SubAgentActivity"
        | "CollabAgentToolCall"
        | "DynamicToolCall"
            if done =>
        {
            prepared_form(item, item_type?)
        }
        "Sleep" | "FunctionCallOutput" => return None,
        other => {
            arco_agent_api::drift::report("codex", "rollout item", Some(other));
            return None;
        }
    };
    projected_item(mapped, ts, turn_id(), true)
}

/// A place on this computer. Files name them as URLs.
fn local(place: &Value) -> Value {
    let url = place.as_str().filter(|text| text.starts_with("file:"));
    let path = url.and_then(|url| reqwest::Url::parse(url).ok()?.to_file_path().ok());
    path.map_or_else(|| place.clone(), |path| json!(path.to_string_lossy()))
}

/// The parts of a message as they are in the store.
fn message_parts(content: &Value) -> Value {
    let parts = content.as_array().into_iter().flatten();
    let parts = parts.map(|part| match part["type"].as_str() {
        Some("image") if part["url"].is_null() => {
            json!({"type":"image","url":part["image_url"]})
        }
        Some("local_image") => json!({"type":"localImage","path":local(&part["path"])}),
        _ => part.clone(),
    });
    parts.collect()
}

/// Codex writes an item to the file in another style than to the items that it prepares.
fn prepared_form(item: &Value, item_type: &str) -> Value {
    fn camel(name: &str) -> String {
        let mut words = name.split('_');
        let mut text = words.next().unwrap_or_default().to_owned();
        for word in words {
            let mut letters = word.chars();
            text.extend(letters.next().map(|first| first.to_ascii_uppercase()));
            text.push_str(letters.as_str());
        }
        text
    }
    let mut prepared = serde_json::Map::new();
    for (name, value) in item.as_object().into_iter().flatten() {
        let value = match (name.as_str(), value) {
            ("type", _) => {
                let mut letters = item_type.chars();
                let first = letters.next().map(|first| first.to_ascii_lowercase());
                json!(first.into_iter().chain(letters).collect::<String>())
            }
            ("status" | "kind", Value::String(word)) => json!(camel(word)),
            ("tool", Value::String(word)) if item_type == "CollabAgentToolCall" => {
                json!(camel(word))
            }
            _ => value.clone(),
        };
        let name = match name.as_str() {
            "summary_text" => "summary".to_owned(),
            "raw_content" => "content".to_owned(),
            name => camel(name),
        };
        prepared.insert(name, value);
    }
    Value::Object(prepared)
}

/// An edit, also one that failed or that the user declined.
fn file_change(
    id: String,
    turn_id: Option<String>,
    ts: Option<i64>,
    raw: &Value,
) -> Option<ItemDraft> {
    let mut item = arco_agent_codex::recorded_file_change(id, turn_id, ts, &raw["changes"])?;
    if let ItemKind::ToolCall(tool) = &mut item.kind {
        tool.status = projected_status(raw["status"].as_str());
    }
    Some(item)
}

/// Returns the place of the item among the others.
pub(super) fn upsert_rollout_item(
    items: &mut Vec<ItemDraft>,
    positions: &mut HashMap<String, usize>,
    mut item: ItemDraft,
) -> usize {
    if let Some(&at) = positions.get(&item.id) {
        let previous = &mut items[at];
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
        at
    } else {
        positions.insert(item.id.clone(), items.len());
        items.push(item);
        items.len() - 1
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

/// An item with the number of its line.
pub(super) type Placed = (i64, ItemDraft);

/// Which rows a statement reads, and whose JSON. All of them read the lines of a file from `?2` on
/// and before `?3`.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Payload {
    /// What a reader sees. This one, the next two and the index's read a row without the JSON if it
    /// holds a picture, and with the number of the row at the end. See `Starts`.
    All,
    /// The same, newest first.
    Page,
    /// The same without the JSON of any long item.
    Starts,
    /// What the index needs.
    Index,
    /// The same without the JSON up to line `?5`, unless line `?4` or a later one changed the item. An item without
    /// a stamp comes from an older Codex, and can have changed.
    ChangedSince,
}

pub(super) fn select_items(
    conn: &Connection,
    payload: Payload,
) -> Result<rusqlite::CachedStatement<'_>> {
    const FIELDS: &str = ", turn_id, coalesce(started_at_ms,created_at_ms),
        completed_at_ms, rollout_ordinal";
    const FROM: &str = " FROM thread_items
        WHERE thread_id=?1 AND rollout_ordinal>=?2 AND rollout_ordinal<?3";
    // Neither says anything to a reader. SQLite does not even fetch their JSON.
    const SHOWN: &str = " AND coalesce(item_type,'') NOT IN ('sleep','functionCallOutput')
        AND typeof(item_json)='text'";
    // The others hold no words of the conversation and start no session. In some conversations
    // the calls of MCP tools are most of what Codex stores.
    const INDEXED: &str = " AND coalesce(item_type,'') NOT IN ('sleep','functionCallOutput',
            'mcpToolCall','webSearch','plan','hookPrompt','contextCompaction',
            'enteredReviewMode','exitedReviewMode')
        AND typeof(item_json)='text'";
    let (hint, filter) = match payload {
        _ if !has_typed_items(conn)? => (", NULL", ""),
        Payload::All | Payload::Page | Payload::Starts => (", item_type", SHOWN),
        Payload::Index | Payload::ChangedSince => (", item_type", INDEXED),
    };
    let order = if matches!(payload, Payload::Page | Payload::Starts) {
        " ORDER BY rollout_ordinal DESC"
    } else {
        " ORDER BY rollout_ordinal"
    };
    let left_out = if payload == Payload::Starts {
        LONG
    } else {
        PICTURES
    };
    let starts = ["CASE WHEN ", left_out, " THEN NULL ELSE item_json END"].concat();
    let (json, facts) = match payload {
        Payload::ChangedSince => (
            "CASE WHEN updated_at_ordinal>0 AND updated_at_ordinal<?4 AND rollout_ordinal<=?5
             THEN NULL ELSE item_json END",
            ", item_id, updated_at_ordinal, octet_length(item_json)",
        ),
        // An untyped store does not say what an item is before it is read.
        _ if filter.is_empty() => ("item_json", ""),
        _ => (starts.as_str(), ", rowid"),
    };
    conn.prepare_cached(&["SELECT ", json, FIELDS, hint, facts, FROM, filter, order].concat())
        .map_err(internal)
}

/// Whether `Payload::Index` reads an item, for one that comes from the file.
pub(super) fn is_indexed(kind: &ItemKind) -> bool {
    match kind {
        ItemKind::ToolCall(tool) => !matches!(tool.kind, ToolKind::Mcp | ToolKind::Search),
        ItemKind::Plan { .. } | ItemKind::Notice { .. } => false,
        _ => true,
    }
}

#[cfg(test)]
pub(super) fn read_projection(conn: &Connection, id: &str) -> Result<Transcript> {
    let items = read_span(conn, None, &Span::whole(id, None), Payload::All)?;
    Ok(Transcript {
        items: items.into_iter().map(|(_, item)| item).collect(),
        ..Transcript::default()
    })
}

/// The items that Codex has prepared of a file, each with its line. `root` is Codex's folder.
pub(super) fn read_span(
    conn: &Connection,
    root: Option<&Path>,
    span: &Span,
    payload: Payload,
) -> Result<Vec<Placed>> {
    let mut stmt = select_items(conn, payload)?;
    let range = rusqlite::params![span.file, span.first, span.end];
    let mut rows = stmt.query(range).map_err(internal)?;
    let mut starts = Starts::new(conn, root, span);
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        if let Some(item) = starts.item(row, false)? {
            items.push((row.get(4).map_err(internal)?, item));
        }
    }
    Ok(items)
}

/// Where turns ended in the part of a file, and why they failed, from line `from` on and before
/// `end`. A turn that goes on in one of the `newer` files ends there.
pub(super) fn turn_ends(
    conn: &Connection,
    span: &Span,
    (from, end): (i64, i64),
    newer: &[Span],
) -> Result<Vec<Placed>> {
    let known = conn
        .prepare_cached(
            "SELECT 1 FROM pragma_table_info('thread_turns') WHERE name='rollout_end_ordinal'",
        )
        .and_then(|mut statement| statement.exists([]))
        .map_err(internal)?;
    if !known {
        return Ok(Vec::new());
    }
    // The reason stands before the end, which can already be behind the lines asked for.
    const ENDS: &str = "SELECT rollout_end_ordinal, turn_id, status, completed_at, duration_ms,
            error_json
        FROM thread_turns
        WHERE thread_id=?1 AND rollout_end_ordinal>=?2 AND rollout_end_ordinal<?4
          AND (rollout_end_ordinal<?3 OR status='failed' AND rollout_ordinal<?3)";
    const NOT_LATER: &str = " AND turn_id NOT IN (SELECT turn_id FROM thread_turns
        WHERE thread_id IN (SELECT value FROM json_each(?5)))";
    const ORDER: &str = " ORDER BY rollout_end_ordinal";
    let (text, later) = if newer.is_empty() {
        ([ENDS, ORDER].concat(), None)
    } else {
        let newer: Vec<_> = newer.iter().map(|span| span.file.as_str()).collect();
        let newer = json!(newer).to_string();
        ([ENDS, NOT_LATER, ORDER].concat(), Some(newer))
    };
    let mut stmt = conn.prepare_cached(&text).map_err(internal)?;
    let range: [&dyn rusqlite::ToSql; 4] = [&span.file, &from, &end, &span.end];
    let range = range
        .into_iter()
        .chain(later.as_ref().map(|later| later as _));
    let mut rows = stmt
        .query(rusqlite::params_from_iter(range))
        .map_err(internal)?;
    let mut ends = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        let status: String = row.get(2).map_err(internal)?;
        let reason = match status.as_str() {
            "completed" => StopReason::EndTurn,
            "interrupted" => StopReason::Cancelled,
            "failed" => StopReason::Error,
            _ => continue,
        };
        let line: i64 = row.get(0).map_err(internal)?;
        let turn: String = row.get(1).map_err(internal)?;
        let at: Option<i64> = row.get(3).map_err(internal)?;
        let took: Option<i64> = row.get(4).map_err(internal)?;
        let at = at.and_then(|seconds| seconds.checked_mul(1000));
        let took = took.and_then(|took| u64::try_from(took).ok());
        if reason == StopReason::Error
            && let Some(error) = row.get::<_, Option<String>>(5).map_err(internal)?
            && let Ok(error) = serde_json::from_str(&error)
            && let Some(error) = turn_error(&turn, at, &error)
        {
            let line = free_line(conn, &span.file, line - 1, &HashSet::new())?;
            if (from..end).contains(&line) {
                ends.push((line, error));
            }
        }
        if line < end {
            ends.push((line, ItemDraft::turn_end(&turn, reason, at, took, None)));
        }
    }
    Ok(ends)
}

/// Says why a turn failed, as while the agent worked.
pub(super) fn turn_error(turn: &str, ts: Option<i64>, error: &Value) -> Option<ItemDraft> {
    Some(ItemDraft {
        id: format!("{turn}:error"),
        ts,
        turn_id: Some(turn.to_owned()),
        kind: ItemKind::Notice {
            level: NoticeLevel::Error,
            text: string(error, "message").filter(|text| !text.trim().is_empty())?,
            detail: None,
        },
    })
}

/// The last line up to `line` that holds nothing else, for no two items can share one. A turn
/// begins with a line that never holds an item.
pub(super) fn free_line(
    conn: &Connection,
    file: &str,
    mut line: i64,
    taken: &HashSet<i64>,
) -> Result<i64> {
    let mut prepared = conn
        .prepare_cached(
            "SELECT 1 FROM thread_items WHERE thread_id=?1 AND rollout_ordinal=?2
             UNION ALL
             SELECT 1 FROM thread_turns WHERE thread_id=?1 AND rollout_end_ordinal=?2",
        )
        .map_err(internal)?;
    while line > 0
        && (taken.contains(&line)
            || prepared
                .exists(rusqlite::params![file, line])
                .map_err(internal)?)
    {
        line -= 1;
    }
    Ok(line)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommandRow<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    id: String,
    command: Option<String>,
    tool: Option<String>,
    status: Option<String>,
    cwd: Option<String>,
    exit_code: Option<i32>,
    #[serde(default)]
    prompt: Value,
    #[serde(default)]
    completed_at_ms: Value,
    #[serde(borrow)]
    aggregated_output: Option<&'a serde_json::value::RawValue>,
}

pub(super) fn can_skip_output(token: &str) -> bool {
    use crate::transcript::page::INLINE_OUTPUT_BYTES;
    let Some(body) = token.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    // Count escapes conservatively. Ambiguous output must be decoded before deciding.
    body.len() > INLINE_OUTPUT_BYTES
        && !body.contains("\\u")
        && body.len() - memchr::memchr_iter(b'\\', body.as_bytes()).count() > INLINE_OUTPUT_BYTES
        && body
            .trim_start()
            .chars()
            .next()
            .is_some_and(|ch| ch != '\\')
}

fn command_item(raw: &str, defer: bool, completed: Option<i64>) -> Option<(String, ItemKind)> {
    let c = serde_json::from_str::<CommandRow<'_>>(raw).ok()?;
    if c.kind != "commandExecution" || c.id.trim().is_empty() {
        return None;
    }
    let status = projected_status(c.status.as_deref());
    let can_defer = defer && status != ToolStatus::InProgress;
    let token = c.aggregated_output.map_or("\"\"", |v| v.get());
    let mut omitted = can_defer && can_skip_output(token);
    let mut output = if omitted {
        String::new()
    } else if let Some(body) = token.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        && memchr::memchr(b'\\', body.as_bytes()).is_none()
    {
        // RawValue already validated the token. An unescaped string only
        // needs the one copy into the terminal block.
        if body.trim().is_empty() {
            String::new()
        } else {
            body.to_owned()
        }
    } else {
        serde_json::from_str::<String>(token)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default()
    };
    if can_defer && output.len() > crate::transcript::page::INLINE_OUTPUT_BYTES {
        omitted = true;
        output = String::new();
    }
    let nonblank = |s: &String| !s.trim().is_empty();
    let command = c.command.filter(nonblank);
    let mut input = serde_json::Map::with_capacity(2);
    input.insert("prompt".into(), c.prompt);
    input.insert(
        "completedAtMs".into(),
        completed.map_or(c.completed_at_ms, Value::from),
    );
    let call = ToolCall {
        call_id: c.id.clone(),
        kind: ToolKind::Execute,
        name: c.tool.filter(nonblank),
        title: command.clone().unwrap_or_else(|| "Run command".into()),
        status,
        input: Some(Value::Object(input)),
        output: None,
        content: vec![ToolContent::Terminal {
            command,
            cwd: c.cwd.filter(nonblank),
            output,
            output_deferred: omitted.then_some(true),
            exit_code: c.exit_code,
        }],
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    };
    Some((c.id, ItemKind::ToolCall(call)))
}

#[derive(serde::Deserialize)]
struct ReasoningRow<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    id: String,
    summary: Option<Vec<String>>,
    /// What some models think in full. Others only sum it up.
    content: Option<Vec<String>>,
}

fn reasoning_item(raw: &str) -> Option<(String, ItemKind)> {
    let row = serde_json::from_str::<ReasoningRow<'_>>(raw).ok()?;
    if row.kind != "reasoning" || row.id.trim().is_empty() {
        return None;
    }
    let mut parts = row.summary.unwrap_or_default();
    parts.extend(row.content.unwrap_or_default());
    let text = if parts.len() <= 1 {
        parts.pop().unwrap_or_default()
    } else {
        parts.join("\n")
    };
    Some((
        row.id,
        ItemKind::Reasoning {
            text,
            streaming: false,
        },
    ))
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
    // The type column is a hint only. Confirm the JSON discriminator and
    // leave old, mixed and unknown shapes to the compatibility decoder.
    let hint = row
        .get_ref(5)
        .ok()
        .and_then(|v| v.as_str().ok())
        .unwrap_or_default();
    let fast = match hint {
        "" if raw.len() > crate::transcript::page::INLINE_OUTPUT_BYTES
            && raw.contains("\"commandExecution\"") =>
        {
            command_item(raw, defer, row.get(3).map_err(internal)?)
        }
        "reasoning" => reasoning_item(raw),
        "commandExecution" => command_item(raw, defer, row.get(3).map_err(internal)?),
        _ => None,
    };
    if let Some((id, kind)) = fast {
        return Ok(Some(ItemDraft {
            id,
            ts: row.get(2).map_err(internal)?,
            turn_id: row.get(1).map_err(internal)?,
            kind,
        }));
    }
    // Decode plain answers directly even for large Markdown and code blocks.
    if (hint == "agentMessage" || (hint.is_empty() && raw.contains("\"agentMessage\"")))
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
        && (hint == "imageGeneration" || (hint.is_empty() && raw.contains("\"imageGeneration\"")))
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
    let Ok(mut raw) = serde_json::from_str::<Value>(raw) else {
        return Ok(None);
    };
    if !raw.is_object() {
        return Ok(None);
    }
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
    {
        crate::transcript::page::defer_output(tool);
    }
    Ok(draft)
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
    // These look in a history as they do while the agent works.
    if let Some(
        "mcpToolCall" | "webSearch" | "plan" | "hookPrompt" | "contextCompaction"
        | "enteredReviewMode" | "exitedReviewMode",
    ) = raw["type"].as_str()
    {
        return arco_agent_codex::recorded_item(&raw, turn_id, ts);
    }
    if raw["type"] == "dynamicToolCall" && !arco_agent_codex::is_child_call(&raw) {
        return arco_agent_codex::recorded_item(&raw, turn_id, ts);
    }
    let id = take_text(&mut raw, "id")?;
    let item_type = raw.get_mut("type")?.take();
    let kind = match item_type.as_str()? {
        "fileChange" | "FileChange" => return file_change(id, turn_id, ts, &raw),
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
        "userMessage" => ItemKind::user(
            raw["content"]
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
        ),
        "agentMessage" => ItemKind::AgentMessage {
            text: take_text(&mut raw, "text")?,
            streaming: false,
        },
        "reasoning" => ItemKind::Reasoning {
            text: [&raw["summary"], &raw["content"]]
                .into_iter()
                .filter_map(Value::as_array)
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            streaming: false,
        },
        "subAgentActivity" => subagent_activity(&id, &raw)?,
        "dynamicToolCall" => ItemKind::ToolCall(arco_agent_codex::recorded_child_call(&id, &raw)?),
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
    let command = take_text(&mut raw, "command");
    let name = take_text(&mut raw, "tool");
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
        status: projected_status(raw["status"].as_str()),
        input: Some(json!({ "prompt": raw["prompt"], "completedAtMs": raw["completedAtMs"] })),
        output: collab.then(|| {
            // Match the live lookup by child ID without copying agent messages into the tool.
            let mut output = json!({ "receiverThreadIds": raw["receiverThreadIds"].take() });
            if let Some(states) = raw["agentsStates"].as_object() {
                for (id, state) in states {
                    if id != "receiverThreadIds"
                        && let Some(status) = state["status"].as_str()
                    {
                        output[id] = json!({"status":status});
                    }
                }
            }
            output
        }),
        content: if collab {
            Vec::new()
        } else {
            vec![ToolContent::Terminal {
                command,
                cwd: take_text(&mut raw, "cwd"),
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

fn projected_status(status: Option<&str>) -> ToolStatus {
    match status {
        Some("inProgress" | "in_progress") => ToolStatus::InProgress,
        Some("failed" | "declined" | "interrupted") => ToolStatus::Failed,
        _ => ToolStatus::Completed,
    }
}
