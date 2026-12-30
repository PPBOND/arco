//! What a workflow writes into step sessions, and how it reads a review's verdict.
//!
//! Every message starts with a label naming the workflow and step, so the session shows
//! where it came from (AGENTS.md, "Label the messages that Arco sends").

use std::fmt::Write;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    Zh,
    En,
}

impl Lang {
    /// The desktop's chosen language; Chinese for any `zh` variant, English otherwise.
    pub(crate) fn of(language: Option<&str>) -> Self {
        if language.is_some_and(|l| l.to_ascii_lowercase().starts_with("zh")) {
            Self::Zh
        } else {
            Self::En
        }
    }
}

pub(super) struct Context<'a> {
    pub workflow: &'a str,
    pub step: &'a str,
    /// Title and last result of each finished step before this one.
    pub upstream: &'a [(String, String)],
    /// Id and title of the steps this one may send back; empty unless it reviews.
    pub review: &'a [(String, String)],
}

pub(super) struct FeedbackText<'a> {
    pub from: &'a str,
    pub round: u32,
    pub limit: u32,
    /// `None` when the reviewing step does not pass its comments on.
    pub comments: Option<&'a [String]>,
}

pub(super) fn first_message(
    lang: Lang,
    c: &Context<'_>,
    prompt: &str,
    task: Option<&str>,
    supplement: Option<&str>,
) -> String {
    let mut text = header(lang, c);
    text.push_str(prompt.trim());
    if let Some(task) = task.map(str::trim).filter(|t| !t.is_empty()) {
        let title = pick(lang, "任务说明", "Task");
        let _ = write!(text, "\n\n{title}：\n{task}");
    }
    if let Some(extra) = supplement.filter(|s| !s.trim().is_empty()) {
        let title = pick(
            lang,
            "本步补充要求",
            "Additional instructions for this step",
        );
        let _ = write!(text, "\n\n{title}：\n{extra}");
    }
    append_upstream(lang, &mut text, c);
    append_review(lang, &mut text, c);
    text
}

pub(super) fn continuation_message(lang: Lang, c: &Context<'_>) -> String {
    let mut text = header(lang, c);
    text.push_str(pick(
        lang,
        "上游步骤已经更新，请基于下面的最新结果重新完成这一步。",
        "Earlier steps have changed. Redo this step from their latest results below.",
    ));
    append_upstream(lang, &mut text, c);
    append_review(lang, &mut text, c);
    text
}

pub(super) fn feedback_message(
    lang: Lang,
    c: &Context<'_>,
    feedback: &[FeedbackText<'_>],
) -> String {
    let mut text = header(lang, c);
    for f in feedback {
        match (lang, f.comments) {
            (Lang::Zh, Some(_)) => {
                let _ = writeln!(
                    text,
                    "【来自「{}」的意见 · 第 {}/{} 次】",
                    f.from, f.round, f.limit
                );
            }
            (Lang::En, Some(_)) => {
                let _ = writeln!(
                    text,
                    "[Feedback from \"{}\" · {}/{}]",
                    f.from, f.round, f.limit
                );
            }
            (Lang::Zh, None) => {
                let _ = writeln!(
                    text,
                    "【「{}」退回了这一步 · 第 {}/{} 次】",
                    f.from, f.round, f.limit
                );
            }
            (Lang::En, None) => {
                let _ = writeln!(
                    text,
                    "[\"{}\" sent this step back · {}/{}]",
                    f.from, f.round, f.limit
                );
            }
        }
        for comment in f.comments.unwrap_or_default() {
            let _ = writeln!(text, "- {}", comment.trim());
        }
        text.push('\n');
    }
    text.push_str(pick(
        lang,
        "请在这个会话里据此修改，完成后简要说明改了什么。",
        "Revise your work in this session accordingly, then summarize what you changed.",
    ));
    append_upstream(lang, &mut text, c);
    append_review(lang, &mut text, c);
    text
}

pub(super) fn continue_text(lang: Lang, workflow: &str, step: &str) -> String {
    let c = Context {
        workflow,
        step,
        upstream: &[],
        review: &[],
    };
    let mut text = header(lang, &c);
    text.push_str(pick(
        lang,
        "请继续完成这一步。",
        "Please continue and finish this step.",
    ));
    text
}

fn header(lang: Lang, c: &Context<'_>) -> String {
    match lang {
        Lang::Zh => format!("【工作流「{}」· 步骤「{}」】\n", c.workflow, c.step),
        Lang::En => format!("[Workflow \"{}\" · Step \"{}\"]\n", c.workflow, c.step),
    }
}

fn append_upstream(lang: Lang, text: &mut String, c: &Context<'_>) {
    if c.upstream.is_empty() {
        return;
    }
    let title = pick(lang, "前面步骤的结果", "Results of earlier steps");
    let _ = write!(text, "\n\n{title}：");
    for (step, result) in c.upstream {
        let _ = write!(text, "\n\n### {step}\n{}", result.trim());
    }
}

fn append_review(lang: Lang, text: &mut String, c: &Context<'_>) {
    if c.review.is_empty() {
        return;
    }
    text.push_str("\n\n");
    text.push_str(pick(
        lang,
        "评审完成后，请在回复最后单独输出一个代码块供工作流读取（只读最后一个）：",
        "When the review is done, end your reply with one code block for the workflow (only the last one is read):",
    ));
    text.push_str(
        "\n```arco-review\n{\"pass\": false, \"comments\": [{\"step\": \"<step id>\", \"text\": \"...\"}]}\n```\n",
    );
    text.push_str(pick(
        lang,
        "通过时 pass 为 true、comments 可为空；不通过时每条意见写明针对哪一步：",
        "Use pass true with no comments when it passes; otherwise name the step each comment is for:",
    ));
    for (id, title) in c.review {
        let _ = write!(text, "\n- {id}: {title}");
    }
}

fn pick(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

pub(super) fn delivery_failed(lang: Lang, error: &str) -> String {
    match lang {
        Lang::Zh => format!("没能把任务发给这一步的会话：{error}"),
        Lang::En => format!("Could not send the task to this step's session: {error}"),
    }
}

pub(super) fn unreadable_verdict(lang: Lang) -> String {
    pick(
        lang,
        "评审结论无法识别，请手动判定通过或退回",
        "The review's verdict could not be read. Approve or send back by hand.",
    )
    .into()
}

pub(super) fn session_error(lang: Lang) -> String {
    pick(lang, "这一步的会话出错了", "This step's session failed").into()
}

pub(super) fn stopped_early(lang: Lang) -> String {
    pick(
        lang,
        "这一步的会话停下了，没有正常结束",
        "This step's session stopped without finishing",
    )
    .into()
}

pub(super) fn no_send_back_target(lang: Lang) -> String {
    pick(
        lang,
        "点了退回，但这一步没有设置退回目标",
        "Sent back, but this step has no step to send back to",
    )
    .into()
}

pub(super) fn sent_back_by_hand(lang: Lang) -> String {
    pick(
        lang,
        "人工判定未通过，请根据评审会话中的意见修改。",
        "Not passed on review. Revise according to the review session.",
    )
    .into()
}

pub(super) fn stopped_by_user(lang: Lang) -> String {
    pick(lang, "你停止了这一步", "You stopped this step").into()
}

pub(super) fn interrupted_by_restart(lang: Lang) -> String {
    pick(
        lang,
        "Arco 重启时这一步正在运行，已中断",
        "This step was running when Arco restarted",
    )
    .into()
}

pub(super) fn limit_reached(lang: Lang, used: u32) -> String {
    match lang {
        Lang::Zh => format!("已退回 {used}/{used} 次，仍未通过"),
        Lang::En => format!("Sent back {used}/{used} times and still not passed"),
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Pass,
    /// Comments per step to send back, in the order of `targets`.
    Fail(Vec<(String, Vec<String>)>),
    Unreadable,
}

#[derive(Deserialize)]
struct RawVerdict {
    pass: bool,
    #[serde(default)]
    comments: Vec<RawComment>,
}

#[derive(Deserialize)]
struct RawComment {
    #[serde(default)]
    step: Option<String>,
    text: String,
}

/// Reads the last ```` ```arco-review ```` block of a review's answer. A comment without a
/// Malformed or ambiguous feedback must be resolved by the user.
pub(super) fn parse_verdict(answer: &str, targets: &[String]) -> Verdict {
    const FENCE: &str = "```arco-review";
    let Some(start) = answer.rfind(FENCE) else {
        return Verdict::Unreadable;
    };
    let body = &answer[start + FENCE.len()..];
    let Some(end) = body.find("```") else {
        return Verdict::Unreadable;
    };
    if !body[end + 3..].trim().is_empty() {
        return Verdict::Unreadable;
    }
    let Ok(raw) = serde_json::from_str::<RawVerdict>(body[..end].trim()) else {
        return Verdict::Unreadable;
    };
    if raw.pass {
        return if raw.comments.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Unreadable
        };
    }
    let mut groups: Vec<(String, Vec<String>)> =
        targets.iter().map(|t| (t.clone(), Vec::new())).collect();
    for comment in raw.comments {
        let text = comment.text.trim().to_owned();
        let Some(group) = groups
            .iter_mut()
            .find(|(id, _)| Some(id) == comment.step.as_ref())
        else {
            return Verdict::Unreadable;
        };
        if text.is_empty() {
            return Verdict::Unreadable;
        }
        group.1.push(text);
    }
    if groups.iter().all(|(_, comments)| comments.is_empty()) {
        return Verdict::Unreadable;
    }
    groups.retain(|(_, comments)| !comments.is_empty());
    Verdict::Fail(groups)
}
