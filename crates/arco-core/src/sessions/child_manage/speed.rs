//! How fast a child answers. The user says fast or 1.5x, and each agent has its own word for it.
use super::super::child_choices::SPEEDS;
use super::super::{BTreeMap, ConfigCategory, ConfigChoice, ConfigOption, Result, bad_request};

const STANDARD: [&str; 9] = [
    "standard", "default", "normal", "regular", "off", "1x", "标准", "普通", "默认",
];
const FAST: [&str; 7] = ["fast", "faster", "quick", "on", "快", "快速", "加速"];

fn plain(name: &str) -> String {
    let name = name.trim().to_lowercase().replace('×', "x");
    name.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .collect()
}

/// The factor that a name is: 1.5x, 1.5 or 1.5 倍.
fn factor(name: &str) -> Option<f64> {
    let name = plain(name);
    let number = ["倍速", "倍", "x"]
        .iter()
        .find_map(|unit| name.strip_suffix(unit))
        .unwrap_or(&name);
    number.parse().ok().filter(|factor| *factor > 0.)
}

/// The factors that a text mentions, such as "1.5x speed, 2x usage".
fn mentioned(text: &str) -> Vec<f64> {
    let text = text.to_lowercase().replace('×', "x");
    let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'));
    let numbers = words.filter_map(|word| word.strip_suffix('x'));
    numbers.filter_map(|number| number.parse().ok()).collect()
}

fn is_standard(choice: &ConfigChoice) -> bool {
    let known = |name: &str| STANDARD.contains(&plain(name).as_str());
    known(&choice.value) || known(&choice.name)
}

fn pick<'a>(wanted: &str, offered: &'a [ConfigChoice]) -> Option<&'a str> {
    let name = plain(wanted);
    let by = |fits: &dyn Fn(&ConfigChoice) -> bool| {
        let mut fitting = offered.iter().filter(|choice| fits(choice));
        // Two that fit are none that the user meant.
        let one = fitting.next()?;
        fitting.next().is_none().then_some(one.value.as_str())
    };
    let same = |choice: &ConfigChoice| plain(&choice.value) == name || plain(&choice.name) == name;
    if let Some(value) = by(&same) {
        return Some(value);
    }
    if STANDARD.contains(&name.as_str()) || factor(wanted) == Some(1.) {
        return by(&is_standard);
    }
    if let Some(wanted) = factor(wanted) {
        return by(&|choice| {
            // The speed comes first. What it costs can follow as another factor.
            let about = choice.description.as_deref().unwrap_or_default();
            let known = [&*choice.value, &*choice.name, about].map(mentioned);
            known.iter().find_map(|factors| factors.first()) == Some(&wanted)
        });
    }
    if FAST.contains(&name.as_str()) {
        return by(&|choice| plain(&choice.name).contains("fast"))
            .or_else(|| by(&|choice| !is_standard(choice)));
    }
    None
}

/// The option that sets this speed for a child, with its value. `None` when nothing has to be set.
pub(in crate::sessions) fn native(
    agent: &str,
    catalogues: &[Vec<ConfigOption>],
    options: &BTreeMap<String, String>,
    wanted: &str,
) -> Result<Option<(String, String)>> {
    let speeds = |options: &'_ &Vec<ConfigOption>| {
        let known = |option: &ConfigOption| SPEEDS.contains(&option.id.as_str());
        options.iter().any(known)
    };
    let model = |catalogue: &&Vec<ConfigOption>| {
        let mut options_seen = catalogue.iter();
        let model = options_seen.find(|option| option.category == ConfigCategory::Model);
        model.map(|model| &model.current_value) == options.get("model")
    };
    // The speeds are those of a model. Others tell at least what the agent calls them.
    let of_model = catalogues.iter().filter(speeds).find(model);
    let known = of_model.or_else(|| catalogues.iter().find(speeds));
    let option = known.and_then(|catalogue| {
        let mut options = catalogue.iter();
        options.find(|option| SPEEDS.contains(&option.id.as_str()))
    });
    let Some(option) = option else {
        if STANDARD.contains(&plain(wanted).as_str()) || factor(wanted) == Some(1.) {
            return Ok(None);
        }
        return Err(bad_request(format!(
            "{agent} offers no speeds to choose from, as far as Arco has seen. Leave speed out"
        )));
    };
    let value = pick(wanted, &option.choices).ok_or_else(|| {
        let names = option.choices.iter().map(|choice| {
            let about = choice.description.as_deref().unwrap_or(&choice.name);
            format!("{} ({about})", choice.value)
        });
        let names: Vec<_> = names.collect();
        bad_request(format!(
            "{agent} has no speed called \"{wanted}\". It offers {}",
            names.join(", ")
        ))
    })?;
    Ok(Some((option.id.clone(), value.to_owned())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalogue(option: &str, model: &str, speeds: serde_json::Value) -> Vec<ConfigOption> {
        serde_json::from_value(json!([
            {"id": "model", "name": "Model", "category": "model", "currentValue": model, "choices": []},
            {"id": option, "name": "Speed", "category": "other", "currentValue": "", "choices": speeds},
        ]))
        .unwrap()
    }

    #[test]
    fn a_speed_is_found_by_what_people_call_it() {
        let codex = catalogue(
            "serviceTier",
            "big",
            json!([{"value": "default", "name": "Standard"},
                {"value": "priority", "name": "Fast", "description": "1.5x speed, 2x usage"},
                {"value": "flex", "name": "Flex", "description": "0.5x speed"}]),
        );
        let claude = catalogue(
            "speed",
            "opus",
            json!([{"value": "standard", "name": "Standard"}, {"value": "fast", "name": "Fast mode"}]),
        );
        let find = |catalogue: &Vec<ConfigOption>, wanted: &str| {
            let catalogues = [catalogue.clone()];
            native("agent", &catalogues, &BTreeMap::new(), wanted)
        };
        for (wanted, codex_value, claude_value) in [
            ("fast", "priority", "fast"),
            ("Fast", "priority", "fast"),
            ("快速", "priority", "fast"),
            ("on", "priority", "fast"),
            ("standard", "default", "standard"),
            ("普通", "default", "standard"),
            ("1x", "default", "standard"),
        ] {
            let found = |catalogue, option: &str| {
                let (id, value) = find(catalogue, wanted).unwrap().unwrap();
                assert_eq!(id, option, "{wanted}");
                value
            };
            assert_eq!(found(&codex, "serviceTier"), codex_value, "{wanted}");
            assert_eq!(found(&claude, "speed"), claude_value, "{wanted}");
        }
        for wanted in ["1.5x", "1.5", "1.5 倍", "1.5×", "priority"] {
            let (_, value) = find(&codex, wanted).unwrap().unwrap();
            assert_eq!(value, "priority", "{wanted}");
        }
        // What it costs is no speed.
        let error = find(&codex, "2x").unwrap_err().message;
        assert!(error.contains("priority (1.5x speed, 2x usage)"), "{error}");
        assert!(find(&claude, "1.5x").is_err());
    }

    #[test]
    fn the_model_decides_which_speeds_there_are() {
        let two = [
            catalogue(
                "serviceTier",
                "small",
                json!([{"value": "default", "name": "Standard"}, {"value": "a", "name": "Fast"}]),
            ),
            catalogue(
                "serviceTier",
                "big",
                json!([{"value": "default", "name": "Standard"}, {"value": "b", "name": "Fast"}]),
            ),
        ];
        for (model, value) in [("small", "a"), ("big", "b"), ("new", "a")] {
            let options = BTreeMap::from([("model".to_owned(), model.to_owned())]);
            let found = native("codex", &two, &options, "fast").unwrap().unwrap();
            assert_eq!(found.1, value, "{model}");
        }
        assert_eq!(
            native("pi", &[], &BTreeMap::new(), "standard").unwrap(),
            None
        );
        assert!(native("pi", &[], &BTreeMap::new(), "fast").is_err());
    }
}
