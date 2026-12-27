//! What a conversation may do without asking goes along when the user moves it to another agent or
//! account. That one gets the same or less. The user wants full access in two cases instead: where
//! another account lacks a profile of their own, and where Arco cannot tell what held before.
use super::{Intent, access};
use crate::access::{Access, codex_profile, unasked};
use arco_agent_api::{AccessRule, Excess, is_access_option};
use arco_proto::{ConfigOption, harness_of};
use std::{collections::BTreeMap, sync::Arc};

/// The options that decide about the access, by their IDs.
type Settings = BTreeMap<String, String>;

const PLAN: &str = "plan";

#[derive(Clone, Default)]
pub(crate) struct Carried {
    /// Who has the conversation now.
    agent: String,
    /// How that is set. `None` if nobody knows.
    options: Option<Vec<ConfigOption>>,
    /// The mode of Dario that the user picked on an older desktop.
    picked: Option<String>,
    /// An older desktop takes only some modes of Goose and Dario without a question.
    older: bool,
}

impl Carried {
    pub fn new(agent: &str, options: Option<Vec<ConfigOption>>) -> Self {
        Self {
            agent: agent.into(),
            options,
            ..Self::default()
        }
    }

    pub fn is_known(&self) -> bool {
        self.options.is_some()
    }

    /// How the client of a switch takes that.
    pub fn for_client(mut self, intent: &Intent) -> Self {
        let target = &intent.target;
        let dario = target.agent_id == "dario";
        self.picked = target.permission_mode.clone().filter(|_| dario);
        self.older = !intent.carry_access;
        self
    }

    /// Whether the conversation still may do the same.
    pub fn is_like(&self, other: &Self) -> bool {
        let access = |carried: &Self| {
            let options = carried.options.as_deref();
            options.map(|options| uniform(&carried.agent, options))
        };
        access(self) == access(other)
    }

    /// `None` if nobody knows the settings, or Arco does not know what they mean.
    fn known_level(&self) -> Option<Access> {
        Access::of(&self.agent, self.options.as_deref()?)
    }

    /// Where Arco cannot tell, the user wants to go on without questions.
    fn level(&self) -> Access {
        self.known_level().unwrap_or(Access::Everything)
    }

    fn plans(&self) -> bool {
        let options = self.options.as_deref().unwrap_or_default();
        value(options, "mode") == Some(PLAN)
    }

    /// The settings with which `agent` does the same, or less if it has nothing like that. `now` is
    /// what it offers and how it is set, and `usual` how it begins a new conversation.
    pub fn settings(&self, agent: &str, now: &[ConfigOption], usual: &[ConfigOption]) -> Settings {
        if let Some(mode) = &self.picked {
            let known = offers(now, "mode", mode);
            return (known.then(|| ("mode".to_owned(), mode.clone())).into_iter()).collect();
        }
        if let Some(same) = self.same_settings(agent, now) {
            return same;
        }
        let known = Access::knows(agent).then(|| self.level().options(agent, now));
        let Some(mut settings) = known.flatten() else {
            return self.usual_settings(agent, now, usual);
        };
        if harness_of(agent) == "codex" {
            let mode = if self.plans() { PLAN } else { "default" };
            settings.insert("mode".into(), mode.into());
        }
        settings.retain(|id, value| now.is_empty() || offers(now, id, value));
        if self.older {
            self.keep_to_known_modes(agent, now, &mut settings);
        }
        settings
    }

    /// Another account of the same program knows the same settings. Where it lacks one, the next
    /// that allows less takes its place. `None` if there is none, or for another program.
    fn same_settings(&self, agent: &str, now: &[ConfigOption]) -> Option<Settings> {
        if harness_of(agent) != harness_of(&self.agent) {
            return None;
        }
        let own = uniform(&self.agent, self.options.as_deref()?);
        let access = || now.iter().filter(|option| is_access_option(option));
        let exact = access().map(|option| {
            let value = own_value(&own, &option.id)?;
            let offered = option.choices.iter().any(|choice| choice.value == value);
            offered.then(|| (option.id.clone(), value))
        });
        if let Some(exact) = exact.collect::<Option<Settings>>()
            && !exact.is_empty()
            && self.fits(agent, &with(now, &exact))
        {
            return Some(exact);
        }
        if harness_of(agent) != "codex" {
            return None;
        }
        // The sandbox and the questions are independent of each other. The sandbox counts more.
        let scope = access().find(|o| matches!(o.id.as_str(), "permissions" | "sandbox"))?;
        let wanted = own_value(&own, &scope.id).or_else(|| own.get("permissions").cloned())?;
        let all = ["danger-full-access", "workspace-write", "read-only"].into_iter();
        let known: Vec<_> = all
            .filter_map(|sandbox| own_value(&sandboxed(sandbox), &scope.id))
            .collect();
        let scopes = match known.iter().position(|scope| *scope == wanted) {
            Some(at) => known[at..].to_vec(),
            // A profile of the user's own. Where it is missing, `fits` takes any sandbox instead,
            // and the widest is the first.
            None => std::iter::once(wanted).chain(known).collect(),
        };
        let approval = own.get("approvalPolicy").map(String::as_str);
        let approvals: Vec<_> = approval
            .into_iter()
            .chain(["on-request", "never"])
            .collect();
        let mode = own.get("mode").map_or("default", String::as_str);
        scopes.iter().find_map(|sandbox| {
            approvals.iter().find_map(|approval| {
                let all = [
                    (scope.id.as_str(), sandbox.as_str()),
                    ("approvalPolicy", *approval),
                    ("mode", mode),
                ];
                let offered = all.iter().filter(|(id, value)| offers(now, id, value));
                let settings: Settings =
                    offered.map(|(id, v)| ((*id).into(), (*v).into())).collect();
                let whole = access().all(|option| settings.contains_key(&option.id));
                (whole && self.fits(agent, &with(now, &settings))).then_some(settings)
            })
        })
    }

    /// Arco does not know what the modes of this agent mean, only which are marked as dangerous. It
    /// takes those if the conversation asks nothing, and else begins as the agent does by itself.
    fn usual_settings(
        &self,
        agent: &str,
        now: &[ConfigOption],
        usual: &[ConfigOption],
    ) -> Settings {
        let free = self.level() == Access::Everything;
        let unasked = if free {
            unasked(agent, now)
        } else {
            Settings::new()
        };
        let choose = |option: &ConfigOption| {
            if self.plans() && offers(now, &option.id, PLAN) {
                return Some((option.id.clone(), PLAN.to_owned()));
            }
            if let Some(value) = unasked.get(&option.id) {
                return Some((option.id.clone(), value.clone()));
            }
            let begins = usual.iter().find(|usual| usual.id == option.id);
            let begins = &begins.unwrap_or(option).current_value;
            let own = option
                .choices
                .iter()
                .find(|choice| choice.value == *begins)?;
            let mut safe = option.choices.iter().filter(|choice| !choice.danger);
            let choice = if own.danger && !free {
                safe.next()?
            } else {
                own
            };
            Some((option.id.clone(), choice.value.clone()))
        };
        let access = now.iter().filter(|option| is_access_option(option));
        access.filter_map(choose).collect()
    }

    /// An older desktop asks about any other mode of these two, and then has no way to agree.
    fn keep_to_known_modes(&self, agent: &str, now: &[ConfigOption], settings: &mut Settings) {
        let (known, instead) = match harness_of(agent) {
            "goose" => (["auto", "approve"], "approve"),
            "dario" => (["default", PLAN], "default"),
            _ => return,
        };
        if let Some(mode) = settings.get_mut("mode")
            && !known.contains(&mode.as_str())
            && offers(now, "mode", instead)
        {
            *mode = instead.into();
        }
    }

    /// Whether `agent` does no more without asking than the conversation may, if it is set like this.
    fn fits(&self, agent: &str, now: &[ConfigOption]) -> bool {
        if self.picked.is_some() && self.picked.as_deref() == value(now, "mode") {
            return true;
        }
        if harness_of(agent) == harness_of(&self.agent)
            && let Some(own) = &self.options
        {
            let (mut own, set) = (uniform(&self.agent, own), uniform(agent, now));
            // The user wants full access where another account does not know their own profile.
            // The questions and the plan stay as they are.
            if let Some(profile) = own.get_mut("permissions")
                && own_profile(profile)
                && !offers(now, "permissions", profile)
                && let Some(other) = set.get("permissions")
            {
                profile.clone_from(other);
            }
            if is_same_or_less(&own, &set) {
                return true;
            }
            // New controls cannot turn an existing, still available choice into unknown access.
            let can_keep = !own.is_empty()
                && own
                    .iter()
                    .all(|(id, before)| set.get(id) == Some(before) || offers(now, id, before));
            if can_keep && self.known_level().is_none() {
                return false;
            }
        }
        let level = self.level();
        if let Some(most) = Access::at_most(agent, now) {
            return most <= level.max(Access::Ask);
        }
        // Arco does not know what these modes mean. A new agent begins as usual, unless that is
        // marked as dangerous. One that has the conversation already must not change at all.
        let risky = |option: &ConfigOption| {
            let mut choices = option.choices.iter();
            is_access_option(option)
                && choices.any(|choice| choice.danger && choice.value == option.current_value)
        };
        let begins = agent != self.agent && !Access::knows(agent);
        level == Access::Everything || begins && !now.iter().any(risky)
    }

    /// What lets `agent` do more than the conversation may, and what to set instead.
    pub fn excess(
        &self,
        agent: &str,
        now: &[ConfigOption],
        usual: &[ConfigOption],
    ) -> Option<Excess> {
        if self.fits(agent, now) {
            return None;
        }
        let settings = self.settings(agent, now, usual);
        let wide = now.iter().filter(|option| {
            is_access_option(option) && settings.get(&option.id) != Some(&option.current_value)
        });
        let named: Vec<_> = wide.map(named).collect();
        let what = if named.is_empty() {
            "it cannot be told to ask".into()
        } else {
            named.join(", ")
        };
        let change = settings
            .into_iter()
            .filter(|(id, wanted)| offers(now, id, wanted) && value(now, id) != Some(wanted));
        Some(Excess {
            what,
            change: change.collect(),
        })
    }

    /// The same as a rule for the moment before a message is written.
    pub fn rule(self, agent: String, usual: Vec<ConfigOption>) -> AccessRule {
        Arc::new(move |now| self.excess(&agent, now, &usual))
    }

    /// What a preview says about the destination. Older desktops send at once only where every line
    /// says that it is inherited.
    pub fn labels(&self, agent: &str, now: &[ConfigOption], usual: &[ConfigOption]) -> Vec<String> {
        let settings = self.settings(agent, now, usual);
        let mut labels = access(&with(now, &settings));
        if labels.is_empty() {
            // Nobody knows yet what it offers, or it has no such options at all.
            labels.extend(settings.iter().map(|(id, value)| format!("{id}={value}")));
            if labels.is_empty() {
                labels.push("default".into());
            }
        }
        let origin = if self.picked.is_some() {
            "selected"
        } else {
            "inherited"
        };
        let label = |label: String| format!("Target {origin} · {label}");
        labels.into_iter().map(label).collect()
    }
}

fn value<'a>(options: &'a [ConfigOption], id: &str) -> Option<&'a str> {
    let option = options.iter().find(|option| option.id == id)?;
    Some(option.current_value.as_str()).filter(|value| !value.is_empty())
}

fn offers(options: &[ConfigOption], id: &str, value: &str) -> bool {
    let mut options = options.iter().filter(|option| option.id == id);
    options.any(|option| option.choices.iter().any(|choice| choice.value == value))
}

/// These options as they are with other settings.
fn with(options: &[ConfigOption], settings: &Settings) -> Vec<ConfigOption> {
    let mut options = options.to_vec();
    for option in &mut options {
        if let Some(value) = settings.get(&option.id) {
            option.current_value.clone_from(value);
        }
    }
    options
}

/// How the access of an agent is set, in one spelling. Codex names a sandbox or the profile that
/// stands for it, and works by itself unless it plans.
fn uniform(agent: &str, options: &[ConfigOption]) -> Settings {
    let access = options.iter().filter(|option| is_access_option(option));
    let known = access.filter(|option| !option.current_value.is_empty());
    let mut settings: Settings = known
        .map(|option| (option.id.clone(), option.current_value.clone()))
        .collect();
    if harness_of(agent) == "codex" {
        if let Some(sandbox) = settings.remove("sandbox") {
            let profile = codex_profile(&sandbox).map_or(sandbox, str::to_owned);
            settings.entry("permissions".into()).or_insert(profile);
        }
        settings.retain(|id, value| id != "mode" || value != "default");
    }
    settings
}

/// Whether the user made this profile. The names of those that Codex brings begin with a colon.
fn own_profile(profile: &str) -> bool {
    !profile.starts_with(':')
}

fn sandboxed(sandbox: &str) -> Settings {
    let profile = codex_profile(sandbox).unwrap_or_default();
    [("permissions".into(), profile.into())].into()
}

/// What `settings` say about an option, in the words of an agent that has it.
fn own_value(settings: &Settings, id: &str) -> Option<String> {
    if id == "sandbox" {
        let profile = settings.get("permissions")?;
        let known = ["read-only", "workspace-write", "danger-full-access"];
        let sandbox = known
            .into_iter()
            .find(|s| codex_profile(s) == Some(profile))?;
        return Some(sandbox.into());
    }
    // The only setting that is left out where it says nothing special.
    let missing =
        || (id == "mode" && settings.contains_key("permissions")).then(|| "default".into());
    settings.get(id).cloned().or_else(missing)
}

/// Whether two sets of settings of the same program are equal, apart from more questions and plans.
fn is_same_or_less(own: &Settings, now: &Settings) -> bool {
    let ids = own.keys().chain(now.keys());
    ids.into_iter().all(|id| {
        let (own, now) = (own.get(id), now.get(id));
        own == now
            || match id.as_str() {
                "approvalPolicy" => now.is_some_and(|policy| policy != "never"),
                "mode" => now.is_some_and(|mode| mode == PLAN),
                _ => false,
            }
    })
}

/// How the user knows a setting.
fn named(option: &ConfigOption) -> String {
    let mut choices = option.choices.iter();
    let choice = choices.find(|choice| choice.value == option.current_value);
    let value = choice.map_or(option.current_value.as_str(), |choice| &choice.name);
    format!("{}: {value}", option.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRANULAR: &str = r#"{"granular":{"rules":true}}"#;
    const PROFILES: [&str; 3] = [":read-only", ":workspace", ":danger-full-access"];
    /// Another account of Codex.
    const OTHER: &str = "codex-0123456789abcdef";

    fn option(id: &str, current: &str, choices: &[&str]) -> ConfigOption {
        let choices: Vec<_> = choices
            .iter()
            .map(|value| serde_json::json!({"value": value, "name": value}))
            .collect();
        let mut option = [serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "category": "mode", "currentValue": current, "choices": choices
        }))
        .unwrap()];
        arco_agent_api::normalize_option_danger(&mut option);
        let [option] = option;
        option
    }

    fn codex(mode: &str, profile: &str, approval: &str) -> Vec<ConfigOption> {
        vec![
            option("mode", mode, &["default", PLAN]),
            option("permissions", profile, &PROFILES),
            option("approvalPolicy", approval, &["on-request", "never"]),
        ]
    }

    /// Every agent whose modes Arco knows, with all of them.
    const AGENTS: [(&str, &str, &[&str]); 5] = [
        (
            "claude",
            "mode",
            &[
                PLAN,
                "default",
                "manual",
                "dontAsk",
                "acceptEdits",
                "auto",
                "bypassPermissions",
            ],
        ),
        (
            "dario",
            "mode",
            &[PLAN, "default", "acceptEdits", "auto", "bypassPermissions"],
        ),
        (
            "antigravity",
            "mode",
            &[PLAN, "default", "accept-edits", "auto", "turbo"],
        ),
        (
            "goose",
            "mode",
            &["chat", "approve", "smart_approve", "auto"],
        ),
        ("pi", "access", &["ask", "accept-edits", "never"]),
    ];

    /// All ways to set the agents that Arco knows.
    fn all() -> Vec<(&'static str, Vec<ConfigOption>)> {
        let mut all = Vec::new();
        for mode in ["default", PLAN] {
            for profile in PROFILES.into_iter().chain(["mine"]) {
                for approval in ["on-request", "never", GRANULAR] {
                    all.push(("codex", codex(mode, profile, approval)));
                }
            }
        }
        for (agent, id, choices) in AGENTS {
            for current in choices {
                all.push((agent, vec![option(id, current, choices)]));
            }
        }
        all
    }

    /// What an agent offers, also where an organization or a version leaves some of it out.
    fn offers_of(options: &[ConfigOption]) -> Vec<Vec<ConfigOption>> {
        let mut offers = vec![options.to_vec()];
        for (at, option) in options.iter().enumerate() {
            for gone in &option.choices {
                let mut less = options.to_vec();
                less[at].choices.retain(|choice| choice.value != gone.value);
                offers.push(less);
            }
        }
        offers
    }

    fn after(
        from: &str,
        own: &[ConfigOption],
        to: &str,
        now: &[ConfigOption],
    ) -> Vec<ConfigOption> {
        let carried = Carried::new(from, Some(own.to_vec()));
        let settings = carried.settings(to, now, now);
        for (id, value) in &settings {
            assert!(offers(now, id, value), "{from} to {to}: {id}={value}");
        }
        with(now, &settings)
    }

    #[test]
    fn no_agent_may_do_more_than_the_one_before_it() {
        let mut pairs = 0;
        for (from, own) in all() {
            let level = Access::of(from, &own).unwrap_or(Access::Everything);
            // They begin with everything, so whatever is left out here shows.
            let mut targets: Vec<_> = AGENTS
                .iter()
                .map(|(agent, id, choices)| {
                    (*agent, vec![option(id, choices.last().unwrap(), choices)])
                })
                .collect();
            targets.push(("codex", codex("default", ":danger-full-access", "never")));
            for (to, options) in targets.into_iter().filter(|(to, _)| *to != from) {
                for now in offers_of(&options) {
                    let set = after(from, &own, to, &now);
                    let most = Access::at_most(to, &set);
                    let limit = level.max(Access::Ask);
                    let carried = Carried::new(from, Some(own.clone()));
                    let can_ask = Access::Ask.options(to, &now).is_some();
                    assert!(
                        most.is_some_and(|most| most <= limit) || !can_ask,
                        "{from} {own:?} to {to} {set:?}"
                    );
                    // The last look agrees with that.
                    let wider = carried.excess(to, &set, &now).is_some();
                    assert_eq!(wider, most.is_none_or(|most| most > limit), "{from} {to}");
                }
                if level == Access::Everything {
                    let set = after(from, &own, to, &options);
                    assert_eq!(Access::of(to, &set), Some(level), "{from} to {to}");
                }
                pairs += 1;
            }
        }
        assert_eq!(pairs, 24 * 5 + (7 + 5 + 5 + 4 + 3) * 5);
    }

    #[test]
    fn another_agent_gets_the_nearest_mode() {
        for (from, own, to, expected) in [
            (
                "codex",
                codex("default", ":workspace", "on-request"),
                "claude",
                "acceptEdits",
            ),
            (
                "codex",
                codex("default", ":read-only", "on-request"),
                "claude",
                "default",
            ),
            (
                "codex",
                codex(PLAN, ":danger-full-access", "never"),
                "antigravity",
                PLAN,
            ),
            (
                "codex",
                codex(PLAN, ":danger-full-access", "never"),
                "pi",
                "ask",
            ),
            (
                "codex",
                codex("default", ":workspace", "never"),
                "goose",
                "approve",
            ),
            (
                "codex",
                codex("default", "mine", "never"),
                "claude",
                "bypassPermissions",
            ),
        ] {
            let (_, id, choices) = AGENTS.into_iter().find(|agent| agent.0 == to).unwrap();
            let set = after(from, &own, to, &[option(id, choices[0], choices)]);
            assert_eq!(value(&set, id), Some(expected), "{from} {own:?} to {to}");
        }
        for (mode, expected) in [
            (PLAN, [PLAN, ":read-only", "on-request"]),
            ("default", ["default", ":read-only", "on-request"]),
            ("acceptEdits", ["default", ":workspace", "on-request"]),
            (
                "bypassPermissions",
                ["default", ":danger-full-access", "never"],
            ),
        ] {
            let own = [option("mode", mode, &[mode])];
            let set = after("claude", &own, "codex", &codex("default", "", ""));
            let ids = ["mode", "permissions", "approvalPolicy"];
            assert_eq!(ids.map(|id| value(&set, id).unwrap()), expected, "{mode}");
        }
    }

    #[test]
    fn another_account_gets_the_same_settings() {
        // Only these can have several.
        let several = ["codex", "claude", "antigravity"];
        for (from, own) in all().into_iter().filter(|(from, _)| several.contains(from)) {
            let other = format!("{from}-0123456789abcdef");
            let mut now = own.clone();
            for option in &mut now {
                // Settings of their own can be known there as well.
                if !option
                    .choices
                    .iter()
                    .any(|c| c.value == option.current_value)
                {
                    let mut choice = option.choices[0].clone();
                    choice.value.clone_from(&option.current_value);
                    option.choices.push(choice);
                }
                option.current_value.clear();
            }
            assert_eq!(
                uniform(&other, &after(from, &own, &other, &now)),
                uniform(from, &own)
            );
        }
    }

    #[test]
    fn a_setting_that_the_other_account_lacks_gives_way_to_a_narrower_one() {
        let set = |own: &[ConfigOption], now: &[ConfigOption]| {
            let set = after("codex", own, OTHER, now);
            let carried = Carried::new("codex", Some(own.to_vec()));
            assert!(carried.fits(OTHER, &set), "{own:?} {set:?}");
            ["permissions", "approvalPolicy"].map(|id| value(&set, id).unwrap_or("").to_owned())
        };
        let full = codex("default", ":danger-full-access", "never");
        // The user asked for full access where the other account lacks a profile of their own. How
        // much is asked stays the same.
        for approval in ["never", "on-request"] {
            let mine = codex("default", "mine", approval);
            let begins = codex("default", ":read-only", "on-request");
            assert_eq!(set(&mine, &begins), [":danger-full-access", approval]);
        }
        let mine = codex("default", "mine", "on-request");
        let carried = Carried::new("codex", Some(mine.clone()));
        assert!(
            carried.excess(OTHER, &full, &full).is_some(),
            "it never asks"
        );
        let mut same = full.clone();
        same[1]
            .choices
            .push(option("", "", &["mine"]).choices.remove(0));
        assert_eq!(set(&mine, &same), ["mine", "on-request"]);
        assert_eq!(
            set(&codex("default", "mine", GRANULAR), &same),
            ["mine", "on-request"]
        );
        let granular = codex("default", ":danger-full-access", GRANULAR);
        assert_eq!(set(&granular, &full), [":danger-full-access", "on-request"]);
        // An organization can forbid full access, or to go without questions.
        let mut managed = codex("default", ":read-only", "on-request");
        managed[1].choices.pop();
        assert_eq!(set(&full, &managed), [":workspace", "never"]);
        let mine = codex("default", "mine", "never");
        assert_eq!(set(&mine, &managed), [":workspace", "never"]);
        managed[2].choices.pop();
        assert_eq!(set(&full, &managed), [":workspace", "on-request"]);
        // Without the switch for plans the other one only reads.
        let plans = codex(PLAN, ":danger-full-access", "never");
        assert_eq!(set(&plans, &full[1..])[0], ":read-only");
        for (own, expected) in [("auto", "acceptEdits"), ("dontAsk", "default")] {
            let now = [option(
                "mode",
                "bypassPermissions",
                &["default", "acceptEdits", "bypassPermissions"],
            )];
            let own = [option("mode", own, &[own])];
            let set = after("claude", &own, "claude-0123456789abcdef", &now);
            assert_eq!(value(&set, "mode"), Some(expected));
        }
    }

    /// Codex names a sandbox, or the profile that stands for it.
    #[test]
    fn a_sandbox_and_its_profile_are_the_same() {
        let sandboxes = ["read-only", "workspace-write", "danger-full-access"];
        for (sandbox, profile) in sandboxes.into_iter().zip(PROFILES) {
            for approval in ["on-request", "never"] {
                let old = [
                    option("sandbox", sandbox, &sandboxes),
                    option("approvalPolicy", approval, &["on-request", "never"]),
                ];
                let new = codex("default", profile, approval);
                let set = after("codex", &old, OTHER, &codex("default", "", ""));
                assert_eq!(value(&set, "permissions"), Some(profile));
                assert_eq!(value(&set, "approvalPolicy"), Some(approval));
                let mut unset = old.clone();
                unset[0].current_value.clear();
                let set = after("codex", &new, OTHER, &unset);
                assert_eq!(value(&set, "sandbox"), Some(sandbox));
                assert_eq!(value(&set, "approvalPolicy"), Some(approval));
            }
        }
    }

    #[test]
    fn an_agent_with_unknown_modes_begins_as_usual_unless_nothing_was_asked() {
        let modes = |current: &str| {
            let mut mode = option("mode", current, &["build", PLAN, "yolo"]);
            mode.choices[2].danger = true;
            vec![mode]
        };
        let full = codex("default", ":danger-full-access", "never");
        let edits = codex("default", ":workspace", "on-request");
        let plans = codex(PLAN, ":workspace", "on-request");
        for (own, now, usual, expected) in [
            (&edits, "build", "build", "build"),
            // Not what it was set to when the user was there last.
            (&edits, "yolo", "build", "build"),
            (&edits, "yolo", "yolo", "build"),
            (&full, "build", "yolo", "yolo"),
            (&full, "build", "build", "yolo"),
            (&plans, "build", "build", PLAN),
        ] {
            let carried = Carried::new("codex", Some(own.clone()));
            let (now, usual) = (modes(now), modes(usual));
            let settings = carried.settings("opencode", &now, &usual);
            assert_eq!(settings["mode"], expected);
            let set = with(&now, &settings);
            assert!(carried.excess("opencode", &set, &usual).is_none());
        }
        let excess =
            Carried::new("codex", Some(edits)).excess("opencode", &modes("yolo"), &modes("build"));
        let excess = excess.unwrap();
        assert_eq!(excess.what, "mode: yolo");
        assert_eq!(excess.change, [("mode".to_owned(), "build".to_owned())]);
        // One without any modes has nothing to set.
        let carried = Carried::new("codex", Some(full));
        assert_eq!(
            carried.labels("opencode", &[], &[]),
            ["Target inherited · default"]
        );
    }

    /// The user asked for full access where nobody can find out what the conversation may do.
    #[test]
    fn access_that_nobody_can_find_out_becomes_full_access() {
        let full = codex("default", ":danger-full-access", "never");
        for from in ["codex", "claude", "pi"] {
            let carried = Carried::new(from, None);
            let set = carried.settings(OTHER, &codex("default", "", ""), &[]);
            assert_eq!(set["permissions"], ":danger-full-access", "{from}");
            assert_eq!(set["approvalPolicy"], "never", "{from}");
            assert!(carried.excess(OTHER, &full, &full).is_none(), "{from}");
        }
    }

    /// The same holds for settings that Arco has but does not understand, and for an agent whose
    /// settings it never understands.
    #[test]
    fn access_that_arco_does_not_understand_becomes_full_access() {
        let full = codex("default", ":danger-full-access", "never");
        for (from, options) in [
            ("opencode", None),
            ("opencode", Some(vec![option("mode", "build", &["build"])])),
            ("claude", Some(vec![option("mode", "new", &["new"])])),
        ] {
            let carried = Carried::new(from, options);
            let set = carried.settings(OTHER, &codex("default", "", ""), &[]);
            assert_eq!(set["permissions"], ":danger-full-access", "{from}");
            assert_eq!(set["approvalPolicy"], "never", "{from}");
            assert!(carried.excess(OTHER, &full, &full).is_none(), "{from}");
        }
        // Another model of the same agent keeps what the user chose, whatever it means.
        let modes = |current: &str| vec![option("mode", current, &["build", "yolo"])];
        let carried = Carried::new("opencode", Some(modes("build")));
        let excess = carried.excess("opencode", &modes("yolo"), &modes("yolo"));
        let kept = [("mode".to_owned(), "build".to_owned())];
        assert_eq!(excess.unwrap().change, kept);
        let mut added = modes("build");
        added.push(option("approvalPolicy", "never", &["never"]));
        assert!(
            carried
                .excess("opencode", &added, &modes("build"))
                .is_some()
        );
        // One that has no such mode any more goes on without questions, and is not refused.
        let carried = Carried::new("claude", Some(vec![option("mode", "new", &["new"])]));
        let now = [option("mode", "default", &["default", "bypassPermissions"])];
        let set = with(
            &now,
            &carried.settings("claude-0123456789abcdef", &now, &now),
        );
        assert_eq!(value(&set, "mode"), Some("bypassPermissions"));
        assert!(
            carried
                .excess("claude-0123456789abcdef", &set, &now)
                .is_none()
        );
    }

    /// Pi asks with the help of an extension. Without that it runs everything.
    #[test]
    fn an_agent_that_cannot_ask_is_refused() {
        let carried = Carried::new(
            "claude",
            Some(vec![option("mode", "default", &["default"])]),
        );
        for now in [vec![option("access", "never", &["never"])], vec![]] {
            let excess = carried.excess("pi", &now, &now).unwrap();
            assert!(excess.change.is_empty());
            assert!(!excess.what.is_empty());
        }
    }
}
