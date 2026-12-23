//! Tells a conversation that a child session it did not wait for has ended its turn.
//!
//! The message reaches the agent as if the user had written it. So it says only what Arco knows
//! and holds nothing that another agent wrote. The parent reads the reply itself, as data.
use super::hosted_children::{ChildTurn, SETTLE};
use super::{
    Arc, Core, Duration, HashMap, Mutex, NoticeLevel, Result, StopReason, Thread, ThreadStatus,
    bad_request,
};
use crate::workflows::Lang;
use arco_proto::{READ_CHILD_TOOL, rpc::ErrorCode};

/// Children that end close together are reported in one message.
const GATHER: Duration = Duration::from_secs(1);
/// How often children may wake a conversation before the user writes again. Each time is a turn
/// of the user's plan, and a woken agent can start more children.
pub(super) const WAKES: u32 = 20;
/// A conversation can be busy for a moment, for example while the user changes its model.
const RETRY: Duration = Duration::from_secs(5);
const RETRIES: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TurnResult {
    Ended,
    Stopped,
    Failed,
}

type Ended = (String, TurnResult);

/// Turns that ended and that nobody was told about yet, by the conversation that asked for them.
/// An entry stays, even empty, as long as a task tells that conversation.
#[derive(Default)]
pub(super) struct News(Mutex<HashMap<String, Vec<Ended>>>);

impl News {
    /// Returns whether no task tells this conversation yet.
    fn add(&self, parent: &str, news: Ended) -> bool {
        let mut waiting = self.0.lock().unwrap();
        let first = !waiting.contains_key(parent);
        waiting.entry(parent.to_owned()).or_default().push(news);
        first
    }

    fn take(&self, parent: &str) -> Option<Vec<Ended>> {
        let mut waiting = self.0.lock().unwrap();
        let news = std::mem::take(waiting.get_mut(parent)?);
        if news.is_empty() {
            waiting.remove(parent);
            return None;
        }
        Some(news)
    }

    fn put_back(&self, parent: &str, mut news: Vec<Ended>) {
        // A conversation that the user stopped in the meantime has no entry any more.
        if let Some(waiting) = self.0.lock().unwrap().get_mut(parent) {
            news.append(waiting);
            *waiting = news;
        }
    }

    fn forget_parent(&self, parent: &str) {
        self.0.lock().unwrap().remove(parent);
    }

    /// The parent has just read this child's reply.
    pub(super) fn forget_child(&self, child: &str) {
        for news in self.0.lock().unwrap().values_mut() {
            news.retain(|(id, _)| id != child);
        }
    }
}

impl Thread {
    /// Passes the end of a turn on to the conversation that asked for it without waiting.
    /// `settled` says that a missing end is no longer on its way.
    pub(super) fn report_turn_end(self: &Arc<Self>, settled: bool) {
        let mut state = self.state.lock().unwrap();
        let Some((_, first)) = state.report_to else {
            return;
        };
        let result = match state.newest_turn(first) {
            ChildTurn::Running | ChildTurn::AwaitingUser => return,
            ChildTurn::Ended(StopReason::EndTurn, _) => TurnResult::Ended,
            ChildTurn::Ended(StopReason::Cancelled, _) => TurnResult::Stopped,
            ChildTurn::Ended(..) | ChildTurn::Settling(ThreadStatus::Error) => TurnResult::Failed,
            ChildTurn::Settling(_) if settled => TurnResult::Stopped,
            ChildTurn::Settling(_) => {
                let child = Arc::downgrade(self);
                tokio::spawn(async move {
                    tokio::time::sleep(SETTLE).await;
                    if let Some(child) = child.upgrade() {
                        child.report_turn_end(true);
                    }
                });
                return;
            }
        };
        let (parent, _) = state.report_to.take().unwrap();
        let id = state.summary.id.clone();
        drop(state);
        if let Some(core) = self.core.upgrade() {
            core.tell_parent(parent, id, result);
        }
    }

    /// The user stopped this conversation. Its children go on, but no longer wake it.
    pub(super) fn quiet_children(&self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let id = self.state.lock().unwrap().summary.id.clone();
        core.sessions.1.forget_parent(&id);
        for child in core.sessions.snapshot() {
            let mut state = child.state.lock().unwrap();
            state.report_to.take_if(|(parent, _)| *parent == id);
        }
    }
}

impl Core {
    fn tell_parent(self: &Arc<Self>, parent: String, child: String, result: TurnResult) {
        if !self.sessions.1.add(&parent, (child, result)) {
            return;
        }
        let core = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut busy = 0;
            loop {
                tokio::time::sleep(if busy == 0 { GATHER } else { RETRY }).await;
                let Some(core) = core.upgrade() else { return };
                let Some(news) = core.sessions.1.take(&parent) else {
                    return;
                };
                match core.send_child_news(&parent, &news).await {
                    Ok(()) => busy = 0,
                    Err(error) if error.code == ErrorCode::Busy && busy < RETRIES => {
                        busy += 1;
                        core.sessions.1.put_back(&parent, news);
                    }
                    Err(error) => {
                        core.sessions.1.forget_parent(&parent);
                        core.home.log(&format!(
                            "Could not tell {parent} about its child sessions: {}",
                            error.message
                        ));
                        return;
                    }
                }
            }
        });
    }

    async fn send_child_news(self: &Arc<Self>, parent: &str, news: &[Ended]) -> Result<()> {
        let archived = self.home.read_state(|state| {
            (state.threads.get(parent)).is_some_and(|overlay| overlay.archived == Some(true))
        });
        if archived {
            return Err(bad_request("The conversation is archived"));
        }
        let thread = self.thread(parent).await?;
        {
            let mut state = thread.state.lock().unwrap();
            if !state.may_wake() {
                let text = match self.interface_language() {
                    Lang::Zh => format!(
                        "子会话已结束。你上次发消息之后，子会话已经自动唤醒这里 {WAKES} 次，请发一条消息再继续。"
                    ),
                    Lang::En => format!(
                        "A child session ended. Children have woken this conversation {WAKES} times since your last message. Send one to go on."
                    ),
                };
                let notice = state.notice_with_level(NoticeLevel::Warning, text);
                state.emit(self, notice);
                return Ok(());
            }
        }
        let text = self.home.read_state(|state| {
            let title = |id: &String| {
                let title = state.threads.get(id)?.title.as_deref()?;
                Some(title.lines().next()?.chars().take(180).collect())
            };
            let news: Vec<_> = news
                .iter()
                .map(|(id, how)| (id.as_str(), title(id), *how))
                .collect();
            message(self.interface_language(), &news)
        });
        thread.send_from_arco(text, None).await?;
        thread.state.lock().unwrap().child_wakes += 1;
        Ok(())
    }
}

/// Titles come from the parent's own call or from the user, never from the child.
fn message(lang: Lang, news: &[(&str, Option<String>, TurnResult)]) -> String {
    let line = |(id, title, result): &(&str, Option<String>, TurnResult)| {
        let how = match (lang, result) {
            (Lang::Zh, TurnResult::Ended) => "这一轮已结束",
            (Lang::Zh, TurnResult::Stopped) => "被停止了，结果可能不完整",
            (Lang::Zh, TurnResult::Failed) => "失败了",
            (Lang::En, TurnResult::Ended) => "has ended its turn",
            (Lang::En, TurnResult::Stopped) => "was stopped, so its work may be incomplete",
            (Lang::En, TurnResult::Failed) => "failed",
        };
        match (lang, title) {
            (Lang::Zh, Some(title)) => format!("「{title}」（{id}）{how}"),
            (Lang::Zh, None) => format!("{id} {how}"),
            (Lang::En, Some(title)) => format!("\"{title}\" ({id}) {how}"),
            (Lang::En, None) => format!("{id} {how}"),
        }
    };
    if let [one] = news {
        let line = line(one);
        return match lang {
            Lang::Zh => format!("Arco：子会话{line}。用 {READ_CHILD_TOOL} 读取它的回复。"),
            Lang::En => {
                format!("Arco: the child session {line}. Read its reply with {READ_CHILD_TOOL}.")
            }
        };
    }
    let count = news.len();
    let mut text = match lang {
        Lang::Zh => format!("Arco：{count} 个子会话有了结果。用 {READ_CHILD_TOOL} 逐个读取："),
        Lang::En => {
            format!("Arco: {count} child sessions ended. Read each with {READ_CHILD_TOOL}:")
        }
    };
    for one in news {
        text.push_str("\n- ");
        text.push_str(&line(one));
    }
    text
}

#[test]
fn news_name_the_child_and_how_its_turn_ended() {
    let one = (
        "codex:a",
        Some("Check startup".to_owned()),
        TurnResult::Ended,
    );
    let two = ("antigravity:b", None, TurnResult::Failed);
    assert_eq!(
        message(Lang::Zh, std::slice::from_ref(&one)),
        "Arco：子会话「Check startup」（codex:a）这一轮已结束。用 arco_read_child 读取它的回复。"
    );
    assert_eq!(
        message(Lang::En, std::slice::from_ref(&two)),
        "Arco: the child session antigravity:b failed. Read its reply with arco_read_child."
    );
    assert_eq!(
        message(Lang::En, &[one, two]),
        "Arco: 2 child sessions ended. Read each with arco_read_child:\n\
         - \"Check startup\" (codex:a) has ended its turn\n- antigravity:b failed"
    );
}
