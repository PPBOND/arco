//! Lets a conversation find its children again after its context was compacted or Arco restarted.
use super::super::child_reports::Turn;
use super::super::{Arc, ChildTurnResult, Core, Result, ThreadStatus, ThreadSummary, internal};
use super::Child;
use arco_proto::ThreadUsage;
use serde_json::{Value, json};

/// More than a parent can make use of. The latest come first.
const LISTED: usize = 50;

/// How full the context of a session is, as far as its agent says.
pub(super) fn context(usage: &ThreadUsage) -> Option<String> {
    let last = usage.last_turn.as_ref()?;
    let used = last.context_used.filter(|used| *used > 0)?;
    let tokens = |count: u64| {
        if count >= 1000 {
            format!("{}k", count.div_ceil(1000))
        } else {
            count.to_string()
        }
    };
    let window = last
        .context_window
        .or_else(|| usage.total.as_ref()?.context_window);
    Some(match window.filter(|window| *window > 0) {
        Some(window) => format!(
            "{}% of {} tokens",
            (used * 100).div_ceil(window),
            tokens(window)
        ),
        None => format!("{} tokens", tokens(used)),
    })
}

impl Child {
    pub(super) fn state(&self) -> &'static str {
        match self.summary.status {
            ThreadStatus::Running => "running",
            ThreadStatus::AwaitingInput => "waiting_for_user",
            ThreadStatus::Idle | ThreadStatus::Error => match self.last_result() {
                Some(ChildTurnResult::Ended) => "completed",
                Some(ChildTurnResult::Stopped) => "stopped",
                Some(ChildTurnResult::Failed) => "failed",
                None => "idle",
            },
        }
    }

    /// How its last turn ended, as Arco saw it and has kept it, whether or not the child is in
    /// memory. Without that nobody knows whether it went well: many agents keep a turn that failed
    /// like one that did.
    fn last_result(&self) -> Option<ChildTurnResult> {
        let status = self.summary.status;
        if status == ThreadStatus::Error {
            return Some(ChildTurnResult::Failed);
        }
        let end = Some(self.summary.last_turn.as_ref()?.stop_reason);
        Some(Turn { items: 0..0, end }.result(status))
    }

    /// How full its context is. This can read the index.
    pub(super) fn context(&self, core: &Core) -> Option<String> {
        let live = self.thread.as_ref().and_then(|thread| {
            let state = thread.state.lock().unwrap();
            context(&state.usage)
        });
        live.or_else(|| context(&core.store.history_usage(&self.summary.id).ok()??))
    }

    fn describe(&self, core: &Core, parent: &ThreadSummary) -> Value {
        let thread = &self.summary;
        let (turns, unread): (u32, Vec<u32>) = self.for_parent(
            core,
            |state| {
                let unread = match &state.asks.stored {
                    Some(stored) => stored.iter().map(|entry| entry.turn).collect(),
                    None => state.asks.unread.iter().copied().collect(),
                };
                (state.ended_turns(), unread)
            },
            |record| {
                (
                    record.turns,
                    record.unread.iter().map(|entry| entry.turn).collect(),
                )
            },
        );
        let mut child = json!({
            "id": thread.id,
            "title": thread.title.lines().next().unwrap_or_default(),
            "agent": thread.agent_id,
            "status": self.state(),
            "turns": turns + u32::from(self.works()),
        });
        let mut add = |name: &str, value: Option<Value>| {
            if let Some(value) = value {
                child[name] = value;
            }
        };
        add("model", thread.model.clone().map(Value::from));
        add("context", self.context(core).map(Value::from));
        add("unread_turns", (!unread.is_empty()).then(|| unread.into()));
        let own_folder = thread
            .cwd
            .as_ref()
            .filter(|cwd| parent.cwd.as_ref() != Some(*cwd));
        add("worktree", own_folder.cloned().map(Value::from));
        add("archived", thread.archived.then_some(true.into()));
        child
    }
}

impl Core {
    /// The children of a conversation as its agent reads them, those that were put away only if
    /// it asks for them.
    pub(super) async fn list_children(
        self: &Arc<Self>,
        parent: ThreadSummary,
        archived: bool,
    ) -> Result<String> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let children = core.read_children(&parent.id)?;
            let starting = core.child_tools.starts.pending(&parent.id);
            let mut listed: Vec<_> = starting.iter().map(|start| start.report()).collect();
            let (mut away, mut older) = (0usize, 0usize);
            for child in children {
                if !archived && child.summary.archived {
                    away += 1;
                } else if listed.len() >= starting.len() + LISTED {
                    older += 1;
                } else {
                    listed.push(child.describe(&core, &parent));
                }
            }
            let mut list = json!({});
            list["children"] = Value::Array(listed);
            if older > 0 {
                list["older"] = older.into();
            }
            if away > 0 {
                list["archived"] = away.into();
            }
            serde_json::to_string(&list).map_err(internal)
        })
        .await
        .map_err(internal)?
    }
}

#[test]
fn the_context_of_a_child_reads_at_a_glance() {
    let usage = |used, window| -> ThreadUsage {
        serde_json::from_value(json!({"rateLimits": [], "total": null,
            "lastTurn": {"contextUsed": used, "contextWindow": window}}))
        .unwrap()
    };
    assert_eq!(
        context(&usage(Some(81_500), Some(200_000))).as_deref(),
        Some("41% of 200k tokens")
    );
    assert_eq!(context(&usage(None, Some(200_000))), None);
    assert_eq!(context(&ThreadUsage::default()), None);
}
