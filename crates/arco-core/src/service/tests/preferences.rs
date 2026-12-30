use super::*;

#[test]
fn archive_follows_the_indexed_family_even_through_an_archived_child() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let add = |name: &str, parent: Option<&str>, delegated: bool, updated_at| {
        let mut thread: ThreadSummary = serde_json::from_value(json!({
            "id":format!("codex:{name}"), "nativeId":name, "agentId":"codex",
            "title":name,"source":"cli","cwd":crate::files::normalize(root.path()),"status":"idle",
            "updatedAt":updated_at,"archived":false,"live":false,"resumable":true,"childCount":0
        }))
        .unwrap();
        if delegated {
            thread.parent = Some(arco_proto::ThreadParent::delegated(parent.unwrap().into()));
        }
        core.store.mark(&thread, parent, name, name).unwrap();
    };
    add("parent", None, false, 10);
    add("middle", Some("codex:parent"), true, 20);
    add("unrelated", None, false, 30);
    let archive = |name: &str, archived| {
        core.update_thread(ThreadUpdateParams {
            thread_id: format!("codex:{name}"),
            title: None,
            pinned: None,
            archived: Some(archived),
        })
        .unwrap()
    };
    let archived = |name: &str| {
        core.overlay(core.store.get(&format!("codex:{name}")).unwrap().unwrap())
            .archived
    };
    archive("middle", true);
    add("leaf", Some("codex:middle"), false, 45);
    add("sibling", Some("codex:parent"), false, 2);
    let mut events = core.events.subscribe();
    assert!(archive("parent", true).archived);
    for name in ["parent", "middle", "leaf", "sibling"] {
        assert!(archived(name), "{name}");
    }
    let mut announced = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::ThreadsUpserted { threads } = &*event {
            announced.extend(
                threads
                    .iter()
                    .filter(|s| s.archived)
                    .map(|s| s.native_id.clone()),
            );
        }
    }
    announced.sort();
    assert_eq!(announced, ["leaf", "parent", "sibling"]);
    assert!(!archived("unrelated"));
    archive("parent", false);
    assert!(archived("middle") && archived("leaf"));
    add("leaf", Some("codex:middle"), false, 46);
    assert!(!archived("leaf"));
    assert!(archived("sibling"));

    // Project undo must not restore children that were archived beforehand.
    add("pinned", Some("codex:parent"), true, 48);
    core.update_thread(ThreadUpdateParams {
        thread_id: "codex:pinned".into(),
        pinned: Some(true),
        title: None,
        archived: None,
    })
    .unwrap();
    let mut result = core
        .archive_project_threads(ProjectAddParams {
            path: root.path().to_string_lossy().into_owned(),
            create: None,
        })
        .unwrap();
    result.archived_thread_ids.sort();
    assert_eq!(
        result.archived_thread_ids,
        ["codex:leaf", "codex:parent", "codex:unrelated"]
    );
    assert!(!archived("pinned"));
}

#[test]
fn project_archive_only_changes_inactive_unpinned_roots_in_that_project() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let other = root.path().join("other");
    for path in [&project, &other] {
        std::fs::create_dir(path).unwrap();
    }
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    for (native_id, cwd, live, pinned) in [
        ("first", &project, false, false),
        ("second", &project, false, false),
        ("active", &project, true, false),
        ("pinned", &project, false, true),
        ("elsewhere", &other, false, false),
    ] {
        let mut thread = summary(
            "deepseek",
            SessionRecord {
                native_id: native_id.into(),
                title: native_id.into(),
                preview: None,
                cwd: Some(cwd.clone()),
                created_at: None,
                updated_at: 1,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        thread.live = live;
        core.store.attached(&thread, &thread.title).unwrap();
        if pinned {
            core.update_thread(ThreadUpdateParams {
                thread_id: thread.id,
                pinned: Some(true),
                archived: None,
                title: None,
            })
            .unwrap();
        }
    }
    verify_project_archive(core, project)
}

fn verify_project_archive(core: Arc<crate::service::Core>, project: PathBuf) {
    let archive = || {
        core.archive_project_threads(ProjectAddParams {
            path: project.to_string_lossy().into_owned(),
            create: None,
        })
        .unwrap()
        .archived_count
    };
    assert_eq!(archive(), 2);
    assert_eq!(archive(), 0);
    for (id, archived) in [
        ("first", true),
        ("second", true),
        ("active", false),
        ("pinned", false),
        ("elsewhere", false),
    ] {
        let thread = core.store.get(&format!("deepseek:{id}")).unwrap().unwrap();
        assert_eq!(core.overlay(thread).archived, archived);
    }
    let restored = core
        .update_thread(ThreadUpdateParams {
            thread_id: "deepseek:first".into(),
            pinned: None,
            archived: Some(false),
            title: None,
        })
        .unwrap();
    assert!(!restored.archived);
}

#[test]
fn theme_watch_tracks_only_local_preferences() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    home.change_state(|state| {
        state
            .prefs
            .insert("local".into(), json!({"theme":"dark", "themeBg":"#f5edd8"}))
    })
    .unwrap();
    let core = Core::new(home, Registry::default());
    let mut theme = core.theme_watch();
    assert_eq!(theme.borrow().theme.as_deref(), Some("dark"));
    assert_eq!(theme.borrow().background.as_deref(), Some("#f5edd8"));
    core.prefs_set("remote", json!({"theme":"light", "themeBg":"#ffffff"}))
        .unwrap();
    assert!(!theme.has_changed().unwrap());
    for expected in ["light", "system"] {
        core.prefs_set("local", json!({"theme":expected, "themeBg":"#f5edd8"}))
            .unwrap();
        assert!(theme.has_changed().unwrap());
        assert_eq!(theme.borrow_and_update().theme.as_deref(), Some(expected));
    }
    core.prefs_set("local", json!({"theme":"system", "themeBg":"#FEF9EF"}))
        .unwrap();
    assert!(theme.has_changed().unwrap());
    assert_eq!(
        theme.borrow_and_update().background.as_deref(),
        Some("#FEF9EF")
    );
    for (invalid, changed) in [("red", true), ("#12345", false)] {
        core.prefs_set("local", json!({"theme":"system", "themeBg":invalid}))
            .unwrap();
        assert_eq!(theme.has_changed().unwrap(), changed);
        assert_eq!(theme.borrow_and_update().background, None);
    }
    core.prefs_set("local", json!({})).unwrap();
    assert_eq!(*theme.borrow_and_update(), WindowTheme::default());
}

#[test]
fn thread_pin_persists_in_local_state_and_publishes() {
    let root = tempfile::tempdir().unwrap();
    let app_dir = root.path().join(".arco");
    let home = Home::open(app_dir.clone(), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let thread = summary(
        "devin",
        SessionRecord {
            native_id: "stored".into(),
            title: "Original".into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 1,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    );
    core.store.mark(&thread, None, "1", &thread.title).unwrap();
    let mut events = core.events.subscribe();
    let update = |core: &Core, pinned| {
        core.update_thread(ThreadUpdateParams {
            thread_id: thread.id.clone(),
            pinned,
            title: None,
            archived: None,
        })
        .unwrap()
    };
    assert!(update(&core, Some(true)).pinned);
    assert!(
        matches!(&*events.try_recv().unwrap(), ServerEvent::ThreadsUpserted { threads } if threads[0].pinned)
    );
    assert!(!core.store.get(&thread.id).unwrap().unwrap().pinned);
    let state: Value =
        serde_json::from_slice(&std::fs::read(app_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["threads"][&thread.id]["pinned"], true);
    drop(core);
    let home = Home::open(app_dir, root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    assert!(core.threads(ThreadsListParams::default()).unwrap().threads[0].pinned);
    assert!(update(&core, None).pinned);
    assert!(!update(&core, Some(false)).pinned);
    assert!(matches!(
        core.index_title(&thread),
        std::borrow::Cow::Borrowed("Original")
    ));
    let title = |value| {
        core.update_thread(ThreadUpdateParams {
            thread_id: thread.id.clone(),
            pinned: None,
            title: Some(value),
            archived: None,
        })
        .unwrap()
    };
    let renamed = title("New title".to_owned());
    let held = core.index_title(&thread);
    assert_eq!(held, renamed.title);
    title("Latest title".to_owned());
    assert_eq!(held, "New title");
    assert_eq!(core.index_title(&thread), "Latest title");
}

#[tokio::test]
async fn desktop_notification_respects_settings_and_emits_navigation() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut notifications = core.notify_subscribe();
    let params = notification_settings(&core);
    core.notify(params.clone());
    assert_eq!(
        notifications.try_recv().unwrap().thread_id,
        params.thread_id
    );
    core.update_settings(SettingsUpdateParams {
        patch: json!({"notifications": {"mode": "sound"}}),
    })
    .await
    .unwrap();
    assert!(core.home.settings().notifications_enabled);
    core.notify(params.clone());
    assert!(matches!(
        notifications.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    core.update_settings(SettingsUpdateParams {
        patch: json!({"notifications": {"mode": "notifications_and_sound"}}),
    })
    .await
    .unwrap();
    core.notify(params.clone());
    assert!(notifications.try_recv().is_ok());
    core.update_settings(SettingsUpdateParams {
        patch: json!({"notificationsEnabled": false}),
    })
    .await
    .unwrap();
    assert_eq!(
        core.home.settings().notifications.mode,
        NotificationMode::Off
    );
    core.notify(params);
    assert!(matches!(
        notifications.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    let mut events = core.events.subscribe();
    core.emit_navigate("devin:stored".into());
    assert!(
        matches!(&*events.try_recv().unwrap(), ServerEvent::AppNavigate { thread_id } if thread_id == "devin:stored")
    );
}

fn notification_settings(core: &Arc<crate::service::Core>) -> arco_proto::rpc::NotifyParams {
    let mut badge = core.badge_watch();
    let mut language = core.language_watch();
    assert_eq!(*badge.borrow(), 0);
    assert_eq!(*language.borrow(), None);
    core.set_badge(3);
    assert!(badge.has_changed().unwrap());
    assert_eq!(*badge.borrow_and_update(), 3);
    core.prefs_set("local", json!({"language": "zh"})).unwrap();
    assert!(language.has_changed().unwrap());
    assert_eq!(language.borrow_and_update().as_deref(), Some("zh"));
    for expected in ["zh-Hant", "ja", "ko", "es", "de", "fr", "en", "system"] {
        core.prefs_set("local", json!({"language": expected}))
            .unwrap();
        assert!(language.has_changed().unwrap());
        assert_eq!(language.borrow_and_update().as_deref(), Some(expected));
    }
    for (invalid, changed) in [
        (json!({"language": 42}), true),
        (json!({"language": "pt"}), false),
    ] {
        core.prefs_set("local", invalid).unwrap();
        assert_eq!(language.has_changed().unwrap(), changed);
        assert_eq!(*language.borrow_and_update(), None);
    }

    NotifyParams {
        title: "Finished".into(),
        body: "Done".into(),
        thread_id: Some("devin:stored".into()),
    }
}

/// Whoever changed them, and wherever that is written.
#[tokio::test]
async fn a_change_of_the_settings_is_told_once_and_without_what_it_was() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut events = core.events.subscribe();
    let mut told = || {
        let events = std::iter::from_fn(|| events.try_recv().ok());
        let events = events.map(|event| serde_json::to_string(&*event).unwrap());
        let told: Vec<_> = events.filter(|event| event.contains("settings")).collect();
        told
    };
    let changed = r#"{"event":"settings.changed","data":{}}"#;
    let update = async |patch| {
        let updated = core.update_settings(SettingsUpdateParams { patch });
        updated.await.is_ok()
    };
    assert!(update(json!({"idleReleaseMinutes": 77})).await);
    assert_eq!(told(), [changed]);
    assert!(update(json!({"idleReleaseMinutes": 77})).await);
    assert!(!update(json!({"idleReleaseMinutes": "soon"})).await);
    assert!(told().is_empty());
    let env = json!({"agents": {"codex": {"enabled": false, "env": {"KEY": "value"}}}});
    assert!(update(env).await);
    assert_eq!(told(), [changed]);
    // Choosing a version of Codex writes this way.
    let version = json!({"agents": {"codex": {"binaryPath": "codex"}}});
    core.home.update_settings(version, |_, _| Ok(())).unwrap();
    assert_eq!(told(), [changed]);
}

/// A client shows the answer, and it has heard of the later change already.
#[tokio::test]
async fn the_answer_to_a_change_has_what_changed_meanwhile() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let known = json!({"agents": {"codex": {"enabled": false}}});
    core.home.update_settings(known, |_, _| Ok(())).unwrap();
    let update = |patch| core.update_settings(SettingsUpdateParams { patch });
    // A new name lets the next change go first before it is done.
    let held = core.detection_refresh.lock().await;
    let (renamed, later, ()) = tokio::join!(
        update(json!({"agents": {"codex": {"name": "Mine"}}})),
        update(json!({"idleReleaseMinutes": 77})),
        async { drop(held) }
    );
    assert_eq!(later.unwrap().idle_release_minutes, 77);
    let renamed = renamed.unwrap();
    assert_eq!(renamed.agents["codex"].name.as_deref(), Some("Mine"));
    assert_eq!(renamed.idle_release_minutes, 77);
}

#[cfg(all(feature = "claude", feature = "codex", feature = "acp", feature = "pi"))]
#[tokio::test]
async fn connector_settings_reconfigure_acp_and_pi_without_granting_other_commands() {
    const FIXTURE: &str = "ARCO_CONNECTOR_TEST_HOME";
    let Some(root) = std::env::var_os(FIXTURE).map(PathBuf::from) else {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "service::tests::preferences::connector_settings_reconfigure_acp_and_pi_without_granting_other_commands"])
            .env(FIXTURE, dir.path()).env("LOCALAPPDATA",dir.path())
            .env("HOME",dir.path()).env("USERPROFILE",dir.path()).env("PATH","")
            .env("CODEX_HOME",dir.path().join("codex")).env("CLAUDE_CONFIG_DIR",dir.path().join("claude"))
            .status().unwrap();
        assert!(status.success());
        return;
    };
    let folder = root.join("DevSessionArchive/connect");
    std::fs::create_dir_all(&folder).unwrap();
    let python = root.join("python.exe");
    std::fs::write(&python, b"fixture").unwrap();
    std::fs::write(folder.join("python.path"), python.to_str().unwrap()).unwrap();
    std::fs::write(folder.join("connect.py"), b"fixture").unwrap();
    let connector = crate::mcp::connector().unwrap();
    let core = with_servers(&root, [&json!([]), &json!([])], &[]);
    for id in ["pi", "goose"] {
        let patch = json!({"agents":{(id):{"enabled":true,"mcpServers":[connector]}}});
        let saved = core
            .update_settings(SettingsUpdateParams { patch })
            .await
            .unwrap();
        assert_eq!(
            saved.agents[id].mcp_servers.as_ref().unwrap(),
            std::slice::from_ref(&connector)
        );
        let mut other = connector.clone();
        other.args.push("--extra".into());
        assert!(save_servers(&core, id, json!([other])).await.is_err());
        save_servers(&core, id, json!([])).await.unwrap();
    }
}

/// Codex and Claude Code with these MCP servers and keys. Nothing starts them.
#[cfg(all(feature = "claude", feature = "codex"))]
fn with_servers(root: &Path, [codex, claude]: [&Value; 2], keys: &[[&str; 3]]) -> Arc<Core> {
    let home = Home::open(root.join(".arco"), root.into()).unwrap();
    for [server, variable, key] in keys {
        crate::service_keys::ServiceKeys::in_folder(home.root())
            .set(&crate::mcp::owner(server), variable, Some(key))
            .unwrap();
    }
    let missing = root.join("missing.exe");
    let config = json!({"agents": {
        "codex": {"enabled": true, "binaryPath": missing, "env": {"CODEX_HOME": root},
            "mcpServers": codex},
        "claude": {"enabled": true, "binaryPath": missing, "env": {"CLAUDE_CONFIG_DIR": root},
            "mcpServers": claude},
    }});
    let (settings, ()) = home.update_settings(config, |_, _| Ok(())).unwrap();
    let registry = Registry::from_settings(&settings, home.root()).unwrap();
    Core::new(home, registry)
}

#[cfg(all(feature = "claude", feature = "codex"))]
async fn save_servers(core: &Core, agent: &str, servers: Value) -> Result<()> {
    let patch = json!({"agents": {agent: {"mcpServers": servers}}});
    let saved = core.update_settings(SettingsUpdateParams { patch }).await;
    saved.map(drop)
}

#[cfg(all(feature = "claude", feature = "codex"))]
async fn save_key(core: &Core, server: &str, variable: &str, key: &str) -> Result<()> {
    let keys = [(variable.to_owned(), key.to_owned())].into();
    let server = server.into();
    let saved = core.set_mcp_keys(McpKeysParams { server, keys }).await;
    saved.map(drop)
}

/// Codex hands a program only variables of its own environment.
#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn two_servers_of_codex_never_get_the_key_of_the_other() {
    let root = tempfile::tempdir().unwrap();
    let server = |name: &str, on: bool, variable: &str| json!({"name": name, "enabled": on, "command": "npx", "envVars": [variable]});
    let (one, two) = (
        server("one", true, "API_KEY"),
        server("two", true, "API_KEY"),
    );
    let none = json!([]);
    let core = with_servers(root.path(), [&json!([one]), &none], &[]);
    let refused = |saved: Result<()>, names: &[&str]| {
        let error = saved.unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest);
        let named = names.iter().all(|name| error.message.contains(name));
        assert!(named && !error.message.contains("key-"), "{error}");
    };
    let both = ["\"one\"", "\"two\"", "API_KEY"];
    save_key(&core, "one", "API_KEY", "key-1").await.unwrap();
    // The key of a new server comes before the server does.
    save_key(&core, "two", "API_KEY", "key-2").await.unwrap();
    refused(save_servers(&core, "codex", json!([one, two])).await, &both);
    let kept = core.home.settings().agents["codex"].mcp_servers.clone();
    assert_eq!(kept.unwrap().len(), 1);
    // Claude Code can give each its own.
    save_servers(&core, "claude", json!([one, two]))
        .await
        .unwrap();
    let off = server("two", false, "API_KEY");
    save_servers(&core, "codex", json!([one, off]))
        .await
        .unwrap();
    refused(save_servers(&core, "codex", json!([one, two])).await, &both);
    save_key(&core, "two", "API_KEY", "key-1").await.unwrap();
    save_servers(&core, "codex", json!([one, two]))
        .await
        .unwrap();
    // Neither another key nor none, and the one that was there stays.
    for key in ["key-2", ""] {
        refused(save_key(&core, "two", "API_KEY", key).await, &both);
        let kept = crate::mcp::stored_key(core.home.root(), "two", "API_KEY");
        assert_eq!(kept.as_deref(), Some("key-1"));
    }

    // Codex reads these itself.
    let own = json!([server("own", true, "CODEX_HOME")]);
    save_servers(&core, "codex", own).await.unwrap();
    let names = ["\"own\"", "CODEX_HOME"];
    refused(save_key(&core, "own", "CODEX_HOME", "key-3").await, &names);
}

/// The files can come from an earlier version.
#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn arco_starts_with_servers_that_cannot_get_their_keys() {
    let root = tempfile::tempdir().unwrap();
    let server = |name: &str, on: bool| json!({"name": name, "enabled": on, "command": "npx", "envVars": [name.trim_end_matches(char::is_numeric)]});
    let servers = |on: [bool; 4]| {
        let names = ["a1", "a2", "b1", "b2"].into_iter().zip(on);
        json!(names.map(|(name, on)| server(name, on)).collect::<Vec<_>>())
    };
    let keys = [
        ["a1", "a", "key-1"],
        ["a2", "a", "key-2"],
        ["b1", "b", "key-3"],
    ];
    let core = with_servers(root.path(), [&servers([true; 4]), &json!([])], &keys);
    let log = std::fs::read_to_string(core.home.root().join("logs/core.log")).unwrap();
    for pair in ["\"a1\" and \"a2\"", "\"b1\" and \"b2\""] {
        assert_eq!(log.lines().filter(|line| line.contains(pair)).count(), 1);
    }
    assert!(!log.contains("key-"));
    // Everything else can still change, and one pair is put right after the other.
    let patch = json!({"agents": {"codex": {"extraArgs": ["--search"]}}});
    let changed = core.update_settings(SettingsUpdateParams { patch }).await;
    changed.unwrap();
    let first = servers([true, false, true, true]);
    save_servers(&core, "codex", first).await.unwrap();
    save_key(&core, "b2", "b", "key-3").await.unwrap();
    assert!(
        save_servers(&core, "codex", servers([true; 4]))
            .await
            .is_err()
    );
}

#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn the_keys_of_a_server_go_with_the_last_agent_that_had_it() {
    let root = tempfile::tempdir().unwrap();
    let docs = |on: bool| json!([{"name": "Docs", "enabled": on, "command": "docs", "envVars": ["DOCS_KEY"]}]);
    let keys = [["docs", "DOCS_KEY", "one"], ["new", "NEW_KEY", "two"]];
    let core = with_servers(root.path(), [&docs(true), &docs(true)], &keys);
    let kept = |server: &str| core.mcp_keys().stored.contains_key(server);
    save_servers(&core, "codex", json!([])).await.unwrap();
    assert!(kept("docs"));
    save_servers(&core, "claude", docs(false)).await.unwrap();
    assert!(kept("docs"));
    save_servers(&core, "claude", json!([])).await.unwrap();
    assert!(!kept("docs"));
    // Its server can still be on the way.
    assert!(kept("new"));
    // A client that also removes them hears of no problem.
    save_key(&core, "Docs", "DOCS_KEY", "").await.unwrap();
    assert!(!kept("docs"));
}

/// A client names the server to check, and with it any program.
#[cfg(all(feature = "claude", feature = "codex"))]
#[tokio::test]
async fn a_check_gives_a_key_to_no_other_server() {
    let root = tempfile::tempdir().unwrap();
    let (command, args) = if cfg!(windows) {
        let print = "[Console]::Error.WriteLine($env:ARCO_TEST_CHECK_KEY)";
        ("powershell", vec!["-NoProfile", "-Command", print])
    } else {
        ("sh", vec!["-c", "echo \"$ARCO_TEST_CHECK_KEY\" >&2"])
    };
    let server = McpServer {
        name: "docs".into(),
        command: command.into(),
        args: args.into_iter().map(Into::into).collect(),
        env_vars: vec!["ARCO_TEST_CHECK_KEY".into()],
        enabled: true,
        ..McpServer::default()
    };
    let keys = [["docs", "ARCO_TEST_CHECK_KEY", "secret"]];
    let core = with_servers(root.path(), [&json!([]), &json!([server])], &keys);
    let check = async |server: McpServer| {
        let checked = core.check_mcp(McpCheckParams { server }).await.unwrap();
        checked.failure.unwrap()
    };
    // The one in the settings, whether or not it is switched on.
    let same = McpServer {
        name: "Docs".into(),
        enabled: false,
        ..server.clone()
    };
    for server in [server.clone(), same] {
        assert_eq!(check(server).await, McpFailure::Closed("secret".into()));
    }
    let mut args = server.args.clone();
    args.push("more".into());
    let (command, url) = (String::new(), "http://127.0.0.1:9/mcp".into());
    for other in [
        McpServer {
            args,
            ..server.clone()
        },
        McpServer {
            command: "git".into(),
            ..server.clone()
        },
        McpServer {
            name: "docs".into(),
            url,
            command,
            bearer_env: "ARCO_TEST_CHECK_KEY".into(),
            ..McpServer::default()
        },
    ] {
        let missing = McpFailure::MissingKey("ARCO_TEST_CHECK_KEY".into());
        assert_eq!(check(other).await, missing);
    }
}
