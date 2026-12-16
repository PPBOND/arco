use super::*;

#[cfg(feature = "acp")]
#[tokio::test]
async fn settings_add_and_remove_custom_agents_without_restart() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut events = core.events.subscribe();
    let command = root.path().join("missing-custom-agent");
    let patch = json!({
        "agents": {
            "codex": {"enabled": false}, "claude": {"enabled": false},
            "devin": {"enabled": false}, "antigravity": {"enabled": false},
            "kiro": {"enabled": false}
        },
        "customAcpAgents": [{"id": "custom", "name": "Custom", "command": command}]
    });
    core.update_settings(SettingsUpdateParams { patch })
        .await
        .unwrap();
    assert!(core.registry().get("custom").is_ok());
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::AgentsUpdated { agents }
            if agents.iter().any(|agent| agent.id == "custom")));
    core.update_settings(SettingsUpdateParams {
        patch: json!({"customAcpAgents": []}),
    })
    .await
    .unwrap();
    assert!(core.registry().get("custom").is_err());
    let event = events.recv().await.unwrap();
    assert!(matches!(&*event, ServerEvent::AgentsUpdated { agents }
            if agents.iter().all(|agent| agent.id != "custom")));
}

#[cfg(feature = "acp")]
#[test]
fn normalize_agent_options_adds_antigravity_turbo_once() {
    let make_mode = || arco_proto::ConfigOption {
        id: "mode".into(),
        name: "Mode".into(),
        description: None,
        category: arco_proto::ConfigCategory::Mode,
        current_value: "auto".into(),
        choices: ["default", "accept-edits", "auto", "plan"]
            .into_iter()
            .map(|value| arco_proto::ConfigChoice {
                value: value.into(),
                name: value.into(),
                description: None,
                group: None,
                danger: false,
            })
            .collect(),
    };

    let mut antigravity = vec![make_mode()];
    normalize_agent_options("antigravity", &mut antigravity);
    normalize_agent_options("antigravity", &mut antigravity);
    let turbo_choices: Vec<_> = antigravity[0]
        .choices
        .iter()
        .filter(|choice| choice.value == "turbo")
        .collect();
    assert_eq!(turbo_choices.len(), 1);
    assert!(turbo_choices[0].danger);

    for other in ["devin", "kiro"] {
        let mut options = vec![make_mode()];
        normalize_agent_options(other, &mut options);
        assert!(
            options[0]
                .choices
                .iter()
                .all(|choice| choice.value != "turbo")
        );
    }
}

#[test]
fn archive_wakes_on_new_activity_and_returns_archived_ids() {
    let root = tempfile::tempdir().unwrap();
    let project = files::normalize(root.path());
    let cwd = project.to_string_lossy().into_owned();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let make = |updated_at: i64| {
        summary(
            "claude",
            SessionRecord {
                native_id: "smart-archive".into(),
                title: "Smart archive".into(),
                preview: None,
                cwd: Some(project.clone()),
                created_at: Some(10),
                updated_at,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        )
    };
    let initial = make(100);
    archive_initial(&core, initial, &cwd);
    let needle = || {
        core.search(arco_proto::rpc::SearchParams {
            interactive: None,
            titles_only: None,
            query: "needleword".into(),
            limit: None,
            include_hidden: None,
            include_internal: None,
        })
        .unwrap()
        .hits
        .into_iter()
        .map(|hit| hit.thread.archived)
        .collect::<Vec<_>>()
    };
    assert_eq!(needle(), vec![true]);

    let woken = make(200);
    verify_wakeup(&core, &woken);
    assert_eq!(needle(), vec![false]);

    let rebatch = core
        .archive_project_threads(ProjectAddParams { path: cwd })
        .unwrap();
    assert_eq!(rebatch.archived_count, 1);
    assert!(core.overlay(woken).archived);
}

fn archive_initial(
    core: &Arc<crate::service::Core>,
    initial: arco_proto::ThreadSummary,
    cwd: &str,
) {
    core.store
        .index(
            &initial,
            Some("m1"),
            &crate::links::Projection {
                messages: vec![crate::links::IndexedMessage {
                    item_id: "m1".into(),
                    text: "needleword".into(),
                }],
                prompt: Some("needleword".into()),
                calls: Vec::new(),
            },
            &initial.title,
        )
        .unwrap();

    let batch = core
        .archive_project_threads(ProjectAddParams {
            path: cwd.to_owned(),
        })
        .unwrap();
    assert_eq!(batch.archived_count, 1);
    assert_eq!(batch.archived_thread_ids, vec![initial.id.clone()]);
    assert!(core.overlay(initial.clone()).archived);
    assert!(
        core.threads(ThreadsListParams::default())
            .unwrap()
            .threads
            .is_empty()
    );
}

fn verify_wakeup(core: &Arc<crate::service::Core>, woken: &arco_proto::ThreadSummary) {
    core.store.mark(woken, None, "m2", &woken.title).unwrap();
    assert!(!core.overlay(woken.clone()).archived);
    assert_eq!(
        core.threads(ThreadsListParams::default())
            .unwrap()
            .threads
            .len(),
        1
    );
}

#[test]
fn search_follows_list_visibility_and_weights_archived_down() {
    let root = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let path = root.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        files::normalize(&path)
    };
    let project = folder("project");
    let nested = folder("project/nested");
    let shelf = folder("shelf");
    let automated = folder("automated");
    let faint = folder("faint");
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let add = |native: &str, cwd: &std::path::PathBuf, internal: bool, text: &str| {
        let thread = summary(
            "claude",
            SessionRecord {
                native_id: native.into(),
                title: native.into(),
                preview: None,
                cwd: Some(cwd.clone()),
                created_at: Some(10),
                updated_at: 100,
                source: ThreadSource::Cli,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal,
            },
        );
        core.store
            .index(
                &thread,
                Some("m"),
                &crate::links::Projection {
                    messages: vec![crate::links::IndexedMessage {
                        item_id: format!("{native}:m"),
                        text: text.into(),
                    }],
                    prompt: Some(text.into()),
                    calls: Vec::new(),
                },
                &thread.title,
            )
            .unwrap();
    };
    let passing = format!("{} needleword", "filler ".repeat(60));
    add("shelved", &shelf, false, "needleword");
    add("top", &project, false, "needleword");
    add("nested", &nested, false, "needleword");
    add("automated", &automated, true, "needleword");
    add("faint", &faint, false, &passing);
    check_archive_visibility(core, shelf, project)
}

fn check_archive_visibility(core: Arc<crate::service::Core>, shelf: PathBuf, project: PathBuf) {
    core.archive_project_threads(ProjectAddParams {
        path: shelf.to_string_lossy().into_owned(),
    })
    .unwrap();
    let search = |include_hidden: bool, include_internal: bool| {
        core.search(arco_proto::rpc::SearchParams {
            interactive: None,
            titles_only: None,
            query: "needleword".into(),
            limit: None,
            include_hidden: Some(include_hidden),
            include_internal: Some(include_internal),
        })
        .unwrap()
        .hits
        .into_iter()
        .map(|hit| (hit.thread.native_id, hit.thread.archived))
        .collect::<Vec<_>>()
    };
    let hit = |native: &str, archived: bool| (native.to_owned(), archived);

    let found = search(false, false);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found[..2].contains(&hit("top", false)) && found[..2].contains(&hit("nested", false)));
    assert_eq!(
        found[2..],
        [hit("shelved", true), hit("faint", false)],
        "an archived match ranks below an equal one but above a much weaker one"
    );
    assert!(search(false, true).contains(&hit("automated", false)));

    core.update_project(ProjectUpdateParams {
        path: project.to_string_lossy().into_owned(),
        name: None,
        pinned: None,
        hidden: Some(true),
    })
    .unwrap();
    let found = search(false, false);
    assert!(!found.contains(&hit("top", false)), "{found:?}");
    assert!(found.contains(&hit("nested", false)), "{found:?}");
    assert!(search(true, false).contains(&hit("top", false)));
}

#[test]
fn cached_options_drop_other_versions_and_stay_bounded() {
    let empty = || AgentOptionsResult {
        options: Vec::new(),
        commands: Vec::new(),
        needs_session: false,
    };
    let key = |agent: &str, version: &str, cwd: usize| {
        option_key(
            agent,
            Some(version),
            Some(Path::new(&format!("/p{cwd}"))),
            &BTreeMap::new(),
        )
        .unwrap()
    };
    let mut cache = BTreeMap::new();
    cache_options(&mut cache, key("codex", "1", 0), empty());
    cache_options(&mut cache, key("claude", "1", 0), empty());
    cache_options(&mut cache, key("codex", "2", 1), empty());
    assert!(!cache.contains_key(&key("codex", "1", 0)));
    assert!(cache.contains_key(&key("claude", "1", 0)));
    for cwd in 0..CACHED_OPTIONS + 10 {
        cache_options(&mut cache, key("codex", "2", cwd), empty());
    }
    assert_eq!(cache.len(), CACHED_OPTIONS);
    assert!(cache.contains_key(&key("codex", "2", CACHED_OPTIONS + 9)));
}

#[tokio::test]
async fn install_update_blocks_active_work_unless_forced() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    core.set_updater(Arc::new(StubUpdater));

    let idle_res = core
        .install_update(UpdateInstallParams::default())
        .await
        .unwrap();
    assert!(idle_res.restarting);

    core.sessions
        .insert_test_status(&core, "t-run", ThreadStatus::Running);
    let blocked = core
        .install_update(UpdateInstallParams::default())
        .await
        .unwrap_err();
    assert_eq!(blocked.code, ErrorCode::BackgroundWork);

    let forced = core
        .install_update(UpdateInstallParams { force: Some(true) })
        .await
        .unwrap();
    assert!(forced.restarting);
}
