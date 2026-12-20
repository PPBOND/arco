//! One JSON file per template or run under `<Arco home>/workflows/<kind>/`.

use std::{fs, io, path::PathBuf};

use arco_agent_api::Result;
use serde::{Serialize, de::DeserializeOwned};

use crate::{bad_request, home::Home, internal};

pub(super) const TEMPLATES: &str = "templates";
pub(super) const RUNS: &str = "runs";

/// Generated run IDs begin with their creation time. Don't deserialize old pages.
pub(super) fn run_ids(home: &Home) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(home.workflows_dir(RUNS)?).map_err(internal)? {
        let file = entry.map_err(internal)?.file_name();
        if let Some(id) = file.to_str().and_then(|f| f.strip_suffix(".json")) {
            ids.push(id.to_owned());
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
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

pub(super) fn load<T: DeserializeOwned>(home: &Home, kind: &str, id: &str) -> Result<Option<T>> {
    Home::read_json(&path(home, kind, id)?)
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
        match Home::read_json(&file) {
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
