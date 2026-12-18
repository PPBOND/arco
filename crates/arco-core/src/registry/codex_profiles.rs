//! Separate Codex accounts selected by the desktop user. Discovery never launches a runtime.
use super::{codex_homes, is_codex_profile};
use arco_proto::rpc::{AgentSettings, Settings};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

fn canonical_home(home: &Path) -> Option<PathBuf> {
    if !home.is_absolute() {
        return None;
    }
    let path = home.canonicalize().ok()?;
    path.to_str()?;
    path.is_dir().then(|| crate::files::display_path(path))
}

fn profile_id(home: &Path) -> String {
    let path = home.to_string_lossy();
    #[cfg(windows)]
    let path = path.to_lowercase();
    let digest = crate::sha256_hex(path.as_bytes());
    format!("codex-{}", &digest[..16])
}

/// Stable across restarts, directory aliases and changes to the account's display name.
pub fn codex_profile_id(home: &Path) -> Option<String> {
    canonical_home(home).map(|path| profile_id(&path))
}

/// Only the directory's last component is shown in the agent picker.
pub fn codex_profile_name(home: &Path) -> String {
    let folder = home.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let name: String = folder
        .strip_prefix("codex~")
        .unwrap_or(folder)
        .chars()
        .filter(|ch| !ch.is_control())
        .take(40)
        .collect();
    match name.trim() {
        "" => "Codex".into(),
        name => format!("Codex · {name}"),
    }
}

/// Return opt-in choices only. Keep all current and shared-history homes with their owner.
/// This examines directory entries and file metadata, so callers should use a worker thread.
pub fn codex_profile_candidates(settings: &Settings) -> Vec<PathBuf> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };
    candidates(&home, &codex_homes(settings), settings)
}

/// Apply the same checks to a home chosen manually in the local folder picker.
pub fn codex_profile_candidate(settings: &Settings, home: &Path) -> bool {
    eligible(home, &mut reserved(settings, &codex_homes(settings)))
}

fn reserved(settings: &Settings, roots: &[PathBuf]) -> HashSet<String> {
    roots
        .iter()
        .filter_map(|p| codex_profile_id(p))
        .chain(
            settings
                .agents
                .keys()
                .filter(|id| is_codex_profile(id))
                .cloned(),
        )
        .collect()
}

fn eligible(path: &Path, seen: &mut HashSet<String>) -> bool {
    codex_profile_id(path).is_some_and(|id| seen.insert(id))
        && (path.join("config.toml").is_file()
            || path.join("sessions").is_dir()
            || path.join("state_5.sqlite").is_file())
}

fn candidates(home: &Path, roots: &[PathBuf], settings: &Settings) -> Vec<PathBuf> {
    let mut paths = vec![home.join(".codex")];
    if let Ok(entries) = std::fs::read_dir(home.join(".kettu/agents")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_str().is_some_and(|name| {
                name.strip_prefix("codex~")
                    .is_some_and(|suffix| !suffix.is_empty())
            }) && entry.file_type().is_ok_and(|kind| kind.is_dir())
            {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    let mut seen = reserved(settings, roots);
    paths.retain(|path| eligible(path, &mut seen));
    paths
}

/// The canonical home of a profile entry. Missing, conflicting or retargeted homes have none,
/// so they never fall back to the default account.
fn profile_home(id: &str, config: &AgentSettings) -> Option<PathBuf> {
    let mut homes = config
        .env
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("CODEX_HOME"));
    let (_, home) = homes.next()?;
    let path = canonical_home(Path::new(home))?;
    (homes.next().is_none() && profile_id(&path) == id).then_some(path)
}

/// Whether Arco's settings add this directory as a separate account, enabled or not.
pub(super) fn claims_home(settings: &Settings, home: &Path) -> bool {
    codex_profile_id(home).is_some_and(|id| {
        settings
            .agents
            .get(&id)
            .is_some_and(|config| profile_home(&id, config).is_some())
    })
}

pub(super) fn configured(settings: &Settings, roots: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    let mut profiles = BTreeMap::new();
    for (id, config) in &settings.agents {
        if !is_codex_profile(id) {
            continue;
        }
        let Some(path) = profile_home(id, config) else {
            continue;
        };
        if roots
            .iter()
            .any(|root| codex_profile_id(root).as_ref() == Some(id))
        {
            continue;
        }
        profiles.insert(id.clone(), path);
    }
    profiles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;
    use arco_proto::{AgentKind, rpc::AgentSettings};
    use std::fs;

    fn profile(path: &Path) -> AgentSettings {
        AgentSettings {
            enabled: true,
            binary_path: Some(std::env::current_exe().unwrap().to_str().unwrap().into()),
            env: BTreeMap::from([("CODEX_HOME".into(), path.to_str().unwrap().into())]),
            ..Default::default()
        }
    }

    #[test]
    fn codex_profile_discovery_is_opt_in_and_ignores_unrelated_or_duplicate_folders() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join(".codex");
        let accounts = temp.path().join(".kettu/agents");
        let added = accounts.join("codex~work");
        let other = accounts.join("codex~other");
        fs::create_dir_all(primary.join("sessions")).unwrap();
        fs::create_dir_all(&added).unwrap();
        fs::write(added.join("config.toml"), "").unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("state_5.sqlite"), "").unwrap();
        fs::create_dir_all(accounts.join("codex~empty")).unwrap();
        fs::create_dir_all(accounts.join("claude~other/sessions")).unwrap();
        let mut settings = Settings::default();
        settings.agents.insert("codex".into(), profile(&primary));
        let roots = codex_homes(&settings);
        assert_eq!(
            candidates(temp.path(), &roots, &settings),
            [other.clone(), added.clone()]
        );
        assert!(configured(&settings, &roots).is_empty());
        assert!(!codex_profile_candidate(&settings, &primary.join(".")));
        assert!(codex_profile_candidate(&settings, &added));
        let id = codex_profile_id(&added).unwrap();
        assert!(is_codex_profile(&id));
        assert_eq!(codex_profile_id(&added.join(".")), Some(id.clone()));
        assert_eq!(codex_profile_name(&added), "Codex · work");
        assert_eq!(codex_profile_name(&primary), "Codex · .codex");
        settings.agents.insert(id, profile(&added));
        assert_eq!(candidates(temp.path(), &roots, &settings), [other]);
        assert!(!codex_profile_candidate(&settings, &added));
        assert!(configured(&settings, &[primary, added]).is_empty());
    }

    #[test]
    fn an_inherited_codex_home_does_not_displace_a_configured_profile() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join(".codex");
        let added = temp.path().join("codex~work");
        let other = temp.path().join("other");
        for dir in [&primary, &added, &other] {
            fs::create_dir(dir).unwrap();
        }
        let id = codex_profile_id(&added).unwrap();
        let mut settings = Settings::default();
        let mut disabled = profile(&added);
        disabled.enabled = false;
        settings.agents.insert(id.clone(), disabled);
        let resolve = |settings: &Settings, inherited: Option<&Path>| {
            super::super::primary_codex_home(
                settings,
                inherited.map(Path::to_owned),
                primary.clone(),
            )
        };
        // An alias of the profile's directory names the same account.
        assert_eq!(resolve(&settings, Some(&added.join("."))), primary);
        let profiles = configured(&settings, std::slice::from_ref(&primary));
        assert_eq!(profiles.keys().collect::<Vec<_>>(), [&id]);
        assert_eq!(resolve(&settings, Some(&other)), other);
        assert_eq!(resolve(&settings, None), primary);
        // Without a free fallback the inherited home keeps its precedence.
        let fallback = codex_profile_id(&primary).unwrap();
        settings.agents.insert(fallback, profile(&primary));
        assert_eq!(resolve(&settings, Some(&added)), added);
        // Arco's own setting still wins.
        settings.agents.insert("codex".into(), profile(&other));
        assert_eq!(resolve(&settings, Some(&added)), other);
    }

    #[test]
    fn codex_profiles_reject_missing_mismatched_and_ambiguous_homes() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("work");
        fs::create_dir(&home).unwrap();
        let id = codex_profile_id(&home).unwrap();
        let mut settings = Settings::default();
        for path in [Path::new("work"), temp.path(), &home.join("absent")] {
            settings.agents.insert(id.clone(), profile(path));
            assert!(configured(&settings, &[]).is_empty());
        }
        let mut bad = profile(&home);
        bad.env.insert("codex_home".into(), "other".into());
        settings.agents.insert(id, bad);
        assert!(configured(&settings, &[]).is_empty());
        for id in [
            "codex",
            "codex-work",
            "codex-123456789ABCDEF0",
            "codex-123456789abcdefg",
        ] {
            assert!(!is_codex_profile(id));
        }
    }

    #[test]
    fn codex_profiles_keep_distinct_registry_entries_and_history_when_reenabled() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join(".codex");
        let added = temp.path().join("codex~work");
        fs::create_dir(&primary).unwrap();
        fs::create_dir(&added).unwrap();
        let id = codex_profile_id(&added).unwrap();
        let mut settings = Settings::default();
        settings.agents.insert("codex".into(), profile(&primary));
        let mut disabled = profile(&added);
        disabled.enabled = false;
        settings.agents.insert(id.clone(), disabled);
        let before = Registry::from_settings(&settings).unwrap();
        let info = before.get(&id).unwrap().snapshot().unwrap();
        assert_eq!(info.kind, AgentKind::Codex);
        assert_eq!(info.id, id);
        assert_eq!(info.name, "Codex · work");
        let mut enabled = settings.clone();
        enabled.agents.get_mut(&id).unwrap().enabled = true;
        let (next, _) = before.reconfigure(&settings, &enabled).unwrap();
        assert!(next.get(&id).unwrap().snapshot().unwrap().installed);
        assert_eq!(next.history_paths["codex"], [primary]);
        assert_eq!(next.history_paths[&id], [canonical_home(&added).unwrap()]);
        let mut shared = enabled.clone();
        shared.agents.insert("codex".into(), profile(&added));
        let (single, retired) = next.reconfigure(&enabled, &shared).unwrap();
        assert!(single.get(&id).is_err());
        assert!(retired.get(&id).is_ok());
    }
}
