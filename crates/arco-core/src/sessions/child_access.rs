//! Who asks for a child session, and how much the child may do for it.
use super::inbox::Vouch;
use super::{
    AgentError, Arc, Core, Duration, ErrorCode, ItemKind, Mutex, Result, Session, Thread, Timeline,
};
use arco_agent_api::reviewed_access;
use arco_proto::{ACCESS_OPTION, ConfigCategory, ConfigOption, harness_of};
use std::{collections::BTreeMap, sync::Weak};

/// What an agent does without asking the user, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Access {
    /// Reads and plans.
    Read,
    /// Asks before every change and command.
    Ask,
    /// Also changes files in the project.
    Edits,
    Everything,
}

/// The modes of the agents that name such a level, the usual one first.
type Modes = [&'static [&'static str]; 4];

fn modes(harness: &str) -> Option<Modes> {
    Some(match harness {
        "claude" | "dario" => [
            &["plan"],
            &["default", "manual", "dontAsk"],
            &["acceptEdits", "auto"],
            &["bypassPermissions"],
        ],
        "antigravity" => [
            &["plan"],
            &["default"],
            &["accept-edits", "auto"],
            &["turbo"],
        ],
        "goose" => [&["chat"], &["approve", "smart_approve"], &[], &["auto"]],
        // Pi cannot be kept from changes altogether. It can ask about each one.
        "pi" => [&[], &["ask"], &["accept-edits"], &["never"]],
        _ => return None,
    })
}

const LEVELS: [Access; 4] = [Access::Read, Access::Ask, Access::Edits, Access::Everything];

fn mode_key(harness: &str) -> &'static str {
    if harness == "pi" {
        ACCESS_OPTION
    } else {
        "mode"
    }
}

impl Access {
    /// The level that the options of a session amount to, if Arco knows what they mean.
    pub fn of(agent: &str, options: &[ConfigOption]) -> Option<Self> {
        let get = |id: &str| {
            let option = options.iter().find(|option| option.id == id)?;
            Some(option.current_value.as_str()).filter(|value| !value.is_empty())
        };
        let harness = harness_of(agent);
        if harness == "codex" {
            if get("mode") == Some("plan") {
                return Some(Self::Read);
            }
            let asks = get("approvalPolicy")? != "never";
            return Some(match get("permissions").or_else(|| get("sandbox"))? {
                ":read-only" | "read-only" if asks => Self::Ask,
                ":read-only" | "read-only" => Self::Read,
                ":danger-full-access" | "danger-full-access" if !asks => Self::Everything,
                ":workspace" | "workspace-write" | ":danger-full-access" | "danger-full-access" => {
                    Self::Edits
                }
                // Only the user knows what a profile of their own allows.
                _ => return None,
            });
        }
        let mode = get(mode_key(harness));
        // Pi leaves out the choice where it cannot ask at all.
        if harness == "pi" && mode.is_none() {
            return Some(Self::Everything);
        }
        let at = modes(harness)?
            .iter()
            .position(|names| names.contains(&mode.unwrap_or("")))?;
        Some(LEVELS[at])
    }

    /// The options with which `agent` does no more than this without asking. `offered` is what is
    /// known about its choices, and can be empty.
    pub fn options(
        self,
        agent: &str,
        offered: &[ConfigOption],
    ) -> Option<BTreeMap<String, String>> {
        let choices = |id: &str| {
            let option = offered.iter().find(|option| option.id == id);
            option.map(|option| option.choices.as_slice())
        };
        let harness = harness_of(agent);
        if harness == "codex" {
            let (profile, sandbox, approval) = match self {
                Self::Read | Self::Ask => (":read-only", "read-only", "on-request"),
                Self::Edits => (":workspace", "workspace-write", "on-request"),
                Self::Everything => (":danger-full-access", "danger-full-access", "never"),
            };
            let scope = if choices("permissions").is_some() || offered.is_empty() {
                ("permissions", profile)
            } else {
                ("sandbox", sandbox)
            };
            return Some(
                [scope, ("approvalPolicy", approval)]
                    .map(|(id, value)| (id.to_owned(), value.to_owned()))
                    .into(),
            );
        }
        let key = mode_key(harness);
        let Some(modes) = modes(harness) else {
            // Without the names of its modes only one that may do everything can run it.
            return (self == Self::Everything).then(BTreeMap::new);
        };
        let has = |mode: &&str| {
            choices(key).is_none_or(|known| known.iter().any(|choice| choice.value == **mode))
        };
        let below = modes[..=self as usize]
            .iter()
            .rev()
            .flat_map(|names| names.iter());
        // An agent without a mode this narrow asks about each change instead.
        let asking = modes[Self::Ask as usize].iter();
        let mode = below.chain(asking).copied().find(has)?;
        Some(BTreeMap::from([(key.to_owned(), mode.to_owned())]))
    }

    /// Whether a conversation with this access may set a child with these options to work. One that
    /// asks about every change leaves the decision to the user in any case.
    pub fn covers(self, child: &str, options: &[ConfigOption]) -> bool {
        Self::of(child, options).map_or(self == Self::Everything, |level| {
            level <= self.max(Self::Ask)
        })
    }
}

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
            start: None,
        })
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

    /// What the conversation may do at this moment. One that cannot say so counts as one that asks.
    pub(super) fn access(&self) -> Access {
        if let Turn::Named(turn) = &self.turn
            && !self.session.allows_child_edits(turn)
        {
            return Access::Read;
        }
        let options = self.session.current_options().unwrap_or_default();
        let access = Access::of(&self.agent, &options).unwrap_or(Access::Ask);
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
    /// one a child runs on the agent of its parent.
    pub(super) fn child_agent(&self, parent: &str, wanted: Option<&str>) -> Result<String> {
        let Some(wanted) = wanted.map(str::trim) else {
            return Ok(parent.into());
        };
        let plain = |name: &str| name.to_lowercase().replace([' ', '_', '-'], "");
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
        let agents = self.usable_agents();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn options(values: &[(&str, &str)]) -> Vec<ConfigOption> {
        let option = |(id, value): &(&str, &str)| {
            serde_json::from_value(serde_json::json!({"id": id, "name": id, "category": "mode",
                "currentValue": value, "choices": [{"value": value, "name": value}]}))
            .unwrap()
        };
        values.iter().map(option).collect()
    }

    #[test]
    fn a_child_never_gets_more_than_its_parent() {
        let agents = [
            "codex",
            "claude",
            "dario",
            "antigravity",
            "goose",
            "pi",
            "claude-0123456789abcdef",
        ];
        for agent in agents {
            for level in LEVELS {
                let granted = level.options(agent, &[]).unwrap();
                let live: Vec<_> = granted
                    .iter()
                    .map(|(id, value)| (id.as_str(), value.as_str()))
                    .collect();
                assert!(
                    level.covers(agent, &options(&live)),
                    "{agent} {level:?} {granted:?}"
                );
                let got = Access::of(agent, &options(&live)).unwrap();
                assert!(got <= level.max(Access::Ask), "{agent} {level:?} {got:?}");
            }
        }
        assert_eq!(
            Access::Everything.options("claude", &[]).unwrap()["mode"],
            "bypassPermissions"
        );
        assert_eq!(
            Access::Edits.options("goose", &[]).unwrap()["mode"],
            "approve"
        );
    }

    #[test]
    fn the_access_of_every_agent_is_read_from_its_own_controls() {
        for (agent, values, expected) in [
            (
                "codex",
                vec![
                    ("permissions", ":danger-full-access"),
                    ("approvalPolicy", "never"),
                ],
                Some(Access::Everything),
            ),
            (
                "codex-0123456789abcdef",
                vec![
                    ("sandbox", "workspace-write"),
                    ("approvalPolicy", "on-request"),
                ],
                Some(Access::Edits),
            ),
            (
                "codex",
                vec![
                    ("mode", "plan"),
                    ("permissions", ":danger-full-access"),
                    ("approvalPolicy", "never"),
                ],
                Some(Access::Read),
            ),
            (
                "codex",
                vec![("permissions", "mine"), ("approvalPolicy", "never")],
                None,
            ),
            ("claude", vec![("mode", "default")], Some(Access::Ask)),
            ("dario", vec![("mode", "plan")], Some(Access::Read)),
            (
                "antigravity",
                vec![("mode", "turbo")],
                Some(Access::Everything),
            ),
            ("pi", vec![], Some(Access::Everything)),
            ("pi", vec![("access", "ask")], Some(Access::Ask)),
            ("opencode", vec![("mode", "build")], None),
        ] {
            assert_eq!(Access::of(agent, &options(&values)), expected, "{agent}");
        }
        // Nobody knows what this one does without asking.
        assert!(Access::Edits.options("opencode", &[]).is_none());
        assert!(!Access::Edits.covers("opencode", &options(&[("mode", "build")])));
        assert!(Access::Everything.covers("opencode", &options(&[("mode", "build")])));
    }

    #[test]
    fn a_mode_the_agent_does_not_offer_is_replaced_by_a_narrower_one() {
        let offered = options(&[("mode", "approve")]);
        assert_eq!(
            Access::Everything.options("goose", &offered).unwrap()["mode"],
            "approve"
        );
        assert_eq!(
            Access::Read.options("goose", &offered).unwrap()["mode"],
            "approve"
        );
    }
}
