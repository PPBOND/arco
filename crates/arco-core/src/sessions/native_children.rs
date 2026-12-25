//! Children that an agent starts for itself, inside the session of their parent. The user can say
//! something to them and stop them, and their parent hears when they are done.
use super::child_news::ChildNews;
use super::{
    AgentError, Arc, ChildTurnResult, ContentBlock, Core, ErrorCode, ItemDraft, ItemKind,
    NoticeLevel, Result, Thread, ThreadRespondParams, ThreadStatus, ThreadSummary, Timeline,
    Transcript, bad_request, now,
};
use crate::workflows::Lang;

impl Thread {
    /// The user's words for a child that its parent leads. It reads them before its next step.
    pub(super) async fn pass_on(
        &self,
        core: &Arc<Core>,
        summary: &ThreadSummary,
        content: Vec<ContentBlock>,
        attempt: Option<(String, String)>,
    ) -> Result<bool> {
        let gone = || {
            AgentError::new(
                ErrorCode::NotResumable,
                "The parent conversation no longer runs this child",
            )
        };
        let owner = core.child_owner(summary).ok_or_else(gone)?;
        let session = owner.session().ok_or_else(gone)?;
        let id = core
            .submit_once(&core.registry(), &summary.agent_id, || {
                session.message_child(&summary.native_id, content.clone())
            })
            .await?;
        let mut state = self.state.lock().unwrap();
        state.record_send(attempt);
        // Its history shows the message once the child has read it. Until then this one does.
        if !state.paged_history {
            state.passed_on.push(id.clone());
            let message = ItemDraft {
                id,
                ts: Some(now()),
                turn_id: None,
                kind: ItemKind::user(content),
            };
            if let Some(event) = state.apply_item(message, true, true) {
                state.emit(core, event);
            }
        }
        Ok(true)
    }

    /// The user's answer to something that a child asks. The session of its parent takes it, and
    /// the events of the child say what became of it.
    pub(super) async fn answer_native_child(&self, params: &ThreadRespondParams) -> Result<()> {
        let summary = self.state.lock().unwrap().summary.clone();
        let owner = self.core().child_owner(&summary);
        let session = owner.and_then(|owner| owner.session());
        session
            .ok_or_else(|| bad_request("Thread is not attached"))?
            .respond_child(
                &summary.native_id,
                &params.request_id,
                params.resolution.clone(),
            )
            .await
    }

    /// Stops a child in its parent's session. `turn` names the turn that another device saw.
    /// Returns false for a conversation with a session of its own.
    pub(super) async fn stop_native_child(&self, turn: Option<&str>) -> Result<bool> {
        let core = self.core();
        let summary = {
            let state = self.state.lock().unwrap();
            if state.session.is_some() {
                return Ok(false);
            }
            state.summary.clone()
        };
        let Some(owner) = core.child_owner(&summary) else {
            return Ok(false);
        };
        let Some(session) = owner.session() else {
            return Ok(false);
        };
        let child = core.inspect_child(&summary).await;
        if let Some(turn) = turn
            && child.as_ref().and_then(|child| child.turn()).as_deref() != Some(turn)
        {
            return Err(bad_request("Stale turn"));
        }
        if child.is_some_and(|child| !child.works()) {
            return Ok(true);
        }
        // Codex tells a parent nothing about a child that was stopped, so it would wait in vain.
        // One whose turn is over does not wait.
        let waits = {
            let mut state = owner.state.lock().unwrap();
            state.expect_stop(&summary.native_id) && state.active()
        };
        session.interrupt_child(&summary.native_id).await?;
        if waits {
            let parent = owner.state.lock().unwrap().summary.id.clone();
            core.tell_parent(&parent, own_news(summary.id, ChildTurnResult::Stopped));
        }
        Ok(true)
    }

    /// What names the running turn of a child to a paired device: the session and the turn in it.
    pub(super) fn native_child_turn(&self) -> Option<(Option<String>, Option<String>)> {
        let core = self.core.upgrade()?;
        let summary = self.state.lock().unwrap().summary.clone();
        let owner = core.child_owner(&summary)?;
        let turn = core.child_activity(&summary)?.turn();
        let state = owner.state.lock().unwrap();
        Some((state.relay.incarnation(), turn))
    }

    /// A child ended its turn. Codex leaves the result in the mailbox of the parent, which reads it
    /// before its next step but is not woken for it.
    pub(super) fn native_child_ended(self: &Arc<Self>, child: String, status: ThreadStatus) {
        let result = match status {
            ThreadStatus::Error => ChildTurnResult::Failed,
            _ => ChildTurnResult::Ended,
        };
        {
            let mut state = self.state.lock().unwrap();
            let read = state.items.len();
            state.unread_children.push((child, result, read));
        }
        self.tell_of_native_children();
    }

    /// Wakes a parent whose turn ended before it could read what its children sent.
    pub(super) fn tell_of_native_children(&self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let (parent, unread) = {
            let mut state = self.state.lock().unwrap();
            if state.unread_children.is_empty() || state.active() {
                return;
            }
            let children = std::mem::take(&mut state.unread_children);
            let unread: Vec<_> = children
                .into_iter()
                .filter(|(_, _, at)| !state.went_on_after(*at))
                .collect();
            (state.summary.id.clone(), unread)
        };
        for (child, result, _) in unread {
            core.tell_parent(&parent, own_news(child, result));
        }
    }
}

/// About a child that the agent of the parent runs itself. Arco does not count its turns.
fn own_news(child: String, result: ChildTurnResult) -> ChildNews {
    ChildNews {
        child,
        turn: None,
        result,
        answered: None,
    }
}

impl Timeline {
    /// Whether the agent did something new since the timeline had this many items. It has read its
    /// mailbox before that.
    fn went_on_after(&self, items: usize) -> bool {
        self.items.get(items..).is_some_and(|new| {
            new.iter().any(|item| match &item.kind {
                ItemKind::AgentMessage { .. } | ItemKind::Reasoning { .. } => true,
                // The row that reports the end of the child is no step of its parent.
                ItemKind::ToolCall(call) => call.kind != arco_proto::ToolKind::Agent,
                _ => false,
            })
        })
    }

    /// Notes which messages a child has read, and says so when it ended without reading one.
    pub(super) fn settle_passed_on(&mut self, core: &Core, history: &Transcript, ended: bool) {
        self.passed_on
            .retain(|id| !history.items.iter().any(|item| item.id == *id));
        if self.passed_on.is_empty() || !ended {
            return;
        }
        self.passed_on.clear();
        let text = match core.interface_language() {
            Lang::Zh => {
                "这个子会话在读到你的消息之前就做完了。主会话再派活给它时，它会先读到这条消息。"
            }
            Lang::En => {
                "This child ended before it read your message. It reads it first when its parent gives it more work."
            }
        };
        let notice = self.notice_with_level(NoticeLevel::Warning, text.into());
        self.emit(core, notice);
    }
}
