use super::*;
use crate::registry::Registry;
use arco_proto::AgentKind;
use std::fs;

fn codex() -> &'static Harness {
    harness("codex").unwrap()
}

fn claude() -> &'static Harness {
    harness("claude").unwrap()
}

fn agent(harness: &Harness, folder: &Path) -> AgentSettings {
    AgentSettings {
        enabled: true,
        binary_path: Some(std::env::current_exe().unwrap().to_str().unwrap().into()),
        env: BTreeMap::from([(harness.variable.into(), folder.to_str().unwrap().into())]),
        ..Default::default()
    }
}

#[test]
fn only_unused_folders_of_a_harness_are_offered() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let elsewhere = home.join(".kettu/agents");
    let created = home.join(".arco/agents");
    let primary = home.join(".codex");
    let work = elsewhere.join("codex~work");
    let other = elsewhere.join("codex~other");
    let team = elsewhere.join("claude-code~team");
    let removed = created.join("claude-old");
    for folder in [
        primary.join("sessions"),
        work.clone(),
        other.clone(),
        elsewhere.join("codex~empty"),
        elsewhere.join("gemini~x/projects"),
        team.join("projects"),
        removed.join("projects"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(work.join("config.toml"), "").unwrap();
    fs::write(other.join("state_5.sqlite"), "").unwrap();
    let mut settings = Settings::default();
    settings
        .agents
        .insert("codex".into(), agent(codex(), &primary));
    let offered = |settings: &Settings| {
        let own = |harness: &Harness| vec![harness.own_folder(settings, home)];
        folders(settings, home, &created, own)
            .into_iter()
            .map(|folder| (folder.name, PathBuf::from(folder.folder)))
            .collect::<Vec<_>>()
    };
    // The test itself can run with a `CLAUDE_CONFIG_DIR`, which names no folder in here.
    assert_eq!(
        offered(&settings),
        [
            ("Claude Code · claude-old".into(), removed),
            ("Claude Code · team".into(), team),
            ("Codex · other".into(), other.clone()),
            ("Codex · work".into(), work.clone()),
        ]
    );
    let id = codex().agent_id(&work).unwrap();
    assert!(is_added_agent(&id) && harness_of(&id) == "codex");
    assert_eq!(codex().agent_id(&work.join(".")), Some(id.clone()));
    settings.agents.insert(id, agent(codex(), &work));
    assert!(offered(&settings).iter().all(|(_, folder)| *folder != work));
    let own = [primary.clone()];
    assert_eq!(codex().vacant(&settings, &own, &work), None);
    assert_eq!(codex().vacant(&settings, &own, &primary.join(".")), None);
    assert!(codex().vacant(&settings, &own, &other).is_some());
    assert!(codex().added(&settings, &[primary, work]).is_empty());
}

#[test]
fn a_new_agent_takes_an_empty_folder_or_one_of_its_harness() {
    let temp = tempfile::tempdir().unwrap();
    let taken = |harness| prepare(harness, temp.path()).is_some();
    assert!(taken(codex()));
    fs::write(temp.path().join("holiday.jpg"), "").unwrap();
    assert!(!taken(codex()));
    fs::write(temp.path().join("auth.json"), "").unwrap();
    assert!(taken(codex()));
    assert!(!taken(claude()));
}

#[cfg(feature = "antigravity-store")]
#[test]
fn an_added_antigravity_keeps_its_sign_in_in_its_own_folder() {
    use crate::registry::{ACP_BUILTINS, configuration::antigravity_spec};
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let agy = harness("antigravity").unwrap();
    let picked = home.join(".kettu/agents/antigravity~team");
    fs::create_dir_all(&picked).unwrap();
    // `agy` looks for a folder of this name in the one for the account.
    let folder = prepare(agy, &picked).unwrap();
    assert_eq!(folder, picked.join(".gemini"));
    assert!(folder.is_dir());
    assert_eq!(prepare(agy, &picked), Some(folder.clone()));
    assert_eq!(prepare(agy, &folder), Some(folder.clone()));
    assert_eq!(agy.agent_name(&folder), "Antigravity · team");

    let own = |_: &Harness| vec![home.join(".gemini")];
    let offered = |settings: &Settings| folders(settings, home, &home.join("none"), own);
    let mut settings = Settings::default();
    assert!(offered(&settings).is_empty(), "nobody has used it yet");
    fs::create_dir(folder.join("antigravity-cli")).unwrap();
    assert_eq!(offered(&settings).len(), 1);
    let id = agy.agent_id(&folder).unwrap();
    assert!(is_added_agent(&id) && harness_of(&id) == "antigravity");
    settings.agents.insert(id.clone(), agent(agy, &folder));
    assert!(offered(&settings).is_empty());

    let builtin = ACP_BUILTINS.iter().find(|b| b.id == "antigravity").unwrap();
    let spec = antigravity_spec(&settings, builtin, &id, &folder);
    assert_eq!(spec.args[..2], ["acp", "--gemini-dir"]);
    assert_eq!(spec.args[2], folder.as_os_str());
    let file_sign_in = std::ffi::OsStr::new("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
    assert_eq!(spec.env[file_sign_in], "1");
    // The harness's own agent stays with the sign-in that the terminal uses.
    let usual = std::env::home_dir().unwrap().join(".gemini");
    let spec = antigravity_spec(&settings, builtin, "antigravity", &usual);
    assert_eq!(spec.args, ["acp"]);
    assert!(spec.env.get(file_sign_in).is_none_or(|value| value == "0"));
    let files = crate::registry::sign_in_files(&settings);
    let token = "antigravity-cli/antigravity-oauth-token";
    for folder in [canonical(&folder).unwrap(), usual] {
        assert!(files.contains(&folder.join(token)));
    }
}

#[test]
fn an_inherited_folder_does_not_displace_an_added_agent() {
    for harness in HARNESSES {
        let temp = tempfile::tempdir().unwrap();
        let usual = temp.path().join("usual");
        let added = temp.path().join("work");
        let other = temp.path().join("other");
        for folder in [&usual, &added, &other] {
            fs::create_dir(folder).unwrap();
        }
        let id = harness.agent_id(&added).unwrap();
        let mut settings = Settings::default();
        let mut disabled = agent(harness, &added);
        disabled.enabled = false;
        settings.agents.insert(id.clone(), disabled);
        let resolve = |settings: &Settings, inherited: Option<&Path>| {
            harness.choose_folder(settings, inherited.map(Path::to_owned), usual.clone())
        };
        // Another spelling of the agent's folder means the same agent.
        assert_eq!(resolve(&settings, Some(&added.join("."))), usual);
        let agents = harness.added(&settings, std::slice::from_ref(&usual));
        assert_eq!(agents.keys().collect::<Vec<_>>(), [&id]);
        assert_eq!(resolve(&settings, Some(&other)), other);
        assert_eq!(resolve(&settings, None), usual);
        // Without a free usual folder the inherited one keeps its precedence.
        let second = harness.agent_id(&usual).unwrap();
        settings.agents.insert(second, agent(harness, &usual));
        assert_eq!(resolve(&settings, Some(&added)), added);
        // Arco's own setting still wins.
        settings
            .agents
            .insert(harness.id.into(), agent(harness, &other));
        assert_eq!(resolve(&settings, Some(&added)), other);
    }
}

#[test]
fn an_agent_whose_folder_is_missing_ambiguous_or_another_one_does_not_run() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("work");
    fs::create_dir(&folder).unwrap();
    let id = codex().agent_id(&folder).unwrap();
    let mut settings = Settings::default();
    for path in [Path::new("work"), temp.path(), &folder.join("absent")] {
        settings.agents.insert(id.clone(), agent(codex(), path));
        assert!(codex().added(&settings, &[]).is_empty());
    }
    let mut ambiguous = agent(codex(), &folder);
    ambiguous.env.insert("codex_home".into(), "other".into());
    settings.agents.insert(id, ambiguous);
    assert!(codex().added(&settings, &[]).is_empty());
    for id in [
        "codex",
        "codex-work",
        "codex-123456789ABCDEF0",
        "claude-123456789abcdefg",
        "gemini-0123456789abcdef",
    ] {
        assert!(!is_added_agent(id));
    }
}

#[test]
fn added_agents_have_their_own_history_and_share_the_program() {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("program.exe");
    fs::write(&program, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (mut settings, mut added) = (Settings::default(), Vec::new());
    for harness in HARNESSES {
        let folders = ["own", "work"]
            .map(|name| harness.account_folder(temp.path().join(harness.id).join(name)));
        for folder in &folders {
            fs::create_dir_all(folder).unwrap();
        }
        let mut own = agent(harness, &folders[0]);
        own.binary_path = Some(program.to_str().unwrap().into());
        settings.agents.insert(harness.id.into(), own);
        let mut work = agent(harness, &folders[1]);
        work.enabled = false;
        work.binary_path = None;
        let id = harness.agent_id(&folders[1]).unwrap();
        settings.agents.insert(id.clone(), work);
        added.push((id, folders));
    }
    let before = Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
    for ((id, [own, work]), harness) in added.iter().zip(HARNESSES) {
        let info = before.get(id).unwrap().snapshot().unwrap();
        assert_eq!(info.kind == AgentKind::Codex, harness.id == "codex");
        assert_eq!(
            (&info.id, info.name),
            (id, format!("{} · work", harness.name))
        );
        assert_eq!(info.folder.map(PathBuf::from), canonical(work));
        // The program is the harness's, so choosing another one there is enough.
        assert_eq!(info.path.as_deref(), program.to_str());
        let history = |folder: &Path| match harness.id {
            "claude" => vec![folder.join("projects")],
            "antigravity" => vec![folder.join("antigravity"), folder.join("antigravity-cli")],
            _ => vec![folder.to_owned()],
        };
        assert_eq!(before.history_paths[harness.id], history(own));
        assert_eq!(before.history_paths[id], history(&canonical(work).unwrap()));
    }
    let mut enabled = settings.clone();
    for (id, _) in &added {
        enabled.agents.get_mut(id).unwrap().enabled = true;
    }
    let (next, _) = before.reconfigure(&settings, &enabled).unwrap();
    // Another program for the harness restarts the agents that use it. A name does not.
    let mut renamed = enabled.clone();
    for config in renamed.agents.values_mut() {
        config.name = Some("Renamed".into());
    }
    let (_, retired) = next.reconfigure(&enabled, &renamed).unwrap();
    assert_eq!(retired.all().count(), 0);
    let mut moved = enabled.clone();
    moved.agents.get_mut("claude").unwrap().binary_path = None;
    let (_, retired) = next.reconfigure(&enabled, &moved).unwrap();
    let mut ids: Vec<_> = retired.all().map(|agent| agent.id().to_owned()).collect();
    ids.sort();
    assert_eq!(ids, ["claude".to_owned(), added[0].0.clone()]);
    // An added agent whose folder becomes the harness's own one gives way to it.
    let mut shared = enabled.clone();
    let (id, [_, work]) = &added[1];
    shared.agents.insert("codex".into(), agent(codex(), work));
    let (single, retired) = next.reconfigure(&enabled, &shared).unwrap();
    assert!(single.get(id).is_err());
    assert!(retired.get(id).is_ok());
}
