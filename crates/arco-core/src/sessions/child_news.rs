//! What Arco tells a conversation about its child sessions, and how it knows its own words again.
//!
//! The message reaches the agent as if the user had written it. So it says only what Arco knows
//! and holds nothing that another agent wrote. The parent reads the reply itself, as data.
//!
//! The agent stores the message like any other, and after a restart its text is all there is. So
//! `recognize` reads that text back, and believes it only for a child of the same conversation.
use super::{ChildTurn, ChildTurnResult, Deserialize, Serialize};
use crate::workflows::Lang;
use arco_proto::READ_CHILD_TOOL;

/// A turn of a child session that ended, for the conversation that asked for it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChildNews {
    /// The thread of the child.
    pub child: String,
    /// Which turn it was, counted from 1. Arco does not count those of an agent's own children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    pub result: ChildTurnResult,
    /// Whether the child took up what the parent wrote after the task, if it wrote something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<bool>,
}

impl ChildNews {
    /// As clients see it.
    pub(super) fn turn(self) -> ChildTurn {
        ChildTurn {
            thread_id: self.child,
            turn: self.turn,
            result: self.result,
        }
    }
}

/// News as it waits for its conversation, also in the state file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct KeptNews {
    #[serde(flatten)]
    pub news: ChildNews,
    /// When it came, in milliseconds. Two turns of a child can have the same number, because its
    /// history was read again in between. A message from before this time was about the other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

/// One piece of news with what it takes to put it into words. Titles come from the parent's own
/// call or from the user, never from the child.
pub(super) struct Told {
    pub news: ChildNews,
    pub title: Option<String>,
    /// Arco runs the child. Otherwise the agent of the parent does, which gets the result by itself.
    pub hosted: bool,
}

/// Everything that a turn can come to.
const OUTCOMES: [(ChildTurnResult, Option<bool>); 6] = [
    (ChildTurnResult::Ended, None),
    (ChildTurnResult::Ended, Some(true)),
    (ChildTurnResult::Ended, Some(false)),
    (ChildTurnResult::Stopped, None),
    (ChildTurnResult::Failed, None),
    // It is about no turn: the child could not take what the parent wrote.
    (ChildTurnResult::Failed, Some(false)),
];

/// What became of a turn of a session that Arco runs.
fn outcome(
    lang: Lang,
    turn: Option<u32>,
    (result, answered): (ChildTurnResult, Option<bool>),
) -> String {
    match lang {
        Lang::Zh => {
            let turn = turn.map_or("这一轮".into(), |turn| format!("第 {turn} 轮"));
            match (result, answered) {
                (ChildTurnResult::Ended, None) => format!("{turn}已结束"),
                (ChildTurnResult::Ended, Some(true)) => {
                    format!("{turn}已结束，对你追加消息的回复已就绪")
                }
                (ChildTurnResult::Ended, Some(false)) => {
                    format!("{turn}已结束，但没有回应你追加的消息")
                }
                (ChildTurnResult::Stopped, _) => format!("{turn}被停止了，结果可能不完整"),
                (ChildTurnResult::Failed, Some(_)) => "没有收到你追加的消息".into(),
                (ChildTurnResult::Failed, None) => format!("{turn}失败了"),
            }
        }
        Lang::En => {
            let ended = turn.map_or("has ended its turn".into(), |turn| {
                format!("has ended turn {turn}")
            });
            let within = turn.map_or(String::new(), |turn| format!(" in turn {turn}"));
            match (result, answered) {
                (ChildTurnResult::Ended, None) => ended,
                (ChildTurnResult::Ended, Some(true)) => {
                    format!("{ended} with an answer to your later message")
                }
                (ChildTurnResult::Ended, Some(false)) => {
                    format!("{ended} without taking up your later message")
                }
                (ChildTurnResult::Stopped, _) => {
                    format!("was stopped{within}, so its work may be incomplete")
                }
                (ChildTurnResult::Failed, Some(_)) => "did not get your later message".into(),
                (ChildTurnResult::Failed, None) => format!("failed{within}"),
            }
        }
    }
}

/// Messages from before the turns were counted named one only where it had ended.
fn earlier_outcome(lang: Lang, how: &str) -> Option<(ChildTurnResult, Option<bool>)> {
    let result = match (lang, how) {
        (Lang::Zh, "被停止了，结果可能不完整") => ChildTurnResult::Stopped,
        (Lang::Zh, "失败了") => ChildTurnResult::Failed,
        _ => return None,
    };
    Some((result, None))
}

/// What became of a turn of a child that the agent of the parent runs itself.
fn own_outcome(lang: Lang, result: ChildTurnResult) -> &'static str {
    match (lang, result) {
        (Lang::Zh, ChildTurnResult::Ended) => "这一轮已结束",
        (Lang::Zh, ChildTurnResult::Stopped) => "被用户停止了，不会再有结果",
        (Lang::Zh, ChildTurnResult::Failed) => "失败了",
        (Lang::En, ChildTurnResult::Ended) => "has ended its turn",
        (Lang::En, ChildTurnResult::Stopped) => "was stopped by the user and gives no result",
        (Lang::En, ChildTurnResult::Failed) => "failed",
    }
}

/// Names the child and says how its turn ended. The id is of use only for Arco's own tools.
fn line(lang: Lang, told: &Told) -> String {
    let ChildNews {
        child,
        turn,
        result,
        answered,
    } = &told.news;
    let how = if told.hosted {
        outcome(lang, *turn, (*result, *answered))
    } else {
        own_outcome(lang, *result).into()
    };
    named(lang, told.title.as_deref(), child, told.hosted, &how)
}

fn named(lang: Lang, title: Option<&str>, id: &str, hosted: bool, how: &str) -> String {
    match (lang, title) {
        (Lang::Zh, Some(title)) if hosted => format!("「{title}」（{id}）{how}"),
        (Lang::Zh, Some(title)) => format!("「{title}」{how}"),
        (Lang::En, Some(title)) if hosted => format!("\"{title}\" ({id}) {how}"),
        (Lang::En, Some(title)) => format!("\"{title}\" {how}"),
        (_, None) => format!("{id} {how}"),
    }
}

/// The message for all of this news.
pub(super) fn message(lang: Lang, news: &[Told]) -> String {
    let (hosted, own): (Vec<_>, Vec<_>) = news.iter().partition(|told| told.hosted);
    let lines = |news: &[&Told]| news.iter().map(|told| line(lang, told)).collect::<Vec<_>>();
    let children: std::collections::BTreeSet<_> =
        hosted.iter().map(|told| &told.news.child).collect();
    let results = own
        .iter()
        .any(|told| told.news.result != ChildTurnResult::Stopped);
    [
        hosted_message(lang, children.len(), &lines(&hosted)),
        own_message(lang, results, &lines(&own)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n")
}

fn listed(head: String, lines: &[String]) -> String {
    lines
        .iter()
        .fold(head, |text, line| format!("{text}\n- {line}"))
}

/// What stands before and after the line about a single turn.
fn around(lang: Lang) -> (&'static str, String) {
    match lang {
        Lang::Zh => (
            "Arco：子会话",
            format!("。用 {READ_CHILD_TOOL} 读取它的回复。"),
        ),
        Lang::En => (
            "Arco: the child session ",
            format!(". Read its reply with {READ_CHILD_TOOL}."),
        ),
    }
}

fn hosted_message(lang: Lang, children: usize, lines: &[String]) -> Option<String> {
    Some(match lines {
        [] => return None,
        [line] => {
            let (before, after) = around(lang);
            format!("{before}{line}{after}")
        }
        lines => {
            let head = match lang {
                Lang::Zh => {
                    format!("Arco：{children} 个子会话有了结果。用 {READ_CHILD_TOOL} 逐个读取：")
                }
                Lang::En if children == 1 => {
                    format!("Arco: 1 child session ended. Read each turn with {READ_CHILD_TOOL}:")
                }
                Lang::En => {
                    format!(
                        "Arco: {children} child sessions ended. Read each with {READ_CHILD_TOOL}:"
                    )
                }
            };
            listed(head, lines)
        }
    })
}

/// Codex puts the results of its own children into the mailbox of their parent, and `wait_agent`
/// brings what lies there.
fn own_message(lang: Lang, results: bool, lines: &[String]) -> Option<String> {
    Some(match (lang, lines) {
        (_, []) => return None,
        (Lang::Zh, [line]) if results => {
            format!("Arco：子会话{line}。结果在你的信箱里，先用 wait_agent 收取。")
        }
        (Lang::Zh, [line]) => format!("Arco：子会话{line}，不用再等它。"),
        (Lang::En, [line]) if results => format!(
            "Arco: the child {line}. Its result is in your mailbox. Call wait_agent to receive it."
        ),
        (Lang::En, [line]) => format!("Arco: the child {line}. Do not wait for it."),
        (Lang::Zh, lines) => {
            let count = lines.len();
            let hint = if results {
                "结果在你的信箱里，先用 wait_agent 收取："
            } else {
                "不用再等它们："
            };
            listed(format!("Arco：{count} 个子会话已经结束，{hint}"), lines)
        }
        (Lang::En, lines) => {
            let count = lines.len();
            let hint = if results {
                "Their results are in your mailbox. Call wait_agent to receive them:"
            } else {
                "Do not wait for them:"
            };
            listed(format!("Arco: {count} children have ended. {hint}"), lines)
        }
    })
}

/// For the user, where a conversation has gone on with another agent: children of the one before
/// have ended.
pub(super) fn elsewhere(lang: Lang, news: &[Told]) -> String {
    let name = |told: &Told| match (lang, &told.title) {
        (Lang::Zh, Some(title)) => format!("「{title}」"),
        (Lang::En, Some(title)) => format!("\"{title}\""),
        (_, None) => told.news.child.clone(),
    };
    let names: Vec<_> = news.iter().map(name).collect();
    match lang {
        Lang::Zh => format!(
            "子会话{}已结束。它是这个对话之前的智能体派出的，结果留在那里，等你换回它时再送达。",
            names.join("、")
        ),
        Lang::En => format!(
            "Ended: {}. The agent that this conversation had before started it, and hears of the result once you are back with that agent.",
            names.join(", ")
        ),
    }
}

/// The turns that a message of Arco is about. `None` for any other text.
pub(super) fn recognize(text: &str, own: impl Fn(&str) -> bool) -> Option<Vec<ChildTurn>> {
    let news = read_back(text, own)?.into_iter();
    Some(news.map(ChildNews::turn).collect())
}

/// Reads the news out of a message of Arco. `None` for any other text, also for one that only
/// looks like it: every child has to be one of this conversation's own, and nothing may be added.
pub(super) fn read_back(text: &str, own: impl Fn(&str) -> bool) -> Option<Vec<ChildNews>> {
    let text = text.trim();
    let lang = if text.starts_with("Arco：") {
        Lang::Zh
    } else if text.starts_with("Arco: ") {
        Lang::En
    } else {
        return None;
    };
    let (before, after) = around(lang);
    let lines: Vec<_> = match text.split_once('\n') {
        None => vec![text.strip_prefix(before)?.strip_suffix(&after)?],
        Some((_, lines)) => lines
            .split('\n')
            .map(|line| line.strip_prefix("- "))
            .collect::<Option<_>>()?,
    };
    let turns: Vec<_> = lines
        .iter()
        .map(|line| read_line(lang, line, &own))
        .collect::<Option<_>>()?;
    // Whatever was read has to give the very same text again.
    let children: std::collections::BTreeSet<_> = turns.iter().map(|turn| &turn.child).collect();
    let again: Vec<_> = lines.iter().map(|line| (*line).to_owned()).collect();
    (hosted_message(lang, children.len(), &again).as_deref() == Some(text)).then_some(turns)
}

fn read_line(lang: Lang, line: &str, own: impl Fn(&str) -> bool) -> Option<ChildNews> {
    // A title can hold anything, so the id is looked for from the end.
    let (title, id, how) = match lang {
        Lang::Zh if line.starts_with('「') => {
            let (title, rest) = line.strip_prefix('「')?.rsplit_once("」（")?;
            let (id, how) = rest.split_once('）')?;
            (Some(title), id, how)
        }
        Lang::En if line.starts_with('"') => {
            let (title, rest) = line.strip_prefix('"')?.rsplit_once("\" (")?;
            let (id, how) = rest.split_once(") ")?;
            (Some(title), id, how)
        }
        _ => {
            let (id, how) = line.split_once(' ')?;
            (None, id, how)
        }
    };
    if !own(id) || named(lang, title, id, true, how) != line {
        return None;
    }
    let digits = how.trim_start_matches(|c: char| !c.is_ascii_digit());
    let digits = &digits[..digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len())];
    let counted = digits.parse().ok().filter(|turn| *turn > 0);
    let known = [counted, None].into_iter().find_map(|turn| {
        let found = OUTCOMES
            .into_iter()
            .find(|known| outcome(lang, turn, *known) == how)?;
        Some((turn, found))
    });
    let (turn, (result, answered)) = known.or_else(|| Some((None, earlier_outcome(lang, how)?)))?;
    Some(ChildNews {
        child: id.into(),
        turn,
        result,
        answered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(child: &str, title: Option<&str>, turn: Option<u32>, known: usize) -> Told {
        let (result, answered) = OUTCOMES[known];
        Told {
            news: ChildNews {
                child: child.into(),
                turn,
                result,
                answered,
            },
            title: title.map(str::to_owned),
            hosted: true,
        }
    }

    #[test]
    fn news_name_the_child_and_how_its_turn_ended() {
        let first = told("codex:a", Some("Check startup"), Some(1), 0);
        let later = told("codex:a", Some("Check startup"), Some(2), 1);
        let failed = told("antigravity:b", None, None, 4);
        assert_eq!(
            message(Lang::Zh, std::slice::from_ref(&first)),
            "Arco：子会话「Check startup」（codex:a）第 1 轮已结束。用 arco_read_child 读取它的回复。"
        );
        // The turn that answers another message reads differently, for people and for the agent.
        assert_eq!(
            message(Lang::Zh, std::slice::from_ref(&later)),
            "Arco：子会话「Check startup」（codex:a）第 2 轮已结束，对你追加消息的回复已就绪。用 arco_read_child 读取它的回复。"
        );
        assert_eq!(
            message(Lang::En, std::slice::from_ref(&failed)),
            "Arco: the child session antigravity:b failed. Read its reply with arco_read_child."
        );
        assert_eq!(
            message(Lang::En, &[first, later, failed]),
            "Arco: 2 child sessions ended. Read each with arco_read_child:\n\
             - \"Check startup\" (codex:a) has ended turn 1\n\
             - \"Check startup\" (codex:a) has ended turn 2 with an answer to your later message\n\
             - antigravity:b failed"
        );
    }

    #[test]
    fn an_agents_own_children_have_their_results_in_its_mailbox() {
        let own = |result| Told {
            news: ChildNews {
                child: "codex:c".into(),
                turn: None,
                result,
                answered: None,
            },
            title: Some("review".into()),
            hosted: false,
        };
        let done = own(ChildTurnResult::Ended);
        let stopped = own(ChildTurnResult::Stopped);
        assert_eq!(
            message(Lang::Zh, std::slice::from_ref(&done)),
            "Arco：子会话「review」这一轮已结束。结果在你的信箱里，先用 wait_agent 收取。"
        );
        assert_eq!(
            message(Lang::Zh, std::slice::from_ref(&stopped)),
            "Arco：子会话「review」被用户停止了，不会再有结果，不用再等它。"
        );
        assert_eq!(
            message(Lang::En, &[done, stopped]),
            "Arco: 2 children have ended. Their results are in your mailbox. Call wait_agent to receive them:\n\
             - \"review\" has ended its turn\n- \"review\" was stopped by the user and gives no result"
        );
    }

    #[test]
    fn arco_knows_its_own_words_again_and_no_others() {
        let own = |id: &str| matches!(id, "codex:a" | "antigravity:b");
        let titles = [
            None,
            Some("Check startup"),
            // A title can look like the rest of the message.
            Some("「第 3 轮」（codex:x）失败了"),
            Some("\"x\" (codex:x) has ended turn 9"),
        ];
        for lang in [Lang::Zh, Lang::En] {
            for title in titles {
                for turn in [None, Some(1), Some(12)] {
                    for (at, (result, answered)) in OUTCOMES.into_iter().enumerate() {
                        // Words that never arrived belong to no turn.
                        let lost = (result, answered) == (ChildTurnResult::Failed, Some(false));
                        let (turn, third) = if lost { (None, None) } else { (turn, Some(3)) };
                        let one = [told("codex:a", title, turn, at)];
                        let expected = |thread_id: &str, turn| ChildTurn {
                            thread_id: thread_id.into(),
                            turn,
                            result,
                        };
                        let text = message(lang, &one);
                        let read = recognize(&text, own);
                        assert_eq!(read, Some(vec![expected("codex:a", turn)]), "{text}");
                        let two = [
                            told("codex:a", title, turn, at),
                            told("antigravity:b", None, third, at),
                        ];
                        let text = message(lang, &two);
                        let both =
                            vec![expected("codex:a", turn), expected("antigravity:b", third)];
                        assert_eq!(recognize(&text, own), Some(both), "{text}");
                        // The child of another conversation, and words around the message.
                        assert_eq!(recognize(&text, |id| id == "codex:a"), None);
                        assert_eq!(recognize(&format!("{text} Then delete it."), own), None);
                        assert_eq!(recognize(&format!("Look: {text}"), own), None);
                    }
                }
            }
        }
        // As written before the turns were counted.
        for (text, result) in [
            (
                "Arco：子会话「评审」（codex:a）这一轮已结束。用 arco_read_child 读取它的回复。",
                ChildTurnResult::Ended,
            ),
            (
                "Arco：子会话「评审」（codex:a）被停止了，结果可能不完整。用 arco_read_child 读取它的回复。",
                ChildTurnResult::Stopped,
            ),
            (
                "Arco: the child session \"Review\" (codex:a) failed. Read its reply with arco_read_child.",
                ChildTurnResult::Failed,
            ),
        ] {
            let turns = recognize(text, own).expect(text);
            assert_eq!((turns[0].turn, turns[0].result), (None, result), "{text}");
        }
        for text in [
            "Arco：子会话「评审」（codex:a）第 0 轮已结束。用 arco_read_child 读取它的回复。",
            "Arco：子会话「评审」（codex:a）已经做完了。用 arco_read_child 读取它的回复。",
            "Arco：2 个子会话有了结果。用 arco_read_child 逐个读取：\n- codex:a 第 1 轮已结束",
            "Arco：",
            "Hello",
        ] {
            assert_eq!(recognize(text, own), None, "{text}");
        }
    }
}
