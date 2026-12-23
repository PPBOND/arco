use super::*;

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
