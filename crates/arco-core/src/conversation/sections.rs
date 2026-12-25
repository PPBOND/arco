use super::{
    BTreeMap, ContentBlock, ItemKind, Result, Section, ThreadOpenResult, digest, estimate, redact,
    render_section, safe_log_tail,
};

pub(super) fn command(content: &[ContentBlock]) -> bool {
    content
        .iter()
        .find_map(|c| match c {
            ContentBlock::Text { text } => Some(text.trim_start().starts_with('/')),
            _ => None,
        })
        .unwrap_or(false)
}

pub(super) fn anchor(_snapshot: &ThreadOpenResult, section: &Section) -> Result<String> {
    full_anchor(section)
}

pub(super) fn full_anchor(section: &Section) -> Result<String> {
    digest((
        &section.evidence,
        if section.evidence.starts_with("stable/") {
            0
        } else {
            section.ordinal
        },
        section.occurrence,
        &section.kind,
        &section.text,
    ))
}

pub(super) fn excerpt(text: &str) -> String {
    safe_log_tail(text, 1536)
}

pub(super) fn tool_evidence(
    tool: &arco_proto::ToolCall,
    cwd: Option<&str>,
) -> (u8, &'static str, String) {
    use arco_proto::{ToolContent, ToolKind, ToolStatus};
    let terminal = tool.content.iter().rev().find_map(|c| match c {
        ToolContent::Terminal {
            command,
            exit_code,
            output,
            ..
        } => Some((command.as_deref(), *exit_code, output.as_str())),
        _ => None,
    });
    let exit = terminal
        .and_then(|(_, code, _)| code.map(i64::from))
        .or_else(|| {
            tool.output
                .as_ref()
                .and_then(|o| o.get("exitCode").or_else(|| o.get("exit_code")))
                .and_then(|n| n.as_i64())
        });
    let command = terminal
        .and_then(|t| t.0)
        .or_else(|| tool.input.as_ref()?.get("command")?.as_str())
        .unwrap_or(&tool.title);
    let failed = tool.status == ToolStatus::Failed || exit.is_some_and(|code| code != 0);
    let files = tool
        .locations
        .iter()
        .take(4)
        .filter_map(|loc| {
            let path = std::path::Path::new(&loc.path);
            if path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return path.file_name()?.to_str();
            }
            if path.is_relative() && !loc.path.contains(':') && !loc.path.starts_with('\\') {
                return Some(loc.path.as_str());
            }
            cwd.and_then(|base| path.strip_prefix(base).ok())
                .and_then(|p| p.to_str())
                .or_else(|| path.file_name()?.to_str())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut text = command_summary(tool, command, files, exit);
    if failed {
        append_failure(tool, &mut text, &terminal);
        return (1, "Failure evidence", text);
    }
    if tool.kind == ToolKind::Execute {
        (3, "Command", text)
    } else {
        (2, "Change", text)
    }
}

fn append_failure(
    tool: &arco_proto::ToolCall,
    text: &mut String,
    terminal: &Option<(Option<&str>, Option<i32>, &str)>,
) {
    use arco_proto::ToolContent;
    let error = tool
        .output
        .as_ref()
        .and_then(|v| {
            v.get("error")
                .or_else(|| v.get("message"))
                .unwrap_or(v)
                .as_str()
        })
        .or_else(|| {
            tool.content.iter().rev().find_map(|c| match c {
                ToolContent::Text { text } => Some(text.as_str()),
                _ => None,
            })
        });
    for detail in [terminal.map(|t| t.2), error]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
    {
        text.push_str(&format!(" · {}", excerpt(detail)));
    }
}

fn command_summary(
    tool: &arco_proto::ToolCall,
    command: &str,
    files: String,
    exit: Option<i64>,
) -> String {
    use arco_proto::ToolKind;
    let mut text = format!(
        "{:?} · {} · {}",
        tool.kind,
        tool.name.as_deref().unwrap_or(""),
        redact(command).chars().take(1024).collect::<String>()
    );
    if !files.is_empty() {
        text.push_str(&format!(" · {files}"))
    }
    if let Some(code) = exit {
        text.push_str(&format!(" · exit {code}"))
    } else if tool.kind == ToolKind::Execute {
        text.push_str(" · exit unknown")
    } else {
        text.push_str(&format!(" · {:?}", tool.status))
    }
    text
}

/// The ceiling follows task complexity. Never pad an inexpensive handoff to it.
pub(super) fn automatic_allowance(sample: &ThreadOpenResult, more: u8) -> u64 {
    use arco_proto::conversation::{COMPLEX_CONTEXT, SHORT_CONTEXT};
    let mut actions = 0;
    let mut turns = 0;
    let mut bytes = 0;
    for item in &sample.items {
        match &item.kind {
            ItemKind::ToolCall(_) | ItemKind::Plan { .. } | ItemKind::Notice { .. } => actions += 1,
            ItemKind::UserMessage { content, .. } => {
                turns += 1;
                bytes += content
                    .iter()
                    .map(|b| {
                        if let ContentBlock::Text { text } = b {
                            text.len()
                        } else {
                            0
                        }
                    })
                    .sum::<usize>();
            }
            _ => {}
        }
    }
    if more > 0 || sample.has_more || actions >= 8 || turns >= 12 || bytes > 96 * 1024 {
        COMPLEX_CONTEXT
    } else {
        SHORT_CONTEXT
    }
}

pub(super) fn shortened_quote(value: &str, bytes: usize) -> String {
    if value.len() <= bytes {
        return value.into();
    }
    let half = bytes / 2;
    let start = value.floor_char_boundary(half);
    let end = value.ceil_char_boundary(value.len().saturating_sub(half));
    format!("{}\n[… excerpt …]\n{}", &value[..start], &value[end..])
}

pub(super) fn select_history(
    history: Vec<Section>,
    budget: u64,
    omissions: &mut Vec<String>,
) -> Vec<Section> {
    let header = arco_proto::conversation::HANDOFF_HEADER;
    let mut left = budget.saturating_sub(estimate(header) + 2);
    let mut output = Vec::new();
    let priorities = history_priorities(&history);
    let HistoryGroups {
        recent,
        goals,
        evidence,
        rest,
    } = group_history(history, priorities, omissions);
    let key_count = recent.len() + goals.len() + evidence.len();
    let mut remaining_bytes = arco_proto::conversation::HANDOFF_MAX_BYTES - header.len() - 2;
    for (index, mut section) in recent
        .into_iter()
        .chain(goals)
        .chain(evidence)
        .chain(rest)
        .enumerate()
    {
        if left < 8 || output.len() >= 1024 {
            omissions.push("Token allowance".into());
            break;
        }
        let quota = if index < key_count {
            let protect = (key_count - index - 1).min(10) as u64;
            left.saturating_sub((left / 12).min(480) * protect)
                .min((budget / 4).max(256))
        } else {
            left
        };
        let (cost, bytes) = measure_section(
            &mut section,
            index < key_count,
            quota,
            remaining_bytes,
            omissions,
        );
        if cost > quota || bytes > remaining_bytes {
            omissions.push("Token allowance".into());
            continue;
        }
        remaining_bytes -= bytes;
        left -= cost;
        output.push(section);
    }
    // Priority allocates space only. An ordinal is comparable within one
    // native member. Do not imply a global clock across providers.
    output.sort_by_key(|s| (std::cmp::Reverse(s.member_rank), s.ordinal, s.occurrence));
    output
}

enum Priority {
    Recent,
    Goal,
    Evidence,
    Rest,
    Skip,
}

fn history_priorities(history: &[Section]) -> Vec<Priority> {
    let mut oldest = BTreeMap::<&str, Vec<u64>>::new();
    for s in history.iter().rev().filter(|s| s.kind == "User") {
        let list = oldest.entry(&s.source).or_default();
        if list.len() < 4 {
            list.push(s.ordinal);
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut slots = std::collections::HashSet::new();
    let mut recent = 0;
    history
        .iter()
        .map(|section| {
            if section.kind == "User" {
                recent += 1;
                if recent <= 3 {
                    Priority::Recent
                } else if oldest
                    .get(section.source.as_str())
                    .is_some_and(|ordinals| ordinals.contains(&section.ordinal))
                {
                    Priority::Goal
                } else {
                    Priority::Rest
                }
            } else if !seen.insert((&section.source, &section.kind, &section.text)) {
                Priority::Skip
            } else if slots.insert((&section.source, &section.kind)) {
                Priority::Evidence
            } else if section.kind == "Assistant · unverified" {
                Priority::Skip
            } else {
                Priority::Rest
            }
        })
        .collect()
}

#[derive(Default)]
struct HistoryGroups {
    recent: Vec<Section>,
    goals: Vec<Section>,
    evidence: Vec<Section>,
    rest: Vec<Section>,
}

fn group_history(
    history: Vec<Section>,
    priorities: Vec<Priority>,
    omissions: &mut Vec<String>,
) -> HistoryGroups {
    let mut groups = HistoryGroups::default();
    for (mut section, priority) in history.into_iter().zip(priorities) {
        match priority {
            Priority::Recent => groups.recent.push(section),
            Priority::Goal => groups.goals.push(section),
            Priority::Rest => groups.rest.push(section),
            Priority::Skip => {}
            Priority::Evidence => {
                if section.kind == "Assistant · unverified" && section.text.len() > 8192 {
                    section.excerpt_key = full_anchor(&section)
                        .ok()
                        .map(|key| format!("excerpt/{key}"));
                    section.text = shortened_quote(&section.text, 8192);
                    omissions.push("History excerpt".into());
                }
                groups.evidence.push(section);
            }
        }
    }
    // Never promote model assertions to user decisions. Protect one slot per evidence
    // category before allocating the remaining space to recent verbatim history.
    groups.goals.sort_by_key(|s| s.ordinal);
    groups.evidence.sort_by_key(|s| match s.kind.as_str() {
        "Failure evidence" | "Error notice" => 0,
        "Change" => 1,
        "Assistant · unverified" => 2,
        "Proposed next steps" => 3,
        _ => 4,
    });
    groups
}

fn measure_section(
    section: &mut Section,
    protected: bool,
    quota: u64,
    remaining_bytes: usize,
    omissions: &mut Vec<String>,
) -> (u64, usize) {
    let mut encoded = render_section(section);
    let mut cost = estimate(&encoded) + 1;
    if (cost > quota || encoded.len() > remaining_bytes) && protected && section.text.len() > 96 {
        let cap = quota.saturating_sub((cost - 1).saturating_sub(estimate(&section.text)) + 18);
        if cap > 24 {
            if section.excerpt_key.is_none() {
                section.excerpt_key = full_anchor(section)
                    .ok()
                    .map(|key| format!("excerpt/{key}"));
            }
            section.text = shortened_quote(
                &section.text,
                (cap as usize).saturating_mul(2).min(remaining_bytes),
            );
            encoded = render_section(section);
            cost = estimate(&encoded) + 1;
            omissions.push("History excerpt".into());
        }
    }
    (cost, encoded.len())
}
