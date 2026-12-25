use super::*;

pub(crate) fn plan_steps(raw: &Value) -> Vec<PlanEntry> {
    array(raw)
        .iter()
        .filter_map(|entry| {
            Some(PlanEntry {
                content: string(entry, "step")?,
                status: match entry["status"].as_str() {
                    Some("completed") => PlanStatus::Completed,
                    Some("inProgress") => PlanStatus::InProgress,
                    _ => PlanStatus::Pending,
                },
            })
        })
        .collect()
}

pub(super) fn tool(item_type: &str, id: &str, raw: &Value, streaming: bool) -> Option<ToolCall> {
    // Avoid cloning a generated image into the generic raw tool output.
    if matches!(item_type, "imageView" | "imageGeneration") {
        return Some(recorded_image(
            id,
            item_type == "imageGeneration",
            raw,
            streaming,
        ));
    }
    let mut tool = new_tool(id, raw, item_type, streaming);
    match item_type {
        "commandExecution" => {
            terminal_command(&mut tool, raw);
        }
        "fileChange" => {
            tool.kind = ToolKind::Edit;
            tool.title = "Edit files".into();
            tool.content = diffs(&raw["changes"]);
            tool.locations = locations(&raw["changes"]);
        }
        "mcpToolCall" => {
            tool.kind = ToolKind::Mcp;
            let server = raw["server"].as_str().unwrap_or("MCP");
            let name = raw["tool"].as_str().unwrap_or("tool");
            tool.title = format!("{server}: {name}");
            tool.content = array(&raw["result"]["content"])
                .iter()
                .filter_map(mcp_content)
                .collect();
        }
        "dynamicToolCall" => {
            tool.title = string(raw, "tool").unwrap_or_else(|| "Tool call".into());
            tool.output = non_null(&raw["contentItems"]);
            if crate::session::is_child_tool(raw) {
                tool.kind = ToolKind::Agent;
                if let Some(title) = raw["arguments"]["title"]
                    .as_str()
                    .and_then(arco_agent_api::child_task_title)
                {
                    tool.title = title;
                }
            }
        }
        "webSearch" => {
            tool.kind = ToolKind::Search;
            tool.title = string(raw, "query")
                .filter(|query| !query.is_empty())
                .unwrap_or_else(|| "Web search".into());
            tool.input = Some(json!({"query": raw["query"], "action": raw["action"]}));
        }
        "collabAgentToolCall" => {
            subagent_call(&mut tool, raw);
        }
        "subAgentActivity" => {
            tool.kind = ToolKind::Agent;
            tool.title = string(raw, "kind").unwrap_or_else(|| "Sub-agent activity".into());
            tool.output = Some(raw.clone());
            if let Some(id) = raw["agentThreadId"].as_str() {
                tool.child_thread_ids = vec![format!("codex:{id}")];
            }
        }
        _ => return None,
    }
    Some(tool)
}

/// Whether a saved call is one of Arco's own child tools.
pub fn is_child_call(raw: &Value) -> bool {
    crate::session::is_child_tool(raw)
}

/// A saved call of Arco's own child tools, which gives a reopened parent its child rows.
pub fn recorded_child_call(id: &str, raw: &Value) -> Option<ToolCall> {
    if !crate::session::is_child_tool(raw) {
        return None;
    }
    tool("dynamicToolCall", id, raw, false)
}

/// A saved image is a reference. Never put its base64 copy, original prompt
/// or input images in the history page. Older records can have only inline data.
pub fn recorded_image(id: &str, generated: bool, raw: &Value, streaming: bool) -> ToolCall {
    let path = ["savedPath", "saved_path", "path"]
        .into_iter()
        .find_map(|k| raw[k].as_str().filter(|s| !s.trim().is_empty()));
    let mut content = Vec::new();
    if generated
        && path.is_none()
        && let Some(result) = raw["result"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 32 * 1024 * 1024)
    {
        let (mime, data) = if let Some((mime, body)) = result
            .strip_prefix("data:")
            .and_then(|r| r.split_once(";base64,"))
        {
            (mime, body)
        } else {
            let mime = if result.starts_with("/9j/") {
                "image/jpeg"
            } else if result.starts_with("UklGR") {
                "image/webp"
            } else if result.starts_with("R0lGOD") {
                "image/gif"
            } else {
                "image/png"
            };
            (mime, result)
        };
        if matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
        ) && !data.is_empty()
        {
            content.push(ToolContent::Image {
                mime_type: mime.into(),
                data: data.into(),
            });
        }
    }
    let status = match raw["status"].as_str() {
        Some("failed" | "declined") => ToolStatus::Failed,
        Some("cancelled" | "interrupted") => ToolStatus::Cancelled,
        Some("inProgress" | "in_progress" | "generating") => ToolStatus::InProgress,
        _ if streaming && path.is_none() && content.is_empty() => ToolStatus::InProgress,
        _ if !raw["failure"].is_null() => ToolStatus::Failed,
        _ => ToolStatus::Completed,
    };
    ToolCall {
        call_id: id.to_owned(),
        kind: if generated {
            ToolKind::Other
        } else {
            ToolKind::Read
        },
        name: Some(
            if generated {
                "imageGeneration"
            } else {
                "imageView"
            }
            .into(),
        ),
        title: if generated {
            "Generated image"
        } else {
            "View image"
        }
        .into(),
        status,
        input: None,
        output: None,
        content,
        locations: path
            .into_iter()
            .map(|p| ToolLocation {
                path: display_path(p),
                line: None,
            })
            .collect(),
        child_thread_ids: Vec::new(),
    }
}

fn terminal_command(tool: &mut arco_proto::ToolCall, raw: &Value) {
    tool.kind = ToolKind::Execute;
    let command = raw["command"].as_str().map(command_text);
    let cwd = raw["cwd"].as_str().map(display_path);
    tool.title = command.clone().unwrap_or_else(|| "Run command".into());
    tool.input = Some(json!({"command": command, "cwd": cwd}));
    tool.content.push(ToolContent::Terminal {
        command,
        cwd,
        output: string(raw, "aggregatedOutput").unwrap_or_default(),
        output_deferred: None,
        exit_code: raw["exitCode"]
            .as_i64()
            .and_then(|code| i32::try_from(code).ok()),
    });
}

fn new_tool(id: &str, raw: &Value, item_type: &str, streaming: bool) -> arco_proto::ToolCall {
    ToolCall {
        call_id: id.into(),
        kind: ToolKind::Other,
        name: string(raw, "tool"),
        title: item_type.into(),
        status: match raw["status"].as_str() {
            Some("inProgress") => ToolStatus::InProgress,
            Some("failed" | "declined" | "interrupted") => ToolStatus::Failed,
            Some("completed") => ToolStatus::Completed,
            _ if streaming => ToolStatus::InProgress,
            _ => ToolStatus::Completed,
        },
        input: non_null(&raw["arguments"]),
        output: non_null(&raw["result"]).or_else(|| non_null(&raw["error"])),
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    }
}

fn subagent_call(tool: &mut arco_proto::ToolCall, raw: &Value) {
    tool.kind = ToolKind::Agent;
    tool.title = string(raw, "tool").unwrap_or_else(|| "Collaborate with agent".into());
    tool.input = non_null(&raw["prompt"]);
    tool.output = non_null(&raw["agentsStates"]);
    if raw["tool"] == "spawnAgent" {
        tool.child_thread_ids = array(&raw["receiverThreadIds"])
            .iter()
            .filter_map(Value::as_str)
            .map(|id| format!("codex:{id}"))
            .collect();
    }
}

pub(super) fn mcp_content(raw: &Value) -> Option<ToolContent> {
    match raw["type"].as_str()? {
        "text" => Some(ToolContent::Text {
            text: string(raw, "text")?,
        }),
        "image" => Some(ToolContent::Image {
            mime_type: string(raw, "mimeType")?,
            data: string(raw, "data")?,
        }),
        _ => None,
    }
}

pub(super) fn non_null(raw: &Value) -> Option<Value> {
    (!raw.is_null()).then(|| raw.clone())
}

pub(crate) fn diffs(raw: &Value) -> Vec<ToolContent> {
    array(raw)
        .iter()
        .filter_map(|change| {
            let diff = string(change, "diff");
            let kind = change["kind"]["type"].as_str().or(change["kind"].as_str());
            let (old_text, new_text, unified) = match kind {
                Some("add") => (None, diff, None),
                Some("delete") => (diff, None, None),
                _ if change["oldText"].is_string() || change["newText"].is_string() => {
                    (string(change, "oldText"), string(change, "newText"), None)
                }
                _ if diff
                    .as_ref()
                    .is_some_and(|text| text.lines().any(|line| line.starts_with("@@ "))) =>
                {
                    (None, None, diff)
                }
                _ => {
                    let (mut previous, mut next) = (String::new(), String::new());
                    for line in diff.as_deref().unwrap_or_default().split_inclusive('\n') {
                        if let Some(removed) = line.strip_prefix('-') {
                            previous.push_str(removed);
                        } else if let Some(added) = line.strip_prefix('+') {
                            next.push_str(added);
                        } else {
                            previous.push_str(line);
                            next.push_str(line);
                        }
                    }
                    (Some(previous), Some(next), None)
                }
            };
            Some(ToolContent::Diff {
                path: display_path(change["path"].as_str()?),
                old_text,
                new_text,
                unified,
            })
        })
        .collect()
}

/// Reads a completed edit from a Codex history item or legacy rollout event.
pub fn recorded_file_change(
    id: String,
    turn_id: Option<String>,
    ts: Option<i64>,
    changes: &Value,
) -> Option<ItemDraft> {
    let content = if let Some(changes) = changes.as_object() {
        changes
            .iter()
            .filter_map(|(path, change)| {
                let (old_text, new_text, unified) = match change["type"].as_str()? {
                    "add" => (None, Some(change["content"].as_str()?.to_owned()), None),
                    "delete" => (Some(change["content"].as_str()?.to_owned()), None, None),
                    "update" => {
                        let mut diff = change["unified_diff"].as_str()?.to_owned();
                        if let Some(name) = change["move_path"].as_str() {
                            diff.push_str("\n\nMoved to: ");
                            diff.push_str(name);
                        }
                        (None, None, Some(diff))
                    }
                    _ => return None,
                };
                Some(ToolContent::Diff {
                    path: display_path(path),
                    old_text,
                    new_text,
                    unified,
                })
            })
            .collect::<Vec<_>>()
    } else {
        diffs(changes)
    };
    file_change_item(content, id, ts, turn_id)
}

fn file_change_item(
    content: Vec<arco_proto::ToolContent>,
    id: String,
    ts: Option<i64>,
    turn_id: Option<String>,
) -> Option<ItemDraft> {
    if content.is_empty() {
        return None;
    }
    let locations = content
        .iter()
        .filter_map(|block| match block {
            ToolContent::Diff { path, .. } => Some(ToolLocation {
                path: path.clone(),
                line: None,
            }),
            _ => None,
        })
        .collect();
    Some(ItemDraft {
        id: id.clone(),
        ts,
        turn_id,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: id,
            kind: ToolKind::Edit,
            name: None,
            title: "Edit files".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content,
            locations,
            child_thread_ids: Vec::new(),
        }),
    })
}

pub(crate) fn locations(raw: &Value) -> Vec<ToolLocation> {
    array(raw)
        .iter()
        .filter_map(|change| {
            Some(ToolLocation {
                path: display_path(change["path"].as_str()?),
                line: None,
            })
        })
        .collect()
}

pub(crate) fn notice(level: NoticeLevel, text: impl Into<String>, detail: &Value) -> ItemKind {
    ItemKind::Notice {
        level,
        text: text.into(),
        detail: non_null(detail),
    }
}
