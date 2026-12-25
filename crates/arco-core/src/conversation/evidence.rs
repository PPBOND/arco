use super::{
    ContentBlock, Result, Section, ThreadOpenResult, anchor, digest, estimate, excerpt, redact,
    render_section, tool_evidence,
};

use arco_proto::{
    Item, ItemKind::*, NoticeLevel, RequestBody, RequestResolution, ToolKind, ToolStatus,
};
struct EvidenceCollector {
    source: String,
    evidence: String,
    omitted: std::collections::BTreeSet<&'static str>,
    candidates: Vec<(u8, Section)>,
    seen_plan: bool,
    occurrence: usize,
    bytes: usize,
    count: usize,
    left: u64,
    selected: Vec<Section>,
}

pub(super) fn extract(
    snapshot: &ThreadOpenResult,
    budget: u64,
    delivered: &std::collections::HashSet<String>,
) -> Result<(Vec<Section>, Vec<String>)> {
    let mut omitted = std::collections::BTreeSet::new();
    if snapshot.has_more {
        omitted.insert("Older history outside loaded window");
    }
    let source = format!(
        "{} / {}",
        snapshot.thread.agent_id,
        snapshot.thread.model.as_deref().unwrap_or("unknown model")
    );
    let evidence = digest(&snapshot.thread.id)?;
    let mut collector = EvidenceCollector {
        source,
        evidence,
        omitted,
        candidates: Vec::new(),
        seen_plan: false,
        occurrence: 0,
        bytes: 0,
        count: 0,
        left: budget,
        selected: Vec::new(),
    };
    // Process users first, newest first. No tool output can exhaust their window.
    for users in [true, false] {
        for item in snapshot.items.iter().rev() {
            if matches!(item.kind, UserMessage { .. }) != users {
                continue;
            }
            if collector.count >= 1024 || collector.bytes >= 1024 * 1024 {
                collector.omitted.insert("Extraction window");
                break;
            }
            collector.collect(item, snapshot.thread.cwd.as_deref());
        }
        collector.select(snapshot, delivered)?;
    }
    Ok((
        collector.selected,
        collector.omitted.into_iter().map(str::to_owned).collect(),
    ))
}

impl EvidenceCollector {
    fn push(&mut self, item: &Item, rank: u8, kind: &str, raw: &str) {
        if raw.contains("[… oversized history omitted …]") {
            self.omitted.insert("History excerpt");
        }
        let index = self.occurrence;
        self.occurrence += 1;
        if raw.is_empty() {
            return;
        }
        if raw.len() > 65536 || raw.len() + self.bytes > 1024 * 1024 || self.count >= 1024 {
            self.omitted.insert("Extraction window");
            return;
        }
        self.count += 1;
        self.bytes += raw.len();
        let text = redact(raw);
        if text != raw {
            self.omitted.insert("Sensitive values redacted");
        }
        self.candidates.push((
            rank,
            Section {
                kind: kind.into(),
                text: text.into_owned(),
                ordinal: item.ordinal,
                source: self.source.clone(),
                evidence: if let Some(ts) = item.ts {
                    format!("stable/{}/{ts}", self.evidence)
                } else {
                    self.evidence.clone()
                },
                occurrence: index,
                member_rank: 0,
                excerpt_key: None,
            },
        ));
    }

    fn collect(&mut self, item: &Item, cwd: Option<&str>) {
        self.occurrence = 0;
        match &item.kind {
            UserMessage { content, .. } => self.user(item, content),
            Plan { entries } if !self.seen_plan => {
                self.seen_plan = true;
                for e in entries.iter().take(12) {
                    self.push(
                        item,
                        4,
                        "Proposed next steps",
                        &format!("{:?} · {}", e.status, e.content),
                    )
                }
            }
            ToolCall(tool)
                if matches!(
                    tool.kind,
                    ToolKind::Execute | ToolKind::Edit | ToolKind::Move | ToolKind::Delete
                ) || tool.status == ToolStatus::Failed =>
            {
                self.tool(item, tool, cwd);
            }
            Notice {
                level: NoticeLevel::Error,
                text,
                ..
            } => self.push(item, 1, "Error notice", &excerpt(text)),
            Request(req) => {
                if let RequestBody::Permission { options } = &req.body {
                    let outcome = match &req.resolution {
                        Some(RequestResolution::Selected { option_id }) => options
                            .iter()
                            .find(|o| o.id == *option_id)
                            .map(|o| format!("{:?}", o.kind))
                            .unwrap_or_else(|| "Unknown choice".into()),
                        Some(RequestResolution::Cancelled) => "Cancelled".into(),
                        _ => "Unresolved".into(),
                    };
                    self.push(
                        item,
                        1,
                        "Past permission outcome",
                        &format!("{outcome} · {}", req.title),
                    );
                }
            }
            TurnEnd { stop_reason, .. } if *stop_reason != arco_proto::StopReason::EndTurn => {
                self.push(item, 1, "Turn stopped", &format!("{stop_reason:?}"))
            }
            AgentMessage {
                text,
                streaming: false,
            } => self.push(item, 5, "Assistant · unverified", text),
            _ => {}
        }
    }

    fn tool(&mut self, item: &Item, tool: &arco_proto::ToolCall, cwd: Option<&str>) {
        let (rank, kind, text) = tool_evidence(tool, cwd);
        self.push(item, rank, kind, &text);
        if tool.content.iter().any(|content| match content {
            arco_proto::ToolContent::Terminal {
                output_deferred: Some(true),
                exit_code,
                ..
            } => tool.status == ToolStatus::Failed || exit_code.is_some_and(|code| code != 0),
            _ => false,
        }) {
            self.omitted.insert("Failure output truncated");
        }
    }

    fn user(&mut self, item: &Item, content: &[ContentBlock]) {
        let mut images = 0;
        let mut files = 0;
        for block in content {
            match block {
                ContentBlock::Text { text } => self.push(item, 0, "User", text),
                ContentBlock::Image { .. } => images += 1,
                ContentBlock::File { .. } => files += 1,
            }
        }
        if images + files > 0 {
            self.push(
                item,
                2,
                "Historical attachments",
                &format!("{images} image(s), {files} file(s), not transferred"),
            );
            self.omitted.insert("Attachments");
        }
    }

    fn select(
        &mut self,
        snapshot: &ThreadOpenResult,
        delivered: &std::collections::HashSet<String>,
    ) -> Result<()> {
        let evidence = &self.evidence;
        let candidates = &mut self.candidates;
        // For a complete projection number identical quotes in their original order.
        // Replayed item IDs and ordinal shifts must not turn old content into new evidence.
        if !snapshot.has_more {
            let mut occurrences = std::collections::HashMap::new();
            for (_, section) in candidates.iter_mut().rev() {
                let n = occurrences
                    .entry((
                        section.kind.as_str(),
                        section.text.as_str(),
                        section.occurrence,
                    ))
                    .or_insert(0usize);
                section.evidence = format!("stable/{evidence}/occurrence/{n}");
                *n += 1;
            }
        }
        candidates.sort_by_key(|(rank, s)| (*rank, std::cmp::Reverse(s.ordinal)));
        for (_, s) in candidates.drain(..) {
            if !delivered.is_empty() {
                let legacy = digest((evidence, s.ordinal, s.occurrence, &s.kind, &s.text))?;
                let key = anchor(snapshot, &s)?;
                if delivered.contains(&legacy)
                    || delivered.contains(&key)
                    || delivered.contains(&format!("excerpt/{key}"))
                {
                    continue;
                }
            }
            let cost = estimate(&render_section(&s)) + 1;
            if cost > self.left {
                self.omitted.insert("Token allowance");
                continue;
            }
            self.left -= cost;
            self.selected.push(s);
        }
        Ok(())
    }
}
