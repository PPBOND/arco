use super::*;

pub(super) fn history_child(mut draft: ItemDraft) -> Value {
    let output = match &mut draft.kind {
        ItemKind::ToolCall(tool) => tool.output.take(),
        _ => None,
    };
    let mut kind = serde_json::to_value(draft.kind).expect("serializable Claude item");
    if let Some(output) = output {
        kind["output"] = output;
    }
    Value::Object(Map::from_iter([
        ("id".into(), Value::String(draft.id)),
        ("ts".into(), draft.ts.map_or(Value::Null, Value::from)),
        (
            "turnId".into(),
            draft.turn_id.map_or(Value::Null, Value::String),
        ),
        ("kind".into(), kind),
    ]))
}

pub(crate) fn synthetic_user(row: &Value) -> bool {
    [
        "isSynthetic",
        "isMeta",
        "isVisibleInTranscriptOnly",
        "isCompactSummary",
    ]
    .iter()
    .any(|key| row[*key] == true)
}

/// Whether a queued prompt is what somebody wrote, and not something that Claude queued itself.
pub(crate) fn typed(queued: &Value) -> bool {
    let origin = &queued["origin"];
    queued["commandMode"] == "prompt"
        && queued["isMeta"] != true
        && (origin.is_null() || origin["kind"] == "human")
}

pub(crate) fn injected_user(content: &Value, blocks: &[ContentBlock]) -> Option<InjectedUser> {
    if blocks.is_empty()
        || content
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "file"))
    {
        return None;
    }
    let text = match blocks {
        [ContentBlock::Text { text }] => Cow::Borrowed(text.as_str()),
        _ => Cow::Owned(
            blocks
                .iter()
                .map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?
                .join("\n"),
        ),
    };
    let mut remaining = text.trim();
    if matches!(
        remaining,
        "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
    ) {
        return Some(InjectedUser::Interrupted);
    }
    if let Some((body, "")) = xml_element(remaining, "task-notification") {
        return Some(InjectedUser::Task(body.into()));
    }
    if let Some((body, "")) = xml_element(remaining, "local-command-stdout") {
        return Some(InjectedUser::Stdout(body.into()));
    }
    let silent_tags = [
        "local-command-caveat",
        "command-name",
        "command-message",
        "command-args",
        "system-reminder",
    ];
    loop {
        let (_, tail) = silent_tags
            .iter()
            .find_map(|tag| xml_element(remaining, tag))?;
        remaining = tail.trim_start();
        if remaining.is_empty() {
            return Some(InjectedUser::Silent);
        }
    }
}

pub(super) fn xml_element<'a>(text: &'a str, tag: &str) -> Option<(&'a str, &'a str)> {
    text.strip_prefix('<')?
        .strip_prefix(tag)?
        .strip_prefix('>')?
        .split_once(&format!("</{tag}>"))
}

pub(super) fn xml_values<'a>(mut text: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut values = Vec::new();
    while let Some((_, rest)) = text.split_once(&open) {
        let Some((value, rest)) = rest.split_once(&close) else {
            break;
        };
        values.push(value.trim());
        text = rest;
    }
    values
}

pub(crate) fn user_content(content: &Value) -> Vec<ContentBlock> {
    if let Some(text) = content.as_str() {
        return vec![ContentBlock::Text { text: text.into() }];
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match string(block, "type")? {
            "text" => Some(ContentBlock::Text {
                text: string(block, "text")?.into(),
            }),
            "image" => {
                let source = &block["source"];
                Some(ContentBlock::Image {
                    mime_type: string(source, "media_type").unwrap_or("image/*").into(),
                    data: string(source, "data").map(str::to_owned),
                    uri: string(source, "url").map(str::to_owned),
                })
            }
            _ => None,
        })
        .collect()
}

pub(super) fn text_kind(block: &Value, streaming: bool) -> Option<ItemKind> {
    match string(block, "type")? {
        "text" => Some(ItemKind::AgentMessage {
            text: string(block, "text").unwrap_or_default().into(),
            streaming,
        }),
        "thinking" => Some(ItemKind::Reasoning {
            text: string(block, "thinking").unwrap_or_default().into(),
            streaming,
        }),
        _ => None,
    }
}

pub(super) fn tool_kind(name: &str) -> ToolKind {
    match name {
        "Read" | "NotebookRead" => ToolKind::Read,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => ToolKind::Edit,
        "Grep" | "Glob" | "WebSearch" | "ToolSearch" => ToolKind::Search,
        "Bash" | "PowerShell" | "TaskOutput" => ToolKind::Execute,
        "WebFetch" => ToolKind::Fetch,
        "Agent" | "Task" => ToolKind::Agent,
        "EnterPlanMode" | "ExitPlanMode" | "TodoWrite" => ToolKind::Think,
        _ if name.starts_with("mcp__") => ToolKind::Mcp,
        _ => ToolKind::Other,
    }
}

pub(super) fn tool_content(content: &Value) -> Vec<ToolContent> {
    if let Some(text) = content.as_str() {
        return vec![ToolContent::Text { text: text.into() }];
    }
    user_content(content)
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(ToolContent::Text { text }),
            ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            } => Some(ToolContent::Image { mime_type, data }),
            _ => None,
        })
        .collect()
}

impl Outcome {
    pub(super) fn apply(self, tool: &mut ToolCall) {
        tool.status = self.status;
        for content in &mut tool.content {
            if let ToolContent::Terminal { exit_code, .. } = content {
                *exit_code = self.exit_code.or(*exit_code);
            }
        }
    }
}

pub(super) fn shell_command(tool: &ToolCall) -> Option<String> {
    let input = tool.input.as_ref()?;
    matches!(tool.name.as_deref(), Some("Bash" | "PowerShell"))
        .then(|| string(input, "command").map(str::to_owned))
        .flatten()
}

/// Claude returns a shell result as plain text that starts with `Exit code N` after a failure.
pub(super) fn terminal_content(
    command: String,
    content: Vec<ToolContent>,
    failed: bool,
) -> Vec<ToolContent> {
    let mut text = String::new();
    let mut rest = Vec::new();
    for block in content {
        match block {
            ToolContent::Text { text: part } => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&part);
            }
            block => rest.push(block),
        }
    }
    let (exit_code, output) = match leading_exit_code(&text).filter(|_| failed) {
        Some((code, output)) => (Some(code), output.to_owned()),
        None => (None, text),
    };
    let terminal = ToolContent::Terminal {
        command: Some(command),
        cwd: None,
        output,
        output_deferred: None,
        exit_code,
    };
    std::iter::once(terminal).chain(rest).collect()
}

pub(super) fn split_number(text: &str) -> Option<(i32, &str)> {
    let end = text
        .find(|character: char| !character.is_ascii_digit() && character != '-')
        .unwrap_or(text.len());
    Some((text[..end].parse().ok()?, &text[end..]))
}

pub(super) fn leading_exit_code(text: &str) -> Option<(i32, &str)> {
    let (code, rest) = split_number(text.strip_prefix("Exit code ")?)?;
    let output = rest.trim_start_matches(['\r', '\n']);
    (rest.is_empty() || output.len() < rest.len()).then_some((code, output))
}

pub(super) fn trailing_exit_code(text: &str) -> Option<i32> {
    let (_, rest) = text.rsplit_once("exit code ")?;
    split_number(rest).map(|(code, _)| code)
}

pub(crate) fn timestamp(row: &Value) -> Option<i64> {
    iso_millis(string(row, "timestamp")?)
}

pub(crate) fn iso_millis(text: &str) -> Option<i64> {
    let number = |start, end| text.get(start..end)?.parse::<i64>().ok();
    let year = number(0, 4)?;
    let month = number(5, 7)?;
    let day = number(8, 10)?;
    let hour = number(11, 13)?;
    let minute = number(14, 16)?;
    let second = number(17, 19)?;
    if !text.ends_with('Z') || !matches!(month, 1..=12) || !matches!(day, 1..=31) {
        return None;
    }
    let prior = year - 1;
    let years = prior * 365 + prior / 4 - prior / 100 + prior / 400;
    let months = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let leap = month > 2 && year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = years - 719_162 + months[(month - 1) as usize] + day - 1 + i64::from(leap);
    let millis = if text.as_bytes().get(19) == Some(&b'.') {
        number(20, 23).unwrap_or_default()
    } else {
        0
    };
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + millis)
}
