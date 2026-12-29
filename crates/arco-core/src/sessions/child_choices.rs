//! What a child session runs on: an agent, its model and its reasoning effort. The user speaks of
//! them by the names that Arco shows, and the agents know them by others.
use super::child_access::effort_key;
use super::{
    Arc, BTreeMap, ConfigCategory, ConfigChoice, ConfigOption, Core, Duration, Result, Session,
    ThreadSummary, bad_request, internal,
};
use crate::access::{Access, unasked};
use arco_proto::{harness_of, rpc::AgentOptionsParams};
use serde_json::{Value, json};

/// The options of one agent, once for every project and model that Arco has seen it with.
pub(super) type Catalogue = Vec<ConfigOption>;

/// Models carry the name of their maker, and the user leaves it out.
const MAKERS: [&str; 3] = ["claude", "gemini", "gpt"];

/// What people call a level of reasoning, besides the names that agents give it.
const LEVELS: [(&str, &[&str]); 6] = [
    ("minimal", &["minimum", "min"]),
    ("low", &["低"]),
    ("medium", &["med", "mid", "middle", "normal", "中", "中等"]),
    ("high", &["高"]),
    ("xhigh", &["extra", "extrahigh", "veryhigh", "超高", "极高"]),
    ("max", &["maximum", "highest", "最高", "最大"]),
];

/// How the options are called that set how fast an agent answers.
pub(super) const SPEEDS: [&str; 2] = ["speed", "serviceTier"];

/// How long to wait for an agent that has not told Arco its options yet.
const LOADING: Duration = Duration::from_secs(20);

/// The words of a name in no order. "GPT-6.3-Astra", "gpt-6.3-astra" and "astra 6.3" have the same.
fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut before = None;
    for c in name.chars().flat_map(char::to_lowercase) {
        let kind = c.is_alphanumeric().then(|| c.is_ascii_digit());
        match words.last_mut() {
            Some(word) if kind.is_some() && kind == before => word.push(c),
            _ if kind.is_some() => words.push(c.into()),
            _ => {}
        }
        before = kind;
    }
    let maker = |word: &String| MAKERS.contains(&word.as_str());
    if !words.iter().all(maker) {
        words.retain(|word| !maker(word));
    }
    words.sort_unstable();
    words
}

/// Whether a name has all of these words.
fn has(name: &[String], wanted: &[String]) -> bool {
    let mut rest = name.to_vec();
    wanted.iter().all(|word| {
        let at = rest.iter().position(|other| other == word);
        at.map(|at| rest.swap_remove(at)).is_some()
    })
}

enum Pick<'a> {
    One(&'a str),
    Several(Vec<&'a ConfigChoice>),
    Unknown,
}

/// The model that a name means: the one that is called so, or else the only one with its words.
fn pick_model<'a>(wanted: &str, offered: &[&'a ConfigChoice]) -> Pick<'a> {
    if let Some(choice) = offered.iter().find(|choice| choice.value == wanted) {
        return Pick::One(&choice.value);
    }
    let asked = words(wanted);
    if asked.is_empty() {
        return Pick::Unknown;
    }
    let same = |name: &[String]| name == asked;
    let within = |name: &[String]| has(name, &asked);
    for fits in [&same as &dyn Fn(&[String]) -> bool, &within] {
        let found: Vec<_> = offered
            .iter()
            .copied()
            .filter(|choice| {
                // Claude Code tells the version only there: "Opus 5.5 · Most capable".
                let about = choice.description.as_deref().unwrap_or_default();
                let about = about.split(" · ").next().unwrap_or_default();
                [choice.value.as_str(), &choice.name, about]
                    .iter()
                    .any(|name| fits(&words(name)))
            })
            .collect();
        match found.as_slice() {
            [] => {}
            [one] => return Pick::One(&one.value),
            _ => return Pick::Several(found),
        }
    }
    Pick::Unknown
}

/// The level of reasoning that a name means.
fn pick_level<'a>(wanted: &str, offered: &[&'a ConfigChoice]) -> Option<&'a str> {
    let plain = |name: &str| -> String {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let level = |name: &str| {
        let name = plain(name);
        let known = LEVELS
            .iter()
            .find(|(_, others)| others.contains(&name.as_str()));
        known.map_or(name, |(level, _)| (*level).to_owned())
    };
    let by = |same: &dyn Fn(&str) -> bool| {
        let choice = offered
            .iter()
            .find(|choice| same(&choice.value) || same(&choice.name));
        choice.map(|choice| choice.value.as_str())
    };
    by(&|name| name == wanted)
        .or_else(|| by(&|name| plain(name) == plain(wanted)))
        .or_else(|| by(&|name| level(name) == level(wanted)))
}

/// Whether an agent can run a model that it does not list, if this is the ID of one. It refuses what
/// it does not know. Others would run their usual model instead and say nothing.
fn may_know(agent: &str, name: &str) -> bool {
    matches!(harness_of(agent), "claude" | "codex" | "pi")
        && name.contains(|c: char| c.is_ascii_digit())
        && !name.contains(char::is_whitespace)
}

fn shown(choice: &ConfigChoice) -> String {
    if choice.name.eq_ignore_ascii_case(&choice.value) {
        choice.value.clone()
    } else {
        format!("{} ({})", choice.value, choice.name)
    }
}

fn list<'a>(choices: impl IntoIterator<Item = &'a ConfigChoice>) -> String {
    let names: Vec<_> = choices.into_iter().take(40).map(shown).collect();
    names.join(", ")
}

fn option(options: &[ConfigOption], category: ConfigCategory) -> Option<&ConfigOption> {
    options.iter().find(|option| option.category == category)
}

/// Every model that an agent offers, once.
fn models(catalogues: &[Catalogue]) -> Vec<&ConfigChoice> {
    let mut models: Vec<&ConfigChoice> = Vec::new();
    for option in catalogues
        .iter()
        .filter_map(|options| option(options, ConfigCategory::Model))
    {
        for choice in &option.choices {
            if !models.iter().any(|known| known.value == choice.value) {
                models.push(choice);
            }
        }
    }
    models
}

/// The options as they are with this model.
pub(super) fn with_model<'a>(
    catalogues: &'a [Catalogue],
    model: Option<&str>,
) -> Option<&'a Catalogue> {
    let model = model?;
    catalogues.iter().find(|options| {
        let current = option(options, ConfigCategory::Model);
        current.is_some_and(|option| option.current_value == model)
    })
}

/// The levels of reasoning of a model. The inner `None` says that it has none to choose from, and
/// the outer one that Arco has not seen this model at work.
fn levels<'a>(
    catalogues: &'a [Catalogue],
    model: Option<&str>,
) -> Option<Option<&'a ConfigOption>> {
    let options = with_model(catalogues, model)?;
    Some(option(options, ConfigCategory::ThoughtLevel))
}

/// The AGY command line combines model and effort. ACP exposes separate options.
fn agy_model(model: &str) -> Option<(&str, &str)> {
    model.rsplit_once('-').filter(|(_, level)| {
        model.starts_with("gemini-") && matches!(*level, "low" | "medium" | "high" | "xhigh")
    })
}

/// The model that a call names, as its agent calls it, and the effort if the name holds one as well.
fn named_model(
    agent: &str,
    offered: &[&ConfigChoice],
    name: String,
) -> Result<(String, Option<String>)> {
    match pick_model(&name, offered) {
        Pick::One(value) => return Ok((value.to_owned(), None)),
        Pick::Several(fitting) => {
            return Err(bad_request(format!(
                "\"{name}\" fits several models of {agent}: {}. Use the ID of one of them",
                list(fitting)
            )));
        }
        Pick::Unknown => {}
    }
    if harness_of(agent) == "antigravity"
        && let Some((base, level)) = agy_model(&name)
        && (offered.is_empty() || offered.iter().any(|choice| choice.value == base))
    {
        return Ok((base.to_owned(), Some(level.to_owned())));
    }
    if offered.is_empty() || may_know(agent, &name) {
        return Ok((name, None));
    }
    Err(bad_request(format!(
        "{agent} has no model called \"{name}\". It offers {}",
        list(offered.iter().copied())
    )))
}

/// Turns the names that a call used for a model and an effort into those of the agent. What fits
/// nothing is an error that says what there is. `usual` is the user's model for this agent.
pub(super) fn native(
    agent: &str,
    catalogues: &[Catalogue],
    model: Option<String>,
    mut effort: Option<String>,
    usual: Option<String>,
) -> Result<(Option<String>, Option<String>)> {
    let model = match model {
        None => usual,
        Some(name) => {
            let (model, level) = named_model(agent, &models(catalogues), name)?;
            if let Some(level) = level {
                let known = levels(catalogues, Some(&model)).flatten();
                let choices: Vec<_> = known.iter().flat_map(|option| &option.choices).collect();
                let same =
                    |other: &String| *other == level || pick_level(other, &choices) == Some(&level);
                if effort.as_ref().is_some_and(|other| !same(other)) {
                    return Err(bad_request("Conflicting AGY reasoning efforts"));
                }
                effort = Some(level);
            }
            Some(model)
        }
    };
    let Some(name) = effort else {
        return Ok((model, None));
    };
    let of = model
        .as_deref()
        .map_or_else(|| agent.to_owned(), |model| format!("{model} of {agent}"));
    let level = match levels(catalogues, model.as_deref()) {
        Some(Some(option)) => {
            let choices: Vec<_> = option.choices.iter().collect();
            pick_level(&name, &choices).ok_or_else(|| {
                bad_request(format!(
                    "{of} has no reasoning effort called \"{name}\". It offers {}",
                    list(&option.choices)
                ))
            })?
        }
        Some(None) => {
            return Err(bad_request(format!(
                "{of} has no reasoning efforts to choose from. Leave effort out"
            )));
        }
        // Other models of this agent tell at least what it calls the levels.
        None => {
            let choices: Vec<_> = catalogues
                .iter()
                .filter_map(|options| option(options, ConfigCategory::ThoughtLevel))
                .flat_map(|option| &option.choices)
                .collect();
            pick_level(&name, &choices).unwrap_or(&name)
        }
    };
    let level = level.to_owned();
    Ok((model, Some(level)))
}

fn text(value: &Value) -> Option<String> {
    let value = value.as_str().filter(|value| !value.is_empty())?;
    Some(value.to_owned())
}

/// The model that the user chose for this agent last.
pub(super) fn usual_model(preferences: &Value, agent: &str) -> Option<String> {
    let saved = &preferences["agentOptions"][agent];
    text(&saved["model"]).or_else(|| text(&saved["options"]["model"]))
}

/// The options with which an agent runs a child: the model and effort that `native` gave, what the
/// user usually takes besides, and no more access than the parent has.
pub(super) fn child_options(
    target: &str,
    (model, effort): (Option<String>, Option<String>),
    access: Access,
    catalogues: &[Catalogue],
    preferences: &Value,
) -> Result<BTreeMap<String, String>> {
    let saved = &preferences["agentOptions"][target];
    let offered = with_model(catalogues, model.as_deref()).or(catalogues.last());
    let offered = offered.map(Vec::as_slice).unwrap_or_default();
    let free = access == Access::Everything;
    let options = if free {
        Some(unasked(target, offered))
    } else {
        access.options(target, offered)
    };
    let mut options = options.ok_or_else(|| {
        bad_request(format!(
            "Arco cannot keep {target} to what this conversation may do. Start it from a conversation with full access"
        ))
    })?;
    let key = effort_key(target, offered);
    let effort = effort.or_else(|| text(&saved["byModel"][model.as_ref()?][&key]));
    options.extend(model.map(|model| ("model".into(), model)));
    options.extend(effort.map(|effort| (key, effort)));
    Ok(options)
}

/// Says what a child runs with in place of something that its call chose. An agent can drop a choice
/// without a word.
pub(super) fn dropped(chosen: &BTreeMap<String, String>, runs: &[ConfigOption]) -> Option<String> {
    if runs.is_empty() {
        return None;
    }
    let told = chosen.iter().filter_map(|(id, value)| {
        let what = if id == "model" { "model" } else { "effort" };
        let Some(option) = runs.iter().find(|option| option.id == *id) else {
            return Some(format!(
                "Its agent did not take the {what} {value}: there is none to choose here."
            ));
        };
        let current = &option.current_value;
        (!current.is_empty() && current != value).then(|| {
            format!(
                "Its agent did not take the {what} {value}, so it runs with {current}. It offers {}.",
                list(&option.choices)
            )
        })
    });
    let told: Vec<_> = told.collect();
    (!told.is_empty()).then(|| told.join(" "))
}

/// What an agent offers in place of a choice that it refused. It often says only that it did not
/// apply one, and these names let the parent correct itself.
pub(super) fn instead(
    agent: &str,
    catalogues: &[Catalogue],
    options: &BTreeMap<String, String>,
) -> Option<String> {
    let offered = models(catalogues);
    let model = options.get("model");
    if let Some(model) = model
        && !offered.is_empty()
        && !offered.iter().any(|choice| choice.value == *model)
    {
        return Some(format!("{agent} offers {}", list(offered)));
    }
    let efforts = levels(catalogues, model.map(String::as_str))??;
    let effort = options.get(&efforts.id)?;
    let known = efforts.choices.iter().any(|choice| choice.value == *effort);
    (!known && !efforts.choices.is_empty())
        .then(|| format!("{agent} offers the efforts {}", list(&efforts.choices)))
}

impl Core {
    /// What an agent offers, as far as Arco has seen it, and else as it says now.
    pub(super) async fn child_catalogues(
        &self,
        agent: &str,
        own: Option<&dyn Session>,
        cwd: Option<&str>,
    ) -> Vec<Catalogue> {
        let mut catalogues = self.cached_agent_options(agent);
        catalogues.extend(own.and_then(|session| session.current_options()));
        catalogues.retain(|options| option(options, ConfigCategory::Model).is_some());
        if catalogues.is_empty() {
            catalogues.extend(self.offered_now(agent, cwd).await);
        }
        catalogues
    }

    /// What an agent offers when it is asked now.
    pub(crate) async fn offered_now(&self, agent: &str, cwd: Option<&str>) -> Option<Catalogue> {
        self.offered_for_model(agent, cwd, None).await
    }

    pub(super) async fn offered_for_model(
        &self,
        agent: &str,
        cwd: Option<&str>,
        model: Option<&str>,
    ) -> Option<Catalogue> {
        let params = AgentOptionsParams {
            agent_id: agent.into(),
            cwd: cwd.map(str::to_owned),
            selected: model.map(|value| BTreeMap::from([("model".into(), value.into())])),
            prepare: model.map(|_| true),
            thread_id: None,
        };
        let loaded = tokio::time::timeout(LOADING, self.agent_options(params)).await;
        Some(loaded.ok()?.ok()?.options)
    }

    /// The agent whose model a call names, for a call that does not say which agent it means. A
    /// conversation also keeps the tool definition it was created with, and early ones have no
    /// `agent`.
    pub(super) fn agent_for_model(
        &self,
        parent: &str,
        owner: &dyn Session,
        model: &str,
    ) -> Option<String> {
        let offers = |agent: &str, catalogues: &[Catalogue]| {
            let base = agy_model(model).filter(|_| harness_of(agent) == "antigravity");
            let name = base.map_or(model, |(base, _)| base);
            !matches!(pick_model(name, &models(catalogues)), Pick::Unknown)
        };
        let mut own = self.cached_agent_options(parent);
        own.extend(owner.current_options());
        if offers(parent, &own) {
            return None;
        }
        let mut others = self.usable_agents().into_iter().map(|(id, _)| id);
        others.find(|agent| {
            harness_of(agent) != harness_of(parent)
                && offers(agent, &self.cached_agent_options(agent))
        })
    }

    /// The agents that can take a task, for the tool that lists them.
    pub(super) async fn list_child_agents(
        self: &Arc<Self>,
        parent: &ThreadSummary,
        only: Option<&str>,
    ) -> Result<String> {
        let only = only
            .map(|agent| self.child_agent(&parent.agent_id, Some(agent)))
            .transpose()?;
        let mut agents = Vec::new();
        for (id, name) in self.usable_agents() {
            if only.as_ref().is_some_and(|only| *only != id) {
                continue;
            }
            let catalogues = if only.is_some() {
                self.child_catalogues(&id, None, parent.cwd.as_deref())
                    .await
            } else {
                self.cached_agent_options(&id)
            };
            let saved = self.home.read_state(|state| {
                let local = state.prefs.get("local");
                local.map(|local| local["agentOptions"][&id].clone())
            });
            agents.push(describe(
                &id,
                &name,
                &catalogues,
                &saved.unwrap_or_default(),
            ));
        }
        serde_json::to_string(&json!({"agents": agents})).map_err(internal)
    }
}

fn describe(id: &str, name: &str, catalogues: &[Catalogue], saved: &Value) -> Value {
    let mut agent = json!({"agent": id});
    if !name.eq_ignore_ascii_case(id) {
        agent["name"] = name.into();
    }
    let models: Vec<_> = models(catalogues)
        .into_iter()
        .map(|choice| {
            let mut model = json!({"id": choice.value, "name": choice.name});
            if let Some(Some(efforts)) = levels(catalogues, Some(&choice.value)) {
                model["efforts"] = efforts.choices.iter().map(shown).collect();
            }
            if let Some(options) = with_model(catalogues, Some(&choice.value))
                && let Some(speed) = options.iter().find(|o| SPEEDS.contains(&o.id.as_str()))
            {
                model["speeds"] = speed.choices.iter().map(shown).collect();
            }
            model
        })
        .collect();
    if models.is_empty() {
        agent["note"] = "Its models are not loaded yet. Ask for this agent alone.".into();
    } else {
        agent["models"] = models.into();
    }
    let speeds = catalogues
        .iter()
        .flatten()
        .find(|option| SPEEDS.contains(&option.id.as_str()));
    if let Some(speeds) = speeds {
        agent["speeds"] = speeds.choices.iter().map(shown).collect();
    }
    if let Some(model) = saved["model"].as_str() {
        agent["usual_model"] = model.into();
    }
    agent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices(choices: &[(&str, &str)]) -> Value {
        choices
            .iter()
            .map(|(value, name)| json!({"value": value, "name": name}))
            .collect()
    }

    fn catalogue(models: &[(&str, &str)], current: &str, efforts: &[(&str, &str)]) -> Catalogue {
        let mut options = vec![json!({"id":"model","name":"Model","category":"model",
            "currentValue":current,"choices":choices(models)})];
        if let Some((first, _)) = efforts.first() {
            options.push(
                json!({"id":"thought_level","name":"Thinking","category":"thought_level",
                "currentValue":first,"choices":choices(efforts)}),
            );
        }
        serde_json::from_value(Value::from(options)).unwrap()
    }

    const AGY: [(&str, &str); 5] = [
        ("gemini-4-neon", "Gemini Neon"),
        ("gemini-4-carbon", "Gemini Carbon"),
        ("gemini-pro-orchestrator-neon", "Orchestrator (Neon)"),
        ("claude-opus-5-5", "Claude Opus 5.5"),
        ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ];

    /// As AGY reports itself, once for each of its models that was chosen before.
    fn agy() -> Vec<Catalogue> {
        let three = [("low", "Low"), ("medium", "Medium"), ("high", "High")];
        let four = [three.as_slice(), &[("xhigh", "Extra")]].concat();
        vec![
            catalogue(&AGY, "gemini-4-neon", &four),
            catalogue(&AGY, "gemini-4-carbon", &three),
            catalogue(&AGY, "gemini-pro-orchestrator-neon", &[]),
        ]
    }

    fn found(model: &str, effort: &str) -> Result<(Option<String>, Option<String>)> {
        let given = |name: &str| (!name.is_empty()).then(|| name.to_owned());
        native("antigravity", &agy(), given(model), given(effort), None)
    }

    #[test]
    fn names_from_the_screen_find_the_model_and_the_effort() {
        for (model, effort, expected, level) in [
            ("neon", "Extra", "gemini-4-neon", "xhigh"),
            ("Gemini Neon", "extra high", "gemini-4-neon", "xhigh"),
            ("gemini-4-neon", "xhigh", "gemini-4-neon", "xhigh"),
            ("Neon 4", "超高", "gemini-4-neon", "xhigh"),
            ("gemini-4-neon-xhigh", "Extra", "gemini-4-neon", "xhigh"),
            ("carbon", "HIGH", "gemini-4-carbon", "high"),
            ("opus", "", "claude-opus-5-5", ""),
            ("sonnet 5.5", "", "claude-sonnet-5-5", ""),
            (
                "Orchestrator (Neon)",
                "",
                "gemini-pro-orchestrator-neon",
                "",
            ),
            // No catalogue is of this model, but the others know the name of the level.
            ("opus 5.5", "extra", "claude-opus-5-5", "xhigh"),
        ] {
            let level = (!level.is_empty()).then(|| level.to_owned());
            let native = found(model, effort).unwrap();
            assert_eq!(native, (Some(expected.into()), level), "{model} {effort}");
        }
    }

    #[test]
    fn a_name_that_fits_nothing_comes_back_with_what_there_is() {
        for (model, effort, told) in [
            // Two models have this maker, and none is called by it.
            ("claude", "", ["claude-opus-5-5", "claude-sonnet-5-5"]),
            (
                "mercury",
                "",
                ["no model called", "gemini-4-neon (Gemini Neon)"],
            ),
            // AGY would run another one and say nothing.
            ("gpt-6.3", "", ["no model called", "gemini-4-neon"]),
            (
                "gemini-6-pro-high",
                "",
                ["no model called", "gemini-4-carbon"],
            ),
            ("carbon", "extra", ["low, medium, high", "gemini-4-carbon"]),
            (
                "neon",
                "max",
                ["xhigh (Extra)", "no reasoning effort called"],
            ),
            (
                "orchestrator",
                "high",
                ["no reasoning efforts", "Leave effort out"],
            ),
            ("gemini-4-neon-high", "low", ["Conflicting", "efforts"]),
        ] {
            let error = found(model, effort).unwrap_err().message;
            for part in told {
                assert!(error.contains(part), "{model} {effort}: {error}");
            }
        }
        // An agent that Arco has not seen yet decides for itself.
        let given = |name: &str| Some(name.to_owned());
        let unseen = native("pi", &[], given("opus"), given("extra"), None).unwrap();
        assert_eq!(unseen, (given("opus"), given("extra")));
        // So does one that refuses what it does not know, for the ID of a model that it hides.
        let hidden = native("claude", &agy(), given("claude-opus-4-8"), None, None).unwrap();
        assert_eq!(hidden, (given("claude-opus-4-8"), None));
        assert!(native("claude", &agy(), given("Mercury"), None, None).is_err());
    }

    #[test]
    fn hosted_agent_choices_only_carry_model_preferences() {
        let prefs = json!({"agentOptions":{"antigravity":{"model":"gemini-4-neon","options":{"mode":"turbo"},
            "byModel":{"gemini-4-neon":{"thought_level":"high"}}}}});
        let usual = usual_model(&prefs, "antigravity");
        assert_eq!(usual_model(&prefs, "claude"), None);
        let options =
            child_options("antigravity", (usual, None), Access::Ask, &[], &prefs).unwrap();
        let expected = [
            ("mode", "default"),
            ("model", "gemini-4-neon"),
            ("thought_level", "high"),
        ];
        assert_eq!(
            options,
            expected.map(|(id, value)| (id.into(), value.into())).into()
        );
        let options = child_options("claude", (None, None), Access::Read, &[], &prefs).unwrap();
        assert_eq!(options, BTreeMap::from([("mode".into(), "plan".into())]));
    }

    #[test]
    fn a_refused_choice_comes_back_with_what_the_agent_offers() {
        let refused = |model: &str, effort: &str| {
            let options = [("model", model), ("thought_level", effort)];
            let options = options.map(|(id, value)| (id.to_owned(), value.to_owned()));
            instead("antigravity", &agy(), &options.into())
        };
        assert!(
            refused("gemini-6-pro", "high")
                .unwrap()
                .contains("Gemini Neon")
        );
        assert!(
            refused("gemini-4-neon", "ultra")
                .unwrap()
                .contains("(Extra)")
        );
        assert_eq!(refused("gemini-4-neon", "high"), None);
        // One that says nothing shows it only in what it runs with.
        let chosen = |level: &str| BTreeMap::from([("thought_level".into(), level.into())]);
        let runs = &agy()[1];
        let told = dropped(&chosen("xhigh"), runs).unwrap();
        assert!(
            told.contains("runs with low") && told.contains("medium"),
            "{told}"
        );
        assert_eq!(dropped(&chosen("low"), runs), None);
        assert_eq!(dropped(&chosen("low"), &[]), None);
        let none = dropped(&chosen("low"), &agy()[2]).unwrap();
        assert!(none.contains("none to choose"), "{none}");
    }

    #[test]
    fn the_list_of_an_agent_shows_names_and_ids() {
        let agent = describe(
            "antigravity",
            "Antigravity",
            &agy(),
            &json!({"model": "gemini-4-carbon"}),
        );
        assert_eq!(agent["agent"], "antigravity");
        assert!(agent["name"].is_null(), "it says the same");
        assert_eq!(
            agent["models"][0],
            json!({"id": "gemini-4-neon", "name": "Gemini Neon",
                "efforts": ["low", "medium", "high", "xhigh (Extra)"]})
        );
        assert!(agent["models"][2]["efforts"].is_null());
        assert_eq!(agent["usual_model"], "gemini-4-carbon");
        let unknown = describe("pi", "Pi", &[], &Value::Null);
        assert!(unknown["note"].as_str().unwrap().contains("alone"));
    }
}
