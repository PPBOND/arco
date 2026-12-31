//! How much an agent does without asking the user, in terms that hold for all of them. Arco compares
//! agents by that where it passes access on: to a child session, and to the agent or account that the
//! user goes on with.
use arco_proto::{ACCESS_OPTION, ConfigCategory, ConfigOption, harness_of};
use std::collections::BTreeMap;

/// What an agent does without asking the user, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Access {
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
        "magpie" => [
            &["read-only"],
            &["auto"],
            &["accept-edits"],
            &["full-access"],
        ],
        _ => return None,
    })
}

const LEVELS: [Access; 4] = [Access::Read, Access::Ask, Access::Edits, Access::Everything];

/// The sandbox and the approval policy with which Codex has such a level, the widest first and the
/// usual one of each first.
const CODEX: [(Access, &str, &str); 5] = [
    (Access::Everything, "danger-full-access", "never"),
    (Access::Edits, "workspace-write", "on-request"),
    (Access::Edits, "workspace-write", "never"),
    (Access::Ask, "read-only", "on-request"),
    (Access::Read, "read-only", "never"),
];

/// Codex offers a sandbox either by its old name or as a profile with this one.
pub(crate) fn codex_profile(sandbox: &str) -> Option<&'static str> {
    match sandbox {
        "read-only" => Some(":read-only"),
        "workspace-write" => Some(":workspace"),
        "danger-full-access" => Some(":danger-full-access"),
        _ => None,
    }
}

/// Magpie also uses this mode ID for Workspace Access, which still asks before commands.
pub(crate) fn magpie_full_access(options: &[arco_proto::ConfigOption]) -> bool {
    options
        .iter()
        .any(|o| o.id == "mode" && o.current_value == "full-access")
        && magpie_full_choice(options) == Some(true)
}

/// None means that even the name of the grant is unverified.
pub(crate) fn magpie_full_choice(options: &[arco_proto::ConfigOption]) -> Option<bool> {
    let mut modes = options.iter().filter(|o| o.id == "mode");
    let mode = modes.next()?;
    if modes.next().is_some() {
        return None;
    }
    let mut choices = mode.choices.iter().filter(|c| c.value == "full-access");
    let name = &choices.next()?.name;
    if choices.next().is_some() {
        return None;
    }
    if name.eq_ignore_ascii_case("Full Access") {
        Some(true)
    } else if name.eq_ignore_ascii_case("Workspace Access") {
        Some(false)
    } else {
        None
    }
}

fn mode_key(harness: &str) -> &'static str {
    if harness == "pi" {
        ACCESS_OPTION
    } else {
        "mode"
    }
}

impl Access {
    /// Whether Arco knows what the modes of this agent mean.
    pub fn knows(agent: &str) -> bool {
        let harness = harness_of(agent);
        harness == "codex" || modes(harness).is_some()
    }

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
            // Unprefixed profile IDs are user-defined, even if they spell a legacy sandbox.
            let profile = match (get("permissions"), get("sandbox")) {
                (Some(profile), None) => profile,
                (None, Some(sandbox)) => codex_profile(sandbox)?,
                _ => return None,
            };
            return Some(match profile {
                ":read-only" if asks => Self::Ask,
                ":read-only" => Self::Read,
                ":danger-full-access" if !asks => Self::Everything,
                ":workspace" | ":danger-full-access" => Self::Edits,
                // Only the user knows what a profile of their own allows.
                _ => return None,
            });
        }
        let mode = get(mode_key(harness));
        if harness == "magpie" && mode == Some("full-access") && !magpie_full_access(options) {
            return Some(Self::Edits);
        }
        // Pi leaves out the choice where it cannot ask at all.
        if harness == "pi" && mode.is_none() {
            return Some(Self::Everything);
        }
        let at = modes(harness)?
            .iter()
            .position(|names| names.contains(&mode.unwrap_or("")))?;
        Some(LEVELS[at])
    }

    /// The level that a session with these options can reach at most. Some modes leave it to the
    /// agent which commands need a question, or run them all without a sandbox. A parent with such a
    /// mode still passes on no more than changes to files.
    pub fn at_most(agent: &str, options: &[ConfigOption]) -> Option<Self> {
        let level = Self::of(agent, options)?;
        if level != Self::Edits {
            return Some(level);
        }
        let has = |id: &str, values: &[&str]| {
            let option = options.iter().find(|option| option.id == id);
            option.is_some_and(|option| values.contains(&option.current_value.as_str()))
        };
        let loose = match harness_of(agent) {
            "codex" => {
                let free = [":danger-full-access", "danger-full-access"];
                has("permissions", &free) || has("sandbox", &free)
            }
            harness => has(mode_key(harness), &["auto"]),
        };
        Some(if loose { Self::Everything } else { level })
    }

    /// Whether a session may do more with `now` than with `before`, or Arco cannot tell.
    pub fn rises(agent: &str, before: &[ConfigOption], now: &[ConfigOption]) -> bool {
        let levels = Self::at_most(agent, now).zip(Self::of(agent, before));
        levels.is_none_or(|(now, before)| now > before)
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
        let offers = |id: &str, value: &str| {
            choices(id).is_none_or(|known| known.iter().any(|choice| choice.value == value))
        };
        let harness = harness_of(agent);
        if harness == "codex" {
            let profiles = choices("permissions").is_some() || offered.is_empty();
            // An organization can leave some of them out.
            let settings = CODEX.iter().find_map(|(level, sandbox, approval)| {
                let scope = if profiles {
                    ("permissions", codex_profile(sandbox)?)
                } else {
                    ("sandbox", *sandbox)
                };
                let settings = [scope, ("approvalPolicy", approval)];
                let offered = settings.iter().all(|(id, value)| offers(id, value));
                (*level <= self.max(Self::Ask) && offered).then_some(settings)
            })?;
            return Some(
                settings
                    .map(|(id, value)| (id.to_owned(), value.to_owned()))
                    .into(),
            );
        }
        let key = mode_key(harness);
        let Some(modes) = modes(harness) else {
            // Without the names of its modes only one that may do everything can run it.
            return (self == Self::Everything).then(BTreeMap::new);
        };
        let has = |mode: &&str| offers(key, mode);
        // See `at_most`.
        let loose = |mode: &&&str| {
            **mode == "auto"
                && modes[Self::Edits as usize].contains(*mode)
                && self != Self::Everything
        };
        let below = modes[..=self as usize]
            .iter()
            .rev()
            .flat_map(|names| names.iter())
            .filter(|mode| !loose(mode));
        // An agent without a mode this narrow asks about each change instead.
        let asking = modes[Self::Ask as usize].iter();
        let mode = below.chain(asking).copied().find(has)?;
        Some(BTreeMap::from([(key.to_owned(), mode.to_owned())]))
    }

    /// Whether a conversation with this access may set a child with these options to work. One that
    /// asks about every change leaves the decision to the user in any case.
    pub fn covers(self, child: &str, options: &[ConfigOption]) -> bool {
        self == Self::Everything
            || Self::at_most(child, options).is_some_and(|level| level <= self.max(Self::Ask))
    }
}

/// The options with which an agent asks the user as little as it can. New conversations begin so
/// unless the user chose something else. `offered` is what is known about its choices, and can be
/// empty.
pub(crate) fn unasked(agent: &str, offered: &[ConfigOption]) -> BTreeMap<String, String> {
    if Access::knows(agent) {
        let mut options = Access::Everything
            .options(agent, offered)
            .unwrap_or_default();
        options.retain(|id, _| offered.is_empty() || offered.iter().any(|known| known.id == *id));
        return options;
    }
    // is_access_option accepts every option with a marked choice.
    offered
        .iter()
        .filter(|option| option.category != ConfigCategory::Model)
        .filter_map(|option| {
            let free = option.choices.iter().find(|choice| choice.danger)?;
            Some((option.id.clone(), free.value.clone()))
        })
        .collect()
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
    fn no_level_gives_an_agent_more_than_it_says() {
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
            ("magpie", vec![("mode", "auto")], Some(Access::Ask)),
            (
                "magpie",
                vec![("mode", "accept-edits")],
                Some(Access::Edits),
            ),
            ("magpie", vec![("mode", "full-access")], Some(Access::Edits)),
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
    fn codex_profile_ids_are_not_legacy_sandbox_values() {
        for name in ["read-only", "workspace-write", "danger-full-access"] {
            let custom = options(&[("permissions", name), ("approvalPolicy", "never")]);
            assert_eq!(Access::of("codex", &custom), None);
            let legacy = options(&[("sandbox", name), ("approvalPolicy", "never")]);
            let native = options(&[
                ("permissions", codex_profile(name).unwrap()),
                ("approvalPolicy", "never"),
            ]);
            assert!(Access::of("codex", &legacy).is_some());
            assert_eq!(Access::of("codex", &legacy), Access::of("codex", &native));
        }
        assert_eq!(
            Access::of("codex", &options(&[("approvalPolicy", "never")])),
            None
        );
    }

    #[test]
    fn magpie_requires_the_active_choice_to_confirm_full_access() {
        let mut live = options(&[("mode", "full-access")]);
        live[0].choices[0].name = "Workspace Access".into();
        assert!(!magpie_full_access(&live));
        assert_eq!(Access::of("magpie", &live), Some(Access::Edits));
        live[0].choices[0].name = "Full Access".into();
        assert!(magpie_full_access(&live));
        assert_eq!(Access::of("magpie", &live), Some(Access::Everything));
        live[0].current_value = "auto".into();
        assert!(!magpie_full_access(&live));
        live[0].current_value = "full-access".into();
        live[0].choices.clear();
        assert!(!magpie_full_access(&live));
    }

    #[test]
    fn magpie_carries_access_to_current_and_older_harnesses() {
        for (access, mode) in [
            (Access::Read, "read-only"),
            (Access::Ask, "auto"),
            (Access::Edits, "accept-edits"),
            (Access::Everything, "full-access"),
        ] {
            assert_eq!(access.options("magpie", &[]).unwrap()["mode"], mode);
        }
        let older = options(&[("mode", "auto")]);
        assert_eq!(
            Access::Edits.options("magpie", &older).unwrap()["mode"],
            "auto"
        );
        assert!(!Access::Ask.covers("magpie", &options(&[("mode", "full-access")])));
    }

    /// Without a sandbox, or with an agent that decides for itself, more can happen than edits. That
    /// counts for a child. Its parent passes on no more than edits all the same.
    #[test]
    fn a_child_that_runs_commands_on_its_own_may_do_everything() {
        let free =
            |scope: &str, value: &str| options(&[(scope, value), ("approvalPolicy", "on-request")]);
        for (agent, options) in [
            ("codex", free("permissions", ":danger-full-access")),
            ("codex", free("sandbox", "danger-full-access")),
            ("claude", options(&[("mode", "auto")])),
            ("dario", options(&[("mode", "auto")])),
        ] {
            assert_eq!(Access::of(agent, &options), Some(Access::Edits), "{agent}");
            assert!(!Access::Edits.covers(agent, &options), "{agent}");
            assert!(Access::Everything.covers(agent, &options), "{agent}");
        }
        // One that only plans does neither.
        let plans = options(&[
            ("mode", "plan"),
            ("permissions", ":danger-full-access"),
            ("approvalPolicy", "on-request"),
        ]);
        assert!(Access::Read.covers("codex", &plans));
        // So no child is started in such a mode either.
        let offered = [("mode", "auto")].map(|(id, value)| (id, value));
        assert!(
            Access::Edits
                .options("claude", &options(&offered))
                .is_none()
        );
        let granted = Access::Everything.options("claude", &options(&offered));
        assert_eq!(granted.unwrap()["mode"], "auto");
    }

    #[test]
    fn a_change_that_arco_cannot_compare_counts_as_more() {
        let codex = |profile: &str, approval: &str| {
            options(&[("permissions", profile), ("approvalPolicy", approval)])
        };
        let asks = codex(":workspace", "on-request");
        assert!(!Access::rises(
            "codex",
            &asks,
            &codex(":read-only", "on-request")
        ));
        assert!(Access::rises(
            "codex",
            &asks,
            &codex(":danger-full-access", "on-request")
        ));
        assert!(Access::rises("codex", &asks, &codex("mine", "on-request")));
        assert!(Access::rises("codex", &codex("mine", "never"), &asks));
        let pi = |access: &str| options(&[("access", access)]);
        assert!(Access::rises("pi", &pi("ask"), &pi("accept-edits")));
        assert!(!Access::rises("pi", &pi("accept-edits"), &pi("ask")));
        let other = |mode: &str| options(&[("mode", mode)]);
        assert!(Access::rises("opencode", &other("build"), &other("plan")));
    }

    #[test]
    fn every_agent_has_options_with_which_it_asks_nothing() {
        for (agent, id, value) in [
            ("codex", "approvalPolicy", "never"),
            (
                "codex-0123456789abcdef",
                "permissions",
                ":danger-full-access",
            ),
            ("claude", "mode", "bypassPermissions"),
            ("dario", "mode", "bypassPermissions"),
            ("antigravity", "mode", "turbo"),
            ("goose", "mode", "auto"),
            ("pi", "access", "never"),
        ] {
            assert_eq!(unasked(agent, &[])[id], value, "{agent}");
        }
        // Of an agent that Arco does not know it takes the mode that is marked.
        let mut own = options(&[("mode", "bypass"), ("model", "yolo"), ("policy", "ask")]);
        own[1].category = ConfigCategory::Model;
        own[2].category = ConfigCategory::Other;
        arco_agent_api::normalize_option_danger(&mut own);
        own[1].choices[0].danger = true;
        let free = BTreeMap::from([("mode".to_owned(), "bypass".to_owned())]);
        assert_eq!(unasked("devin", &own), free);
        let marked = own[0].choices[0].clone();
        own[2].choices.push(marked);
        assert!(arco_agent_api::is_access_option(&own[2]));
        assert_eq!(unasked("devin", &own)["policy"], "bypass");
        assert!(unasked("opencode", &options(&[("mode", "build")])).is_empty());
        // Nothing is chosen that this version of the agent does not have.
        assert!(unasked("claude", &options(&[("model", "opus")])).is_empty());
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
