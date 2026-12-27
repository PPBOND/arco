//! Stops a child for its parent: the running turn, the agents that the child runs itself and what
//! the parent wrote that the child has not got.
//!
//! The messages of the user stay. They wait in the child until the user goes on there. What the
//! child left running in the background stays, too, unless the parent asks for its end: nobody
//! else may know that it is a server that the user looks at, and it cannot be brought back. The
//! parent hears that it is there.
use super::super::{Arc, Core, Duration, Result, Session, Thread, Timeline};
use arco_proto::{ItemKind, ToolKind, ToolStatus};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use tokio::time::Instant;

/// How long the agents that a child runs itself have to end.
const OWN_AGENTS: Duration = Duration::from_secs(3);
/// The commands of a stopped turn take a moment to go.
const EXITS: Duration = Duration::from_millis(1500);
const LOOK: Duration = Duration::from_millis(100);

/// What a stop ended.
pub(in crate::sessions) struct Stopped {
    turn: bool,
    own_agents: usize,
    withdrawn: usize,
}

/// What an agent left running after its turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Background {
    /// `None` when the system does not say.
    pub count: Option<usize>,
    /// Other conversations have the same program. It does not tell whose the processes are, so
    /// these are the commands that still run in the timeline.
    pub shared: bool,
}

impl Background {
    pub(super) fn any(self) -> bool {
        self.count != Some(0)
    }
}

impl Timeline {
    /// The commands of turns that are over and that have not ended themselves.
    fn open_commands(&self) -> usize {
        let open = self.items.iter().filter(|item| {
            matches!(&item.kind, ItemKind::ToolCall(call)
                if call.kind == ToolKind::Execute && call.status == ToolStatus::InProgress)
        });
        open.count()
    }
}

impl Thread {
    /// Ends what this child does. Its parent hears how the turn ended from [`Thread::answer_parent`].
    pub(in crate::sessions) async fn stop_for_parent(self: &Arc<Self>) -> Result<Stopped> {
        let core = self.core();
        // What the parent wrote ends with the turn, see `Thread::rest`.
        let (turn, withdrawn) = {
            let mut state = self.state.lock().unwrap();
            (state.begin_parent_stop(), state.undelivered().0)
        };
        let stopped = self.interrupt().await;
        if let Some(turn) = turn {
            self.state
                .lock()
                .unwrap()
                .finish_parent_stop(turn, stopped.is_ok());
            self.settle_asks(super::super::child_reports::Look::Event);
        }
        stopped?;
        Ok(Stopped {
            turn: turn.is_some(),
            own_agents: self.stop_own_agents(&core).await,
            withdrawn,
        })
    }

    /// Stops the agents that the agent of this child runs inside its session, also those that one
    /// of them starts in the meantime. Returns how many there were.
    async fn stop_own_agents(&self, core: &Core) -> usize {
        let mut told = HashSet::new();
        let until = Instant::now() + OWN_AGENTS;
        loop {
            let (session, working) = {
                let mut state = self.state.lock().unwrap();
                let working = state.working_children();
                for child in &working {
                    // Its end is no news to the child that is stopped as well.
                    state.quiet_native_child(child);
                }
                (state.session.clone(), working)
            };
            let Some(session) = session.filter(|_| !working.is_empty()) else {
                return told.len();
            };
            for child in working {
                if told.insert(child.clone())
                    && let Err(error) = session.interrupt_child(&child).await
                {
                    core.home
                        .log(&format!("Could not stop the agent {child}: {error}"));
                }
            }
            if Instant::now() >= until {
                return told.len();
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Whether the program behind a session also runs others.
    fn shares_program(&self, session: &Arc<dyn Session>) -> bool {
        let Some(program) = session.runtime_pid() else {
            return false;
        };
        let threads = self.core().sessions.snapshot();
        threads.iter().any(|other| {
            let other = other.session();
            other.is_some_and(|other| {
                !Arc::ptr_eq(&other, session) && other.runtime_pid() == Some(program)
            })
        })
    }

    /// What this child left running. Nothing runs without a session.
    pub(super) fn background(&self) -> Background {
        let Some(session) = self.session() else {
            return Background {
                count: Some(0),
                shared: false,
            };
        };
        let shared = self.shares_program(&session);
        let count = if shared {
            Some(self.state.lock().unwrap().open_commands())
        } else {
            session.exit_background_count()
        };
        Background { count, shared }
    }

    /// Ends the program of this child with everything below it. The next message starts it again.
    async fn end_background(&self) -> Result<()> {
        self.detach(true).await
    }

    /// Says what a stop ended and what is still there.
    pub(super) async fn report_stop(
        self: &Arc<Self>,
        stopped: Stopped,
        end_background: bool,
    ) -> Map<String, Value> {
        let until = Instant::now() + EXITS;
        let mut background = self.background();
        while background.any() && Instant::now() < until {
            tokio::time::sleep(LOOK).await;
            background = self.background();
        }
        let (active, users, own_agents) = {
            let state = self.state.lock().unwrap();
            let users = state.undelivered().1;
            (state.active(), users, state.working_children().len())
        };
        let mut ended = Map::new();
        let mut left = Map::new();
        let mut note = None;
        if background.any() {
            // What the user queued can be about these processes, and others may share the program.
            let ends = end_background && !active && users == 0 && !background.shared;
            let failure = if ends {
                self.end_background().await.err()
            } else {
                None
            };
            let count = background.count.map_or("unknown".into(), Value::from);
            if ends && failure.is_none() {
                ended.insert("background_processes".into(), count);
            } else {
                left.insert("background_processes".into(), count);
                note = Some(match failure {
                    Some(error) => format!("The background processes did not end: {error}"),
                    None if active => "It is still working. Its background processes can be ended once its turn is over.".into(),
                    None if background.shared => "The program that runs them also runs other conversations, so Arco does not end it. Only the user can.".into(),
                    None if end_background => "The background processes stay because the user has messages waiting in this child.".into(),
                    None => "Call this again with end_background=true if nobody needs the background processes. The user may be using one, such as a server.".to_owned(),
                });
            }
        }
        for (name, count) in [
            ("turn", usize::from(stopped.turn && !active)),
            ("own_agents", stopped.own_agents.saturating_sub(own_agents)),
            ("messages_not_delivered", stopped.withdrawn),
        ] {
            if count > 0 {
                ended.insert(name.into(), count.into());
            }
        }
        for (name, count) in [("own_agents", own_agents), ("messages_of_the_user", users)] {
            if count > 0 {
                left.insert(name.into(), count.into());
            }
        }
        let mut more = Map::from_iter([("ended".to_owned(), Value::Object(ended))]);
        if !left.is_empty() {
            more.insert("still_there".into(), left.into());
        }
        if let Some(note) = note {
            more.insert("note".into(), json!(note));
        }
        more
    }
}
