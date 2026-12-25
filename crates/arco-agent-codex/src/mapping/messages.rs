use super::*;

pub(crate) fn command_text(command: &str) -> String {
    let Some((program, args)) = command
        .strip_prefix('"')
        .and_then(|text| text.split_once('"'))
    else {
        return command.to_owned();
    };
    if program.as_bytes().get(1) == Some(&b':')
        || program.starts_with(r"\\\\")
        || program.starts_with(r"\\?\")
    {
        let program = if program.starts_with(r"\\?\") {
            program.to_owned()
        } else {
            program.replace(r"\\", r"\")
        };
        return format!("\"{}\"{args}", display_path(&program));
    }
    command.to_owned()
}

/// The command of a stored item. Codex writes its words into the file, and shows them on one line.
pub fn command_line(command: &Value) -> Option<String> {
    if let Some(line) = command.as_str() {
        return Some(line.to_owned());
    }
    let words: Option<Vec<_>> = command.as_array()?.iter().map(Value::as_str).collect();
    shlex::try_join(words?).ok()
}

pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn millis(value: &Value) -> Option<i64> {
    value.as_i64().and_then(|seconds| seconds.checked_mul(1000))
}

/// Codex has no structured file mention. Its `mention` input selects skills, plugins and apps, and
/// a path ending in `SKILL.md` selects that skill. As in the Codex TUI, a mentioned file reaches the
/// agent as the path in the text.
pub(crate) fn without_file_hints(mut content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content.retain(|block| !matches!(block, ContentBlock::File { .. }));
    content
}

pub(crate) fn input(content: Vec<ContentBlock>) -> Result<Value> {
    let items: Result<Vec<_>> = content
        .into_iter()
        .filter_map(|block| {
            Some(Ok(match block {
                ContentBlock::Text { text } => {
                    json!({"type": "text", "text": text, "text_elements": []})
                }
                ContentBlock::Image {
                    data: Some(data),
                    mime_type,
                    ..
                } => {
                    json!({"type": "image", "url": format!("data:{mime_type};base64,{data}")})
                }
                ContentBlock::Image { uri: Some(url), .. } => {
                    json!({"type": "image", "url": url})
                }
                ContentBlock::Image { .. } => {
                    return Some(Err(bad_request("Codex image requires data or a URI")));
                }
                ContentBlock::File { .. } => return None,
            }))
        })
        .collect();
    Ok(json!(items?))
}

/// The text of a message for a place that holds nothing else.
pub(crate) fn words(content: Vec<ContentBlock>) -> Result<String> {
    let mut words = Vec::new();
    for block in without_file_hints(content) {
        match block {
            ContentBlock::Text { text } => words.push(text),
            _ => return Err(bad_request("A child at work takes text only")),
        }
    }
    let text = words.join("\n\n");
    if text.trim().is_empty() {
        return Err(bad_request("The message has no text"));
    }
    Ok(text)
}

pub fn image_content(url: &str) -> ContentBlock {
    if let Some((mime, data)) = url
        .strip_prefix("data:")
        .and_then(|value| value.split_once(";base64,"))
    {
        ContentBlock::Image {
            mime_type: mime.into(),
            data: Some(data.into()),
            uri: None,
        }
    } else {
        ContentBlock::Image {
            mime_type: String::new(),
            data: None,
            uri: Some(url.into()),
        }
    }
}

pub fn user_content(input: &Value) -> Option<ContentBlock> {
    Some(match input["type"].as_str()? {
        "text" => ContentBlock::Text {
            text: string(input, "text")?,
        },
        "image" => image_content(input["url"].as_str().or_else(|| input["fileId"].as_str())?),
        "localImage" => ContentBlock::Image {
            mime_type: String::new(),
            data: None,
            uri: string(input, "path"),
        },
        "mention" | "skill" => ContentBlock::File {
            path: display_path(input["path"].as_str()?),
            name: string(input, "name"),
        },
        _ => return None,
    })
}

pub(crate) fn worker_title(thread: &Value, tasks: &[Option<&str>]) -> Option<String> {
    let names = arco_agent_api::codex_worker_names(
        &thread["source"],
        thread["agentPath"].as_str(),
        thread["agentRole"].as_str(),
        thread["agentNickname"].as_str(),
    );
    arco_agent_api::codex_worker_title(thread["name"].as_str(), tasks, names)
}

pub(crate) fn record(thread: &Value) -> Option<SessionRecord> {
    let source = &thread["source"];
    if arco_agent_api::codex_web_source(source) {
        return None;
    }
    let originator = string(thread, "originator");
    let origin_key = originator
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let source_kind = match (origin_key.as_str(), source.as_str()) {
        ("arco", _) => ThreadSource::Arco,
        ("codex desktop" | "codex_desktop" | "codex_app" | "codex app", _) => ThreadSource::Desktop,
        (_, Some("exec")) | ("codex_exec", _) => ThreadSource::Exec,
        (_, Some("cli")) | ("codex_cli_rs", _) => ThreadSource::Cli,
        (_, Some("vscode")) | ("codex_vscode", _) => ThreadSource::Ide,
        _ => ThreadSource::Unknown,
    };
    let origin = originator.or_else(|| {
        source
            .as_str()
            .map(str::to_owned)
            .or_else(|| string(source, "custom"))
            .or_else(|| source.as_object().map(|_| source.to_string()))
    });
    let preview = string(thread, "preview").filter(|value| !value.trim().is_empty());
    let parent_native_id = string(thread, "parentThreadId")
        .or_else(|| string(&source["subagent"]["thread_spawn"], "parent_thread_id"))
        .or_else(|| string(&source["subAgent"]["threadSpawn"], "parentThreadId"));
    let record = SessionRecord {
        native_id: string(thread, "id")?,
        title: if parent_native_id.is_some() {
            let label = arco_agent_api::codex_child_label(
                source,
                thread["agentPath"].as_str(),
                thread["agentRole"].as_str(),
                thread["agentNickname"].as_str(),
            );
            worker_title(thread, &[preview.as_deref()]).or(label)
        } else {
            string(thread, "name")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| preview.clone())
        }
        .unwrap_or_else(|| "Codex thread".into()),
        preview,
        cwd: thread["cwd"].as_str().map(display_path).map(PathBuf::from),
        created_at: millis(&thread["createdAt"]),
        updated_at: millis(&thread["updatedAt"]).unwrap_or_default(),
        source: source_kind,
        origin,
        model: string(thread, "model"),
        resumable: thread["ephemeral"] != true
            && thread["canAcceptDirectInput"]
                .as_bool()
                .unwrap_or(parent_native_id.is_none()),
        parent_native_id,
        internal: codex_internal_source(source),
    };
    Some(record.classify("codex"))
}

pub(crate) fn transcript(thread: &Value) -> Transcript {
    let mut items = Vec::new();
    for turn in array(&thread["turns"]) {
        let Some(id) = turn["id"].as_str() else {
            continue;
        };
        for raw in array(&turn["items"]) {
            if let Some(item) = item(raw, Some(id), false) {
                items.push(item);
            }
        }
        if let Some(end) = turn_end(turn, None) {
            items.push(end);
        }
    }
    Transcript {
        items,
        ..Transcript::default()
    }
}

/// An item of a saved history, shown as it was while the agent worked.
pub fn recorded_item(raw: &Value, turn_id: Option<String>, ts: Option<i64>) -> Option<ItemDraft> {
    let mut item = item(raw, turn_id.as_deref(), false)?;
    item.ts = ts.or(item.ts);
    Some(item)
}

pub(crate) fn item(raw: &Value, turn_id: Option<&str>, streaming: bool) -> Option<ItemDraft> {
    let item_type = raw["type"].as_str()?;
    let Some(id) = raw["id"].as_str() else {
        arco_agent_api::drift::report("codex", "item without id", Some(item_type));
        return None;
    };
    let kind = match item_type {
        "userMessage" => ItemKind::user(
            array(&raw["content"])
                .iter()
                .filter_map(user_content)
                .collect(),
        ),
        "agentMessage" => ItemKind::AgentMessage {
            text: string(raw, "text").filter(|text| !text.is_empty())?,
            streaming,
        },
        "reasoning" => ItemKind::Reasoning {
            text: reasoning_text(raw),
            streaming,
        },
        "plan" => ItemKind::Plan {
            entries: plan_text(raw["text"].as_str().unwrap_or_default()),
        },
        "hookPrompt" => notice(NoticeLevel::Info, "Codex hook prompt", raw),
        "contextCompaction" => notice(NoticeLevel::Info, "Codex compacted the context", raw),
        "enteredReviewMode" | "exitedReviewMode" => notice(NoticeLevel::Info, "Codex review", raw),
        item_type => match tool(item_type, id, raw, streaming) {
            Some(tool) => ItemKind::ToolCall(tool),
            None => {
                arco_agent_api::drift::report("codex", "app-server item", Some(item_type));
                return None;
            }
        },
    };
    Some(ItemDraft {
        id: id.into(),
        ts: raw["startedAtMs"]
            .as_i64()
            .or_else(|| raw["completedAtMs"].as_i64()),
        turn_id: turn_id.map(str::to_owned),
        kind,
    })
}

pub(crate) fn reasoning_text(raw: &Value) -> String {
    array(&raw["summary"])
        .iter()
        .chain(array(&raw["content"]))
        .filter_map(Value::as_str)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn plan_text(text: &str) -> Vec<PlanEntry> {
    (!text.is_empty())
        .then(|| PlanEntry {
            content: text.into(),
            status: PlanStatus::Pending,
        })
        .into_iter()
        .collect()
}
