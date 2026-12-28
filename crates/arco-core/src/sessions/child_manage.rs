//! What a conversation does with the child sessions that its agent started: it lists them, puts
//! them away, stops them cleanly and gives them folders of their own.
use super::child_access::Caller;
use super::hosted_children::{Answer, Outcome, turned_off};
use super::{Arc, Core, Duration, Result, Thread, ThreadStatus, ThreadSummary, Timeline, internal};
use crate::home::ChildRecord;
use arco_agent_api::ChildCall;
use serde_json::{Map, Value};
use tokio::{sync::Semaphore, time::Instant};

mod archive;
mod limits;
mod list;
pub(super) mod speed;
mod start;
mod stop;
mod taken_up;
mod worktree;

pub(super) use start::{Start, Starts, is_ticket};
pub(super) use worktree::ChildFolder;

/// What a call of one of the tools came to.
pub(super) enum Called {
    /// This answers it, together with what else there is to say.
    Done(Outcome, Map<String, Value>),
    /// The child is being stopped. Its background work may have to end, too.
    Stopping(Arc<Thread>, stop::Stopped, bool),
}

impl From<Outcome> for Called {
    fn from(outcome: Outcome) -> Self {
        Self::Done(outcome, Map::new())
    }
}

impl From<String> for Called {
    fn from(text: String) -> Self {
        Outcome::Text(text).into()
    }
}

impl Called {
    /// Answers the call. This can take a whole turn. `asked` is when the call was made.
    pub(super) async fn answer(self, caller: &Caller, asked: Instant) -> Result<String> {
        // Its client counts from there, whatever was done since.
        let left = |patience: Duration| patience.saturating_sub(asked.elapsed());
        let mut caller = caller.clone();
        caller.patience = caller.patience.map(left);
        let caller = &caller;
        match self {
            Self::Done(outcome, more) => with(outcome.text(caller).await?, more),
            Self::Stopping(child, stopped, background) => {
                let report = child.answer_parent(caller, Answer::stopped()).await?;
                let more = child.report_stop(stopped, background).await;
                with(report, more)
            }
        }
    }
}

/// Adds to the report of a child. What both say in words goes together.
fn with(report: String, mut more: Map<String, Value>) -> Result<String> {
    if more.is_empty() {
        return Ok(report);
    }
    let mut report: Map<String, Value> = serde_json::from_str(&report).map_err(internal)?;
    if let (Some(Value::String(said)), Some(Value::String(note))) =
        (report.get("note"), more.get_mut("note"))
    {
        note.insert_str(0, &format!("{said} "));
    }
    report.extend(more);
    serde_json::to_string(&report).map_err(internal)
}

/// A child as its parent hears of it.
struct Child {
    /// With what holds at this moment.
    summary: ThreadSummary,
    /// In memory, which it always is while it does something.
    thread: Option<Arc<Thread>>,
}

impl Child {
    fn works(&self) -> bool {
        matches!(
            self.summary.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        )
    }

    fn call(&self) -> Option<&str> {
        self.summary.parent.as_ref()?.call_id.as_deref()
    }

    /// Read only what this operation needs. A partial history still uses the saved record.
    fn for_parent<T: Default>(
        &self,
        core: &Core,
        live: impl FnOnce(&Timeline) -> T,
        saved: impl FnOnce(&ChildRecord) -> T,
    ) -> T {
        if let Some(thread) = &self.thread {
            let state = thread.state.lock().unwrap();
            if state.family.parent.is_some() {
                if !state.paged_history {
                    return live(&state);
                }
                if let Some(record) = state.family.kept_child() {
                    return saved(record);
                }
            }
        }
        core.home.read_state(|state| {
            let record = state
                .threads
                .get(&self.summary.id)
                .and_then(|t| t.child.as_ref());
            record.map(saved).unwrap_or_default()
        })
    }

    fn has_unread(&self, core: &Core) -> bool {
        self.for_parent(
            core,
            |state| match &state.asks.stored {
                Some(stored) => !stored.is_empty(),
                None => !state.asks.unread.is_empty(),
            },
            |record| !record.unread.is_empty(),
        )
    }
}

impl Core {
    /// Does what one of the parent's tools asks.
    pub(super) async fn child_call(
        self: &Arc<Self>,
        caller: &Caller,
        parent: ThreadSummary,
        starting: Arc<Semaphore>,
        call: ChildCall,
    ) -> Result<Called> {
        let call = match self.past_start(caller, &parent.id, call).await? {
            Ok(call) => call,
            Err(answer) => return Ok(answer.into()),
        };
        match call {
            ChildCall::List { archived } => Ok(self.list_children(parent, archived).await?.into()),
            ChildCall::Archive {
                ids,
                all_read,
                except,
            } => {
                let done = if all_read {
                    self.archive_read_children(&parent.id, ids, &except).await?
                } else {
                    self.archive_children(&parent.id, ids).await?
                };
                Ok(done.report().to_string().into())
            }
            ChildCall::Stop { id, background } => {
                let child = self.requested_child(&parent.id, &id).await?;
                let stopped = child.stop_for_parent().await?;
                // This call says how things stand.
                self.withdraw_news(&parent.id, &id, None);
                Ok(Called::Stopping(child, stopped, background))
            }
            ChildCall::Start { .. } => self.start_child(caller, parent, starting, call).await,
            ChildCall::Message { ref id, .. } => {
                let id = id.clone();
                // Codex keeps the tools that a conversation began with. What gives a child no work
                // stays, so that the agent can finish what it has begun.
                let options = self.home.saved_thread_options(&parent.id);
                if !self.child_sessions(&options)? {
                    return Err(turned_off());
                }
                self.admit_turn(&parent.id, &id).await?;
                let outcome = self.run_child_call(caller, parent, starting, call).await?;
                self.bring_back(id).await?;
                Ok(outcome.into())
            }
            ChildCall::Read { .. } | ChildCall::Agents { .. } => {
                let outcome = self.run_child_call(caller, parent, starting, call).await?;
                Ok(outcome.into())
            }
        }
    }

    async fn children_of(self: &Arc<Self>, parent: &str) -> Result<Vec<Child>> {
        let core = self.clone();
        let parent = parent.to_owned();
        tokio::task::spawn_blocking(move || Ok(core.read_children(&parent)?.collect()))
            .await
            .map_err(internal)?
    }

    /// The children that the agent of a conversation started, the latest first. Those that the user
    /// deleted are gone.
    fn read_children(&self, parent: &str) -> Result<impl Iterator<Item = Child> + '_> {
        let ids: Vec<_> = self.home.read_state(|state| {
            let own = state.threads.iter().filter(|(_, child)| {
                child.delegated_parent.as_deref() == Some(parent)
                    && child.delegated_call.is_some()
                    && !child.deleted
            });
            own.map(|(id, _)| id.clone()).collect()
        });
        let children = if ids.is_empty() {
            Vec::new()
        } else {
            self.store.lookup_catalog(&ids)?
        };
        Ok(children.into_iter().map(move |summary| Child {
            thread: self.sessions.get(&summary.id),
            summary: self.overlay_with_live(summary),
        }))
    }
}
