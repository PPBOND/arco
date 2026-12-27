//! The agents that a message can call with @. Each works in a child session of its own, and the
//! agent of the conversation divides the work among them. The name goes into the message as text,
//! with the model and the effort in brackets if the user chose them: `@Codex (GPT-6.3-Astra, High)`.
//! Only the model control changes the model of the conversation itself.
use super::*;
use arco_proto::{AgentInfo, AuthState, CHILD_SESSIONS_OPTION, harness_of};

/// Whether the agent of a conversation can give work to others.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Calls {
    Allowed,
    /// The user switched child sessions off for this conversation.
    Off,
    /// A child leaves new tasks to its parent, and some agents cannot take the tools for them.
    #[default]
    Never,
}

/// What stands in the brackets behind a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Model,
    Effort,
}

/// The name of an agent right before the caret, and what it runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Call {
    /// The ID of the agent.
    pub(super) agent: String,
    /// What calls it, without the @.
    pub(super) name: String,
    /// The model and the effort as the message has them.
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    /// The one that is being typed. The query of the trigger is how far it is.
    pub(super) typing: Option<Part>,
}

/// A name as it is typed after @, which ends at the first space.
pub(super) fn plain(name: &str) -> String {
    let mut name = name.to_lowercase();
    name.retain(|c| c != ' ');
    name
}

/// The call that ends at the caret. `names` has the ID of each agent and what calls it.
pub(super) fn call<'a>(
    text: &str,
    caret: usize,
    names: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<Trigger> {
    let before = text.get(..caret)?;
    let start = before.rfind('@').filter(|at| starts_name(&before[..*at]))?;
    let rest = &before[start + 1..];
    let begins = |name: &str| {
        let said = rest.get(..name.len());
        said.is_some_and(|said| said.eq_ignore_ascii_case(name))
    };
    let named = names.filter(|(_, name)| begins(name));
    let (agent, name) = named.max_by_key(|(_, name)| name.len())?;
    let behind = rest[name.len()..].strip_prefix(' ')?;
    let (said, open) = match behind.strip_prefix('(') {
        None if behind.is_empty() => ("", false),
        None => return None,
        Some(inside) => match inside.split_once(')') {
            None => (inside, true),
            Some((said, " ")) => (said, false),
            Some(_) => return None,
        },
    };
    let mut parts = said.split(',').map(str::trim);
    let (model, effort) = (parts.next().unwrap_or_default(), parts.next());
    if parts.next().is_some() || said.contains(['\n', '(']) {
        return None;
    }
    let typing = open.then_some(match effort {
        None => Part::Model,
        Some(_) => Part::Effort,
    });
    let effort = effort.unwrap_or_default();
    let has = |part: Part, said: &str| {
        (typing != Some(part) && !said.is_empty()).then(|| said.to_owned())
    };
    let query = match typing {
        None => "",
        Some(Part::Model) => model,
        Some(Part::Effort) => effort,
    };
    Some(Trigger {
        command: false,
        call: Some(Call {
            agent: agent.to_owned(),
            name: name.to_owned(),
            model: has(Part::Model, model),
            effort: has(Part::Effort, effort),
            typing,
        }),
        query: query.to_lowercase(),
        start,
        end: caret + if open { closing(&text[caret..]) } else { 0 },
    })
}

/// Whether a name ends before this text. It goes on in `@codex-work`, `@pi/notes.md` and `@Codexes`.
fn ends_name(after: &str) -> bool {
    let mut after = after.chars();
    let word = |c: char| c.is_ascii_alphanumeric();
    match after.next() {
        Some('.') => !after.next().is_some_and(word),
        Some(c) => !word(c) && !matches!(c, '-' | '_' | '/' | '\\' | '@' | ':'),
        None => true,
    }
}

/// How long the brackets behind a name are that say a model and an effort, with the space.
fn brackets(after: &str) -> usize {
    let said = after.strip_prefix(" (").and_then(|said| {
        // Stop at the next opening bracket even if no call in the draft is closed.
        let end = said.find(['(', ')', '\n'])?;
        (said[end..].starts_with(')') && said[..end].matches(',').count() < 2)
            .then_some(&said[..end])
    });
    said.map_or(0, |said| said.len() + 3)
}

/// Every call in a text, with the place of its name in `names`. An @ in code calls nobody.
pub(crate) fn calls_in<'a>(
    text: &str,
    names: impl Iterator<Item = &'a str> + Clone,
) -> Vec<(std::ops::Range<usize>, usize)> {
    let mut found = Vec::new();
    let (mut from, mut code) = (0, false);
    while let Some(at) = text[from..].find(['@', '`']).map(|at| from + at) {
        from = at + 1;
        if text[at..].starts_with('`') {
            code = !code;
            continue;
        }
        if code || !starts_name(&text[..at]) {
            continue;
        }
        let rest = &text[from..];
        let said = names.clone().enumerate().filter(|(_, name)| {
            let said = rest.get(..name.len());
            !name.is_empty()
                && said.is_some_and(|said| said.eq_ignore_ascii_case(name))
                && ends_name(&rest[name.len()..])
        });
        if let Some((index, name)) = said.max_by_key(|(_, name)| name.len()) {
            let end = from + name.len();
            let end = end + brackets(&text[end..]);
            found.push((at..end, index));
            from = end;
        }
    }
    found
}

/// How much of this text still belongs to the brackets that the caret stands in.
fn closing(after: &str) -> usize {
    match after.find(['(', ')', '@', '\n']) {
        Some(at) if after[at..].starts_with(')') => {
            at + 1 + usize::from(after[at + 1..].starts_with(' '))
        }
        _ => 0,
    }
}

impl Conversation {
    pub(super) fn calls(&self) -> Calls {
        // A child works in the folder of its parent.
        let alone = match &self.product.thread {
            Some(thread) => thread.parent.is_some() || thread.cwd.is_none(),
            None => self.product.new_parent().is_some(),
        };
        if alone {
            return Calls::Never;
        }
        let options = &self.product.options;
        match options.iter().find(|o| o.id == CHILD_SESSIONS_OPTION) {
            Some(option) if option.current_value == "enabled" => Calls::Allowed,
            Some(_) => Calls::Off,
            // The agent has not said yet what it offers. The settings hold until then.
            None if options.is_empty() && self.product.child_sessions != Some(false) => {
                Calls::Allowed
            }
            None => Calls::Never,
        }
    }

    pub(crate) fn can_call_agents(&self) -> bool {
        self.calls() == Calls::Allowed
    }

    pub(super) fn callable_agents(&self) -> impl Iterator<Item = &AgentInfo> {
        self.product
            .usable_agents()
            .filter(|agent| agent.auth.state != AuthState::Required)
    }

    /// The agents that can take a task, each with what calls it.
    pub(super) fn callees(&self) -> Vec<(&AgentInfo, &str)> {
        let mut agents: Vec<_> = self
            .callable_agents()
            .map(|agent| (agent, agent.name.as_str()))
            .collect();
        let mut seen = std::collections::HashMap::with_capacity(agents.len());
        for i in 0..agents.len() {
            // The user can give two agents the same name. Only their IDs tell those apart.
            if let Some(previous) = seen.insert(plain(agents[i].1), i) {
                agents[previous].1 = &agents[previous].0.id;
                agents[i].1 = &agents[i].0.id;
            }
        }
        agents
    }

    /// The call right before the caret. Most drafts have none, and this looks at every frame.
    pub(super) fn call_before(&self, text: &str, caret: usize) -> Option<Trigger> {
        let before = text.get(..caret)?;
        let near = &before[before.floor_char_boundary(caret.saturating_sub(200))..];
        let behind = &near[near.rfind('@')?..];
        if !behind.contains(' ') || self.calls() != Calls::Allowed {
            return None;
        }
        let names = self.callees().into_iter();
        call(
            text,
            caret,
            names.map(|(agent, name)| (agent.id.as_str(), name)),
        )
    }

    /// The agents whose name has what was typed. Those whose name begins with it come first. The
    /// agent of this conversation is the last of them, since a second session of it is wanted least
    /// often.
    pub(super) fn agent_choices(&self, own: &str, query: &str) -> Vec<Choice> {
        let any = |agent: &AgentInfo, fits: fn(&str, &str) -> bool| {
            let others: &[&str] = match harness_of(&agent.id) {
                "antigravity" => &["agy", "gemini"],
                _ => &[],
            };
            let own = [agent.name.as_str(), agent.id.as_str()];
            let mut names = own.iter().chain(others);
            query.is_empty() || names.any(|name| fits(&plain(name), query))
        };
        let mut agents = self.callees();
        agents.retain(|(agent, _)| any(agent, |name, query| name.contains(query)));
        let begins = |name: &str, query: &str| name.starts_with(query);
        agents.sort_by_key(|(agent, _)| (!any(agent, begins), agent.id == own));
        let choice = |(agent, name): (&AgentInfo, &str)| Choice {
            label: agent.name.clone(),
            detail: agent.auth.account.clone().unwrap_or_default(),
            insert: ["@", name, " "].concat(),
            kind: Entry::Agent(agent.id.clone()),
        };
        agents.into_iter().map(choice).collect()
    }
}
