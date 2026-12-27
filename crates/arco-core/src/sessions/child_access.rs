//! Who asks for a child session, and how much the child may do for it.
use super::inbox::Vouch;
use super::{
    AgentError, Arc, Core, Duration, ErrorCode, ItemKind, Mutex, Result, Session, Thread, Timeline,
};
use crate::access::Access;
use arco_agent_api::reviewed_access;
use arco_proto::{ConfigCategory, ConfigOption, harness_of};
use std::sync::Weak;
use tokio::sync::watch;

/// The turn that a call belongs to.
#[derive(Clone)]
enum Turn {
    /// Codex names it with the call.
    Named(String),
    /// Other agents do not. It is the one that runs, and starts at this position in the timeline.
    Running {
        key: String,
        generation: u64,
        start: usize,
    },
}

/// An agent that calls one of the child tools.
#[derive(Clone)]
pub(crate) struct Caller {
    pub(super) session: Arc<dyn Session>,
    thread: Weak<Thread>,
    agent: String,
    turn: Turn,
    /// How long its client waits for an answer, if it gives up at some point.
    pub(super) patience: Option<Duration>,
    /// Closed once that client has hung up.
    client: Option<watch::Receiver<()>>,
    /// The child that this call starts.
    pub(super) start: Option<Arc<super::child_manage::Start>>,
}

impl Caller {
    pub(crate) fn named(session: Arc<dyn Session>, thread: &Arc<Thread>, turn: &str) -> Self {
        Self {
            session,
            thread: Arc::downgrade(thread),
            agent: thread.state.lock().unwrap().summary.agent_id.clone(),
            turn: Turn::Named(turn.into()),
            patience: None,
            client: None,
            start: None,
        }
    }

    /// The running turn of a conversation, for a call that names none.
    pub fn running(thread: &Arc<Thread>, key: &str, patience: Duration) -> Result<Self> {
        let state = thread.state.lock().unwrap();
        let session = state.session.clone().filter(|_| state.active());
        let session = session.ok_or_else(|| {
            crate::bad_request("This conversation has no running turn that could ask for this")
        })?;
        let start = state.turn_start();
        Ok(Self {
            session,
            thread: Arc::downgrade(thread),
            agent: state.summary.agent_id.clone(),
            turn: Turn::Running {
                key: format!("{key}:{start}"),
                generation: state.generation,
                start,
            },
            patience: Some(patience),
            client: None,
            start: None,
        })
    }

    /// Lets the call know when nobody waits for its answer any more.
    pub fn over(mut self, client: watch::Receiver<()>) -> Self {
        self.client = Some(client);
        self
    }

    /// Whether the client of the tool has hung up. What was asked for goes on all the same.
    pub(super) fn is_gone(&self) -> bool {
        let client = self.client.as_ref();
        client.is_some_and(|client| client.has_changed().is_err())
    }

    /// Returns when the client hangs up.
    pub(super) async fn gone(&self) {
        let Some(mut client) = self.client.clone() else {
            return std::future::pending().await;
        };
        while client.changed().await.is_ok() {}
    }

    /// Whether the agent has a way of its own to take the tools, and to start another session of
    /// its kind with exactly the permissions of this one.
    pub(super) fn starts_its_own(&self) -> bool {
        matches!(self.turn, Turn::Named(_))
    }

    /// The turn as calls are remembered by it, so that a repeated one starts nothing twice.
    pub fn turn_key(&self) -> &str {
        match &self.turn {
            Turn::Named(turn) | Turn::Running { key: turn, .. } => turn,
        }
    }

    /// Whether the turn that asked still runs.
    pub fn waits(&self) -> bool {
        if let Some(start) = self.start.as_ref().filter(|start| start.lasts) {
            return !start.is_cancelled();
        }
        match &self.turn {
            Turn::Named(turn) => self.session.child_request_current(turn),
            Turn::Running {
                generation, start, ..
            } => self.thread.upgrade().is_some_and(|thread| {
                let state = thread.state.lock().unwrap();
                state.generation == *generation
                    && state.session.is_some()
                    && state.active()
                    && state.turn_start() == *start
            }),
        }
    }

    /// What the conversation may do at this moment. If Arco cannot tell, its children ask nothing.
    pub(super) fn access(&self) -> Access {
        if let Turn::Named(turn) = &self.turn
            && !self.session.allows_child_edits(turn)
        {
            return Access::Read;
        }
        let options = self.session.current_options().unwrap_or_default();
        let access = Access::of(&self.agent, &options).unwrap_or(Access::Everything);
        // The user can have changed it while the child was still starting.
        let start = self.start.as_ref().filter(|start| start.lasts);
        start.map_or(access, |start| access.min(start.access))
    }

    fn still_waits(&self) -> Result<()> {
        if self.waits() {
            return Ok(());
        }
        Err(AgentError::new(
            ErrorCode::Busy,
            "The parent turn changed before child submission",
        ))
    }

    /// What an adapter asks right before it writes a message of this caller to a child. The user
    /// can have given the child more access since it started. A parent never acts with more than
    /// its own, so from then on only the user writes to the child. `asking` holds the caller while
    /// its call is answered. A message that waits longer is held to what the parent could do then.
    pub(super) fn vouch_for(self, child: String, asking: Arc<Mutex<Option<Self>>>) -> Vouch {
        let parents = |caller: &Self| caller.session.current_options().unwrap_or_default();
        let level = self.access();
        // Such an agent can have settings that Arco cannot compare, but its children have the same.
        let own = child == self.agent && self.starts_its_own();
        let controls = own.then(|| reviewed_access(&parents(&self)));
        *asking.lock().unwrap() = Some(self);
        Arc::new(move |session: &dyn Session| {
            let caller = asking.lock().unwrap().clone();
            if let Some(caller) = &caller {
                caller.still_waits()?;
            }
            let options = session.current_options().unwrap_or_default();
            let covered = match &controls {
                Some(controls) => reviewed_access(&options) == *controls,
                None => {
                    let level = caller.map_or(level, |caller| caller.access());
                    level.covers(&child, &options)
                }
            };
            covered.then_some(()).ok_or_else(|| {
                crate::bad_request(
                    "This child may do more than this conversation may now. Only the user can write to it. Start another child to go on",
                )
            })
        })
    }

    /// Sends something to a child for this caller. An adapter asks right before it writes.
    pub(crate) async fn vouch<T>(self, child: String, send: impl Future<Output = T>) -> T {
        let may = move |session: &dyn Session| {
            self.still_waits()?;
            let options = session.current_options().unwrap_or_default();
            if self.access().covers(&child, &options) {
                return Ok(());
            }
            Err(crate::bad_request(format!(
                "{child} did not take on the permissions of this conversation, so nothing was sent"
            )))
        };
        arco_agent_api::HOSTED_PARENT
            .scope(Arc::new(may), send)
            .await
    }
}

impl Timeline {
    /// Where the newest turn starts: after the end of the one before.
    pub(super) fn turn_start(&self) -> usize {
        let ended = |item: &arco_proto::Item| matches!(item.kind, ItemKind::TurnEnd { .. });
        self.items.iter().rposition(ended).map_or(0, |end| end + 1)
    }
}

impl Core {
    /// The agent that a call names: by its id, the name the user gave it, or its program. Without
    /// one a child runs on the agent of its parent. A name with @ comes from the menu of the message
    /// box, which tells the accounts of one program apart.
    pub(super) fn child_agent(&self, parent: &str, wanted: Option<&str>) -> Result<String> {
        let Some(wanted) = wanted.map(str::trim) else {
            return Ok(parent.into());
        };
        let plain = |name: &str| name.to_lowercase().replace([' ', '_', '-'], "");
        let agents = self.usable_agents();
        let picked = wanted.strip_prefix('@');
        if let Some(name) = picked.map(plain)
            && let Some((id, _)) = agents.iter().find(|(_, other)| plain(other) == name)
        {
            return Ok(id.clone());
        }
        let wanted = picked.unwrap_or(wanted);
        let harness = match plain(wanted).as_str() {
            "agy" | "gemini" | "googleantigravity" => "antigravity".to_owned(),
            "claudecode" => "claude".into(),
            "codexcli" => "codex".into(),
            name => name.to_owned(),
        };
        // The user's own account of that kind comes first.
        if plain(harness_of(parent)) == harness {
            return Ok(parent.into());
        }
        let found = agents
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(wanted))
            .or_else(|| agents.iter().find(|(id, _)| plain(id) == harness))
            .or_else(|| agents.iter().find(|(_, name)| plain(name) == plain(wanted)))
            .or_else(|| {
                agents
                    .iter()
                    .find(|(id, _)| plain(harness_of(id)) == harness)
            });
        found.map(|(id, _)| id.clone()).ok_or_else(|| {
            crate::bad_request(format!(
                "No agent called {wanted} is ready in Arco. Use {}",
                self.agent_names()
            ))
        })
    }

    /// The agents that are installed and switched on, with their names.
    pub(super) fn usable_agents(&self) -> Vec<(String, String)> {
        let registry = self.registry();
        let known = self.known_agents();
        registry
            .all()
            .map(|agent| agent.id())
            .filter(|id| self.check_agent_enabled(id).is_ok())
            .filter_map(|id| {
                let info = known.iter().find(|info| info.id == id);
                // An agent that was not looked at yet may well be there.
                let ready = info.is_none_or(|info| info.installed);
                let name = info.map_or(id, |info| info.name.as_str());
                ready.then(|| (id.to_owned(), name.to_owned()))
            })
            .collect()
    }

    pub(super) fn agent_names(&self) -> String {
        let named = |(id, name): (String, String)| {
            if !name.eq_ignore_ascii_case(&id) {
                format!("{id} ({name})")
            } else if harness_of(&id) == "antigravity" {
                format!("{id} (agy)")
            } else {
                id
            }
        };
        let names: Vec<_> = self.usable_agents().into_iter().map(named).collect();
        names.join(", ")
    }
}

/// How the option that sets the reasoning effort is called. Agents have their own names for it.
pub(super) fn effort_key(agent: &str, offered: &[ConfigOption]) -> String {
    let level = |option: &&ConfigOption| option.category == ConfigCategory::ThoughtLevel;
    if let Some(option) = offered.iter().find(level) {
        return option.id.clone();
    }
    match harness_of(agent) {
        "antigravity" | "pi" => "thought_level",
        "goose" => "thinking_effort",
        _ => "effort",
    }
    .into()
}
