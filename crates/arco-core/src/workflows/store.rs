//! One JSON file per template or run under `<Arco home>/workflows/<kind>/`.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use arco_agent_api::Result;
use arco_proto::rpc::WorkflowTemplate;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{bad_request, home::Home, internal};

pub(super) const TEMPLATES: &str = "templates";
pub(super) const RUNS: &str = "runs";
/// Team runs live apart from `runs`. An older core neither lists nor restores them, so it cannot
/// rewrite one without its `team` data or drop the text of an unconfirmed message.
pub(super) const TEAM_RUNS: &str = "team-runs";
// An older core would otherwise discard review counts and pending assignment approvals.
const POLICY_RUNS: &str = "team-policy-runs";

/// Where a run is kept.
pub(super) fn run_kind(team: bool, id: &str) -> &'static str {
    if !team {
        RUNS
    } else if id.contains("-policy-") {
        POLICY_RUNS
    } else {
        TEAM_RUNS
    }
}

/// Generated run IDs begin with their creation time. Don't deserialize old pages.
/// A damaged team folder is reported on its own and never hides ordinary runs.
pub(super) fn run_ids(home: &Home) -> Result<Vec<String>> {
    let mut ids = ids_of(home, RUNS)?;
    for kind in [TEAM_RUNS, POLICY_RUNS] {
        match ids_of(home, kind) {
            Ok(team) => ids.extend(team),
            Err(error) => home.log(&format!("Could not list team runs: {}", error.message)),
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.dedup();
    Ok(ids)
}

fn ids_of(home: &Home, kind: &str) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(home.workflows_dir(kind)?).map_err(internal)? {
        let file = entry.map_err(internal)?.file_name();
        if let Some(id) = file.to_str().and_then(|f| f.strip_suffix(".json")) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

/// A run of either kind. A team run found among ordinary runs is refused: only a core that
/// knows teams writes them, and it never writes one there.
/// The team folder's error counts only for a run that is not an ordinary one.
pub(super) fn load_run<T: DeserializeOwned>(home: &Home, id: &str) -> Result<Option<(T, bool)>> {
    let team = match load::<T>(home, run_kind(true, id), id) {
        Ok(Some(run)) => return Ok(Some((run, true))),
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    match load::<T>(home, RUNS, id)? {
        Some(run) => Ok(Some((run, false))),
        None => team,
    }
}

/// Ids become file names, so they are limited to `[A-Za-z0-9_-]{1,64}`.
pub(super) fn check_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        Ok(())
    } else {
        Err(bad_request(
            "Workflow ids use 1 to 64 letters, digits, '-' or '_'",
        ))
    }
}

fn path(home: &Home, kind: &str, id: &str) -> Result<PathBuf> {
    check_id(id)?;
    Ok(home.workflows_dir(kind)?.join(format!("{id}.json")))
}

// A pre-team host ignores unknown fields and executes any valid top-level graph.
// Keep the entire custom template under a required envelope so that even a host
// that knows fixed teams cannot load and resave it without the custom graph.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum TemplateFile<T> {
    Roster {
        #[serde(rename = "rosterTeam")]
        template: T,
    },
    Custom {
        #[serde(rename = "customTeam")]
        template: T,
    },
    // Ordinary workflows, fixed teams and early unwrapped custom templates.
    Plain(T),
}

pub(super) fn save_template(home: &Home, template: &WorkflowTemplate) -> Result<()> {
    let file = if template.team.as_ref().is_some_and(|t| {
        t.profile_only == Some(true)
            || t.custom_coordination.is_some()
            || t.consensus == Some(true)
            || t.specialist_links.as_ref().is_some_and(|m| !m.is_empty())
            || t.required_specialists
                .as_ref()
                .is_some_and(|m| !m.is_empty())
            || t.specialist_aliases.as_ref().is_some_and(|m| !m.is_empty())
            || t.specialist_types.as_ref().is_some_and(|m| !m.is_empty())
            || t.specialist_modes.as_ref().is_some_and(|m| !m.is_empty())
    }) {
        TemplateFile::Roster { template }
    } else if template
        .team
        .as_ref()
        .is_some_and(|t| t.custom == Some(true))
    {
        TemplateFile::Custom { template }
    } else {
        TemplateFile::Plain(template)
    };
    save(home, TEMPLATES, &template.id, &file)
}

fn read<T: DeserializeOwned>(file: &Path, kind: &str) -> Result<Option<T>> {
    if kind != TEMPLATES {
        return Home::read_json(file);
    }
    Ok(
        Home::read_json::<TemplateFile<T>>(file)?.map(|value| match value {
            TemplateFile::Roster { template }
            | TemplateFile::Custom { template }
            | TemplateFile::Plain(template) => template,
        }),
    )
}

pub(super) fn load<T: DeserializeOwned>(home: &Home, kind: &str, id: &str) -> Result<Option<T>> {
    read(&path(home, kind, id)?, kind)
}

/// Every readable file of `kind`. A damaged file is logged and skipped, never repaired.
pub(super) fn load_all<T: DeserializeOwned>(home: &Home, kind: &str) -> Result<Vec<T>> {
    let dir = home.workflows_dir(kind)?;
    let mut values = Vec::new();
    for entry in fs::read_dir(&dir).map_err(internal)? {
        let file = entry.map_err(internal)?.path();
        if file.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        match read(&file, kind) {
            Ok(Some(value)) => values.push(value),
            Ok(None) => {}
            Err(error) => home.log(&format!(
                "Skipped unreadable workflow file: {}",
                error.message
            )),
        }
    }
    Ok(values)
}

pub(super) fn save(home: &Home, kind: &str, id: &str, value: &impl Serialize) -> Result<()> {
    Home::write_json(&path(home, kind, id)?, value)
}

pub(super) fn remove(home: &Home, kind: &str, id: &str) -> Result<()> {
    match fs::remove_file(path(home, kind, id)?) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(internal(error)),
        _ => Ok(()),
    }
}
