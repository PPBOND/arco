//! Optional replies to explicit choices in an agent's final message.
use super::{
    Core, ItemDraft, ItemKind, RequestResolution, Result, StopReason, ThreadStatus, Timeline,
    bad_request,
};
use arco_proto::{InteractionRequest, Question, QuestionChoice, RequestBody};
use regex::Regex;
use std::sync::LazyLock;

static ASK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)
        请你?(?:确认.{0,16}哪|选择|选一个|选一项|选哪|选\s*[1A]|回复\s*[1A])
        |[你您](?:希望|想|要|打算|更|拍板|决定)?(?:按|用|选|采用|走|保留|倾向|偏好|喜欢).{0,16}(?:哪|还是|或)
        |(?:选|走|用|采用)哪(?:个|种|一|条|项|套)
        |(?:选|回复|回我)\s*[1A]\s*(?:还是|或|/)\s*[2B]
        |[请請](?:選擇|選一項)|你選哪
        |[你您](?:希望|想)(?:我)?(?:怎么|如何|怎样)(?:做|处理|继续|执行)
        |[你您](?:更)?(?:倾向|喜欢|希望|想要)哪
        |\bwhich\s+(?:one|option|approach|version|plan|path|would\s+you|do\s+you|should\s+(?:we|i))\b
        |\b(?:choose|pick|select)\s+(?:one|between|an\s+option|a\s+plan|[a1]\b)
        |\b(?:do|would)\s+you\s+(?:prefer|want)\s+.{0,40}\bor\b
    ").unwrap()
});
static OPTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)
    ^(?:[-+*]\s+)?(?:\*\*)?(?:(?:方案|选项|選項|option)\s*)?
    [(（]?([1-9a-h])(?:[.)）、:：．](?:\*\*\s+)?|\*\*\s*[:：]|\s+[-—]|\s+)\s*(.+)$
",
    )
    .unwrap()
});
static EXCLUDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)多[选選]|可选多|一个或多个|无需选择|不用选择|不必选择|one or more|all that apply|select (?:multiple|any|all)|multiple choices?|already (?:done|completed)|已经(?:替你|帮你)?(?:处理|执行|完成)"
).unwrap()
});
static FOLLOWUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:确认后|你确认后|等你确认|回复后|选好后|收到后|我会按|once you |after you |i['’]ll )"
).unwrap()
});

const MAX_BODY: usize = 32 * 1024;

fn plain_heading(text: &str) -> &str {
    let line = text.trim();
    let heading = line.trim_end_matches([':', '：']).trim_end();
    heading
        .strip_prefix("**")
        .and_then(|s| s.strip_suffix("**"))
        .unwrap_or(line)
        .trim()
}

fn parse(text: &str) -> Option<Question> {
    if text.len() > MAX_BODY || !text.contains('\n') || !ASK.is_match(text) {
        return None;
    }
    let mut ask = None;
    let mut first = None;
    let mut choices = Vec::new();
    let mut fence = None;
    let mut last_option = 0;
    let mut tail = false;
    let mut at = 0;
    let mut summary = false;
    let mut after_summary = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if line.starts_with("~~~") || line.starts_with("```") {
            let marker = &line[..3];
            if fence.is_none() {
                fence = Some(marker);
            } else if fence == Some(marker) {
                fence = None;
            }
            continue;
        }
        if fence.is_some() || line.starts_with('>') || indent >= 4 || raw.starts_with('\t') {
            continue;
        }
        if first.is_some_and(|(_, _, base)| indent > base) {
            continue;
        }
        at += 1;
        let (key, body) = if let Some(row) = OPTION.captures(line) {
            let key = row[1].as_bytes()[0].to_ascii_uppercase();
            let body = row.get(2)?.as_str();
            if line.as_bytes().get(1) == Some(&b'.')
                && body.starts_with(|ch: char| ch.is_ascii_digit())
                && line.as_bytes().get(2).is_some_and(u8::is_ascii_digit)
            {
                return None;
            }
            if key == b'1' || key == b'A' {
                choices.clear();
                after_summary = summary;
                first = Some((at, key, indent));
            }
            let Some((_, start, _)) = first else { continue };
            if key != start + choices.len() as u8 {
                return None;
            }
            (key, body)
        } else if ASK.is_match(line)
            && !line.starts_with(['`', '“', '"', '「'])
            && ![
                "示例",
                "提示",
                "例如",
                "示範",
                "example",
                "若出现",
                "如果出现",
            ]
            .iter()
            .any(|s| line.contains(s))
        {
            ask = Some((at, line));
            summary = false;
            tail = false;
            continue;
        } else if let Some(body) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "))
            && first.is_none_or(|(_, key, _)| key == b'-')
        {
            if first.is_some() && at != last_option + 1 {
                return None;
            }
            if first.is_none() {
                after_summary = summary;
            }
            first.get_or_insert((at, b'-', indent));
            (b'1' + choices.len() as u8, body)
        } else {
            summary = [
                "已完成",
                "完成了",
                "执行结果",
                "已处理",
                "已执行",
                "Completed",
                "Done:",
            ]
            .iter()
            .any(|s| line.contains(s));
            if first.is_some() && !FOLLOWUP.is_match(line) {
                tail = true;
            }
            continue;
        };
        let body = if line.starts_with("**") && !body.starts_with("**") {
            body.trim_end_matches([':', '：'])
                .strip_suffix("**")
                .unwrap_or(body)
                .trim()
        } else {
            plain_heading(body)
        };
        if choices.len() >= 8
            || body.is_empty()
            || body.chars().nth(120).is_some()
            || body.chars().any(char::is_control)
        {
            return None;
        }
        choices.push(QuestionChoice {
            label: format!("{}. {body}", key as char),
            description: None,
        });
        last_option = at;
        tail = false;
    }
    let (at, question) = ask?;
    let (start, marker, _) = first?;
    if choices.len() < 2 || tail || !(at < start && start - at <= 2 || at == last_option + 1) {
        return None;
    }
    let text = plain_heading(question)
        .split_inclusive(['。', '！'])
        .rfind(|s| ASK.is_match(s))?
        .trim();
    if text.chars().nth(200).is_some() || EXCLUDED.is_match(text) || (after_summary && at > start) {
        return None;
    }
    // A final question about A/B cannot turn an earlier numbered progress list into answers.
    let mentions = |key: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token.eq_ignore_ascii_case(key))
    };
    if marker != b'A' && mentions("A") && mentions("B")
        || marker == b'A' && mentions("1") && mentions("2")
    {
        return None;
    }
    Some(Question {
        id: "reply".into(),
        header: None,
        text: text.into(),
        choices,
        multi_select: false,
        allow_free_text: true,
        optional: false,
    })
}

fn comparable(label: &str) -> &str {
    let label = plain_heading(label);
    let label = match label.split_once(". ") {
        Some((prefix, rest))
            if prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_alphanumeric() =>
        {
            rest
        }
        _ => label,
    };
    ["（推荐）", "(推荐)", "(Recommended)", "(recommended)"]
        .iter()
        .find_map(|suffix| label.strip_suffix(suffix))
        .unwrap_or(label)
        .trim()
}

fn repeated(request: &InteractionRequest, question: &Question) -> bool {
    let same = |labels: &[QuestionChoice]| {
        labels.len() == question.choices.len()
            && labels
                .iter()
                .zip(&question.choices)
                .all(|(a, b)| comparable(&a.label) == comparable(&b.label))
    };
    match &request.body {
        RequestBody::Questions { questions } => {
            questions.is_empty()
                || questions.iter().any(|q| {
                    if q.choices.is_empty() {
                        q.text.trim() == question.text
                    } else {
                        same(&q.choices)
                    }
                })
        }
        RequestBody::Permission { options } => {
            request
                .call_id
                .as_deref()
                .is_some_and(|s| s.starts_with("interaction_"))
                && options.len() == question.choices.len()
                && options
                    .iter()
                    .zip(&question.choices)
                    .all(|(a, b)| comparable(&a.label) == comparable(&b.label))
        }
    }
}

fn final_question(
    prior: &[arco_proto::Item],
    turn: Option<&str>,
    claude: bool,
    excluded: &std::collections::HashSet<String>,
) -> Option<Question> {
    let same_turn = |item: &arco_proto::Item| {
        claude || turn.is_none() || item.turn_id.is_none() || item.turn_id.as_deref() == turn
    };
    let mut start = prior.len();
    let mut bytes = 0;
    let mut count = 0;
    for (i, item) in prior.iter().enumerate().rev() {
        if !same_turn(item) {
            break;
        }
        if !excluded.is_empty() && excluded.contains(&item.id) {
            return None;
        }
        match &item.kind {
            ItemKind::AgentMessage {
                text,
                streaming: false,
            } => {
                bytes += text.len() + 1;
                if bytes > MAX_BODY + 1 {
                    return None;
                }
                start = i;
                count += 1;
            }
            ItemKind::Notice { .. } if count == 0 => continue,
            ItemKind::Plan { entries }
                if entries
                    .iter()
                    .all(|p| p.status == arco_proto::PlanStatus::Completed) =>
            {
                continue;
            }
            _ => break,
        }
    }
    let texts = prior[start..].iter().filter_map(|item| match &item.kind {
        ItemKind::AgentMessage { text, .. } => Some(text.as_str()),
        _ => None,
    });
    let question = if count == 1 {
        parse(texts.into_iter().next()?)?
    } else {
        if count == 0 {
            return None;
        }
        let mut combined = String::with_capacity(bytes);
        for text in texts {
            if !combined.is_empty() && !combined.ends_with('\n') {
                combined.push('\n');
            }
            combined.push_str(text);
        }
        parse(&combined)?
    };
    // Scan the current turn for native questions only after identifying an actual choice list.
    for item in prior[..start].iter().rev() {
        if matches!(item.kind, ItemKind::TurnEnd { .. }) {
            break;
        }
        if !same_turn(item) {
            continue;
        }
        match &item.kind {
            ItemKind::UserMessage { .. } if turn.is_none() || item.turn_id.is_none() => break,
            ItemKind::Request(req) if repeated(req, &question) => return None,
            _ => {}
        }
    }
    Some(question)
}

impl Timeline {
    pub(super) fn refresh_choice(&mut self, core: &Core, id: &str, retry: bool) {
        if retry {
            self.relay.retryable(id);
        } else {
            self.relay.mark_uncertain(id);
        }
        if let Some(index) = self.pending.get(id) {
            self.emit(
                core,
                arco_proto::ThreadEvent::ItemUpdated {
                    item: self.items[*index].clone(),
                },
            );
        }
    }

    pub(super) fn choice_receipt(
        &mut self,
        core: &Core,
        id: &str,
        reply: arco_agent_api::SubmissionReply,
    ) {
        if self.suggested_reply.as_deref() != Some(id) || self.suggested_answer.is_none() {
            return;
        }
        if reply == arco_agent_api::SubmissionReply::Received {
            self.dismiss_choices(core);
        } else {
            self.suggested_answer = None;
            self.refresh_choice(core, id, reply == arco_agent_api::SubmissionReply::Rejected);
        }
    }

    pub(super) fn offer_choices(&mut self, core: &Core, end: &str) {
        // A very fast provider can finish the next turn before send() returns.
        if self.suggested_answer.is_some() && self.items.last().is_some_and(|item| item.id == end) {
            self.dismiss_choices(core);
        }
        if !self.pending.is_empty()
            || !self.queue.is_empty()
            || !self.summary.resumable
            || self.status != ThreadStatus::Idle
            || self.workflow_waiter.upgrade().is_some()
        {
            return;
        }
        let Some((last, prior)) = self.items.split_last() else {
            return;
        };
        if last.id != end
            || !matches!(
                last.kind,
                ItemKind::TurnEnd {
                    stop_reason: StopReason::EndTurn,
                    ..
                }
            )
        {
            return;
        }
        let Some(question) = final_question(
            prior,
            last.turn_id.as_deref(),
            crate::history::is_claude(&self.summary.agent_id),
            &self.no_suggestion,
        ) else {
            return;
        };
        let Ok(key) = crate::home::secret(16) else {
            return;
        };
        let id = format!("{}{key}", arco_agent_api::SUGGESTED_REPLY);
        let draft = ItemDraft {
            id: id.clone(),
            ts: last.ts,
            turn_id: None,
            kind: ItemKind::Request(InteractionRequest {
                request_id: id.clone(),
                call_id: None,
                title: question.text.clone(),
                detail: None,
                body: RequestBody::Questions {
                    questions: vec![question],
                },
                resolution: None,
            }),
        };
        self.suggested_reply = Some(id);
        let event = self.item(draft);
        self.emit(core, event);
    }

    pub(super) fn dismiss_choices(&mut self, core: &Core) {
        let Some(id) = self.suggested_reply.take() else {
            return;
        };
        let resolution = self
            .suggested_answer
            .take()
            .unwrap_or(RequestResolution::Cancelled);
        if let Some(event) = self.resolve(&id, resolution) {
            self.emit(core, event);
        }
    }

    pub(super) fn has_native_requests(&self) -> bool {
        self.pending
            .keys()
            .any(|id| Some(id) != self.suggested_reply.as_ref())
    }
}

pub(super) fn reply(resolution: &RequestResolution) -> Result<Option<String>> {
    match resolution {
        RequestResolution::Cancelled => return Ok(None),
        RequestResolution::Answered { answers } if answers.len() == 1 => {
            if let Some([text]) = answers.get("reply").map(Vec::as_slice)
                && !text.trim().is_empty()
                && text.len() <= 16 * 1024
            {
                return Ok(Some(text.clone()));
            }
        }
        _ => {}
    }
    Err(bad_request("Expected one reply to the suggested choices"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_globs_and_interaction_labels_survive() {
        let q = parse("请选择：\n1. *.rs\n2. src/**").unwrap();
        assert_eq!(q.choices[0].label, "1. *.rs");
        assert_eq!(q.choices[1].label, "2. src/**");
        let mut request = InteractionRequest {
            request_id: "r".into(),
            call_id: Some("interaction_1".into()),
            title: "Pick one".into(),
            detail: None,
            resolution: Some(RequestResolution::Cancelled),
            body: RequestBody::Permission {
                options: ["*.rs", "src/**"]
                    .map(|s| arco_proto::PermissionOption {
                        id: s.into(),
                        label: s.into(),
                        kind: arco_proto::PermissionOptionKind::AllowOnce,
                    })
                    .into(),
            },
        };
        assert!(repeated(&request, &q));
        let recommended = parse("你选哪个？\n1. *.rs（推荐）\n2. src/**").unwrap();
        assert!(repeated(&request, &recommended));
        request.title = q.text.clone();
        assert!(!repeated(
            &request,
            &parse("请选择：\n1. 全量\n2. 增量").unwrap()
        ));
        request.call_id = Some("shell".into());
        assert!(!repeated(&request, &q));
    }

    #[test]
    fn limits_exclusions_to_the_question_and_handles_markdown_numbers() {
        let q =
            parse("我已经完成初步调查。下一步请选择：\n**1.** 立即修复\n**2.** 仅记录").unwrap();
        assert_eq!(q.choices[0].label, "1. 立即修复");
        assert!(parse("请选择 API 或 BFF：\n1. API\n2. BFF").is_some());
        assert!(parse("已完成以下工作：\n1. 编译通过\n2. 测试通过\n你希望我怎么继续？").is_none());
    }

    #[test]
    fn recognizes_explicit_lists_but_not_steps_quotes_or_code() {
        for text in [
            "你希望怎么处理？\n1. 方案甲\n   1. 修改代码\n   2. 测试\n2. 方案乙",
            "- 全量\n- 增量\n你选哪个？",
            "1. 一次完成\n2. 分期\n你拍板选 1 还是 2？\n确认后我就继续。",
            "你更倾向哪种方案？\n方案 A 一次完成\n方案 B 分期开发",
            "请选择一个：\n1）整合\n2）拆分",
            "Which approach would you prefer?\nA. Inline\nB. Extract",
            "**方案 A：全量**\n**方案 B：增量**\n你更倾向哪一种？",
            "1. Red\n2. Green\n3. Blue\nPlease pick one.",
            "1. 保留\n2. 移除\n你更喜欢哪一个？",
            "请选择一种方式：\n- 一次完成\n- 分期开发",
        ] {
            assert!(parse(text).is_some(), "{text}");
        }
        for text in [
            "完成了以下步骤：\n1. 编译\n2. 测试",
            "1. 编译通过\n2. 测试通过\n若出现「请选择文件」提示，请重启。",
            "Please select one or more:\n1. Red\n2. Blue",
            "1. 编译\n2. 测试\n下一步你选 A 还是 B？",
            "请选择一种方式：\n1. 一次完成\n2. 分期开发\n我已经替你处理完毕。",
            "请选择：\n1. 只有一个",
            "你选哪个？\n1. A\n3. B",
            "> 请选择\n> 1. A\n> 2. B",
            "示例\n```md\n请选择：\n1. A\n2. B\n```",
            "请选择（可多选）\n1. A\n2. B",
            "Which option?\n    A. code\n    B. code",
            "请选择一种方式：\n- 一次完成\n- 分期开发\n我已经替你处理完毕。",
            "请选择\n1. A\n2. B\n3. C\n4. D\n5. E\n6. F\n7. G\n8. H\n9. I",
        ] {
            assert!(parse(text).is_none(), "{text}");
        }
    }
}
