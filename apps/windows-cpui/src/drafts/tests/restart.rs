use super::*;

#[test]
fn restart_resolves_the_active_member_once_and_does_not_steal_navigation() {
    use crate::application::Pending;
    let mut app = Conversation::default();
    app.product.host.visible = true;
    app.product.connected = true;
    app.product.ready = true;
    app.restoring_thread = true;
    app.product
        .pending
        .insert(13, Pending::RestoreLast("codex:saved".into()));
    app.receive_reply(13, serde_json::json!("claude:active"));
    assert_eq!(app.selected, "claude:active");
    assert!(app.restoring_thread);
    app.open("codex:manual".into());
    app.product
        .pending
        .insert(14, Pending::RestoreLast("codex:saved".into()));
    app.receive_reply(14, serde_json::json!("claude:stale"));
    assert_eq!(app.selected, "codex:manual");
}

#[test]
fn restart_keeps_the_latest_open_even_if_new_is_clicked_before_the_next_frame() {
    let home = Fixture::new();
    {
        let (mut app, _) = startup(&home.0);
        app.open("codex:resume".into());
        opened(&mut app, "codex:resume");
        app.new_thread(None);
        app.poll_drafts(cpui::Waker::new(|| {}));
    }
    let (mut app, _) = startup(&home.0);
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:resume");
}

#[test]
fn restart_opens_the_last_main_thread_once_even_outside_the_first_page() {
    use crate::backend::Command as Request;
    let home = Fixture::new();
    let id = "codex-0123456789abcdef:项目:session";
    {
        let (mut app, _requests) = startup(&home.0);
        app.restore_last_thread();
        assert!(app.selected.is_empty());
        app.open("claude:first".into());
        opened(&mut app, "claude:first");
        app.open(id.into());
        opened(&mut app, id);
        app.child.id = "codex:inspector".into();
        app.product.settings_page = Some("general".into());
        app.poll_drafts(cpui::Waker::new(|| {}));
    }
    assert_eq!(read_last_thread(&home.0).as_deref(), Some(id));
    assert!(load(&home.0).unwrap().drafts.is_empty());
    let (mut app, mut requests) = startup(&home.0);
    app.product.host.visible = false;
    app.restore_last_thread();
    app.product.host.visible = true;
    app.product.ready = false;
    app.restore_last_thread();
    assert!(app.selected.is_empty());
    app.product.ready = true;
    app.restore_last_thread();
    app.restore_last_thread();
    let mut opened_ids = Vec::new();
    while let Ok(command) = requests.try_recv() {
        match command {
            Request::Open(_, target) => opened_ids.push(target),
            Request::Subscriptions(_) => (),
            _ => panic!("restoring a selection should only subscribe and open"),
        }
    }
    assert_eq!(opened_ids, [id]);
    opened(&mut app, id);
    assert!(app.snapshot_ready);
    assert_eq!(app.product.thread.as_ref().unwrap().id, id);
    assert!(app.product.catalogue.ids.contains_key(id));
    assert!(!app.restoring_thread);
    app.new_thread(None);
    app.poll_drafts(cpui::Waker::new(|| {}));
    drop(app);
    assert_eq!(read_last_thread(&home.0).as_deref(), Some(id));
}

#[test]
fn restart_yields_to_explicit_navigation_and_ignores_stale_failures() {
    use crate::backend::Update;
    let home = Fixture::new();
    save_last_thread(&home.0, "claude:old").unwrap();
    let (mut app, _requests) = startup(&home.0);
    app.open("codex:notification".into());
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:notification");
    drop(app);
    let (mut app, _requests) = startup(&home.0);
    app.restore_last_thread();
    let previous = app.generation;
    app.open("codex:user".into());
    app.update_model(Update::ThreadFailed(
        previous,
        "not_found".into(),
        "gone".into(),
    ));
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:user");
    assert!(app.opening);
    assert!(app.status.is_empty());
}

#[test]
fn restart_clears_a_deleted_selection_but_keeps_transient_failures() {
    use crate::backend::Update;
    let home = Fixture::new();
    let id = "antigravity:past";
    save_last_thread(&home.0, id).unwrap();
    {
        let (mut app, _requests) = startup(&home.0);
        app.restore_last_thread();
        app.update_model(Update::ThreadFailed(
            app.generation,
            "busy".into(),
            "Retry later".into(),
        ));
        app.poll_drafts(cpui::Waker::new(|| {}));
        assert_eq!(app.open_error.as_deref(), Some("Retry later"));
    }
    let (mut app, _requests) = startup(&home.0);
    app.restore_last_thread();
    assert_eq!(app.selected, id);
    app.update_model(Update::ThreadFailed(
        app.generation,
        "not_found".into(),
        "gone".into(),
    ));
    app.poll_drafts(cpui::Waker::new(|| {}));
    assert!(app.selected.is_empty() && !app.product.new_thread_open);
    assert!(app.status.is_empty() && app.open_error.is_none());
    drop(app);
    let (mut next, _requests) = startup(&home.0);
    next.restore_last_thread();
    assert!(next.selected.is_empty());
}

#[test]
fn invalid_last_thread_does_not_block_real_drafts() {
    let home = Fixture::new();
    save(
        &home.0,
        "codex:valid",
        &Saved {
            text: "unsent".into(),
            ..Default::default()
        },
        1,
    )
    .unwrap();
    for bad in ["", "not-an-id", ":missing-agent", "a:", "bad:\nline"] {
        fs::write(home.0.join(LAST_THREAD), bad).unwrap();
        let state = load(&home.0).unwrap();
        assert!(state.last_thread.is_empty());
        assert_eq!(state.drafts["codex:valid"].text, "unsent");
        assert!(state.blocked.is_empty());
    }
}

#[cfg(windows)]
#[test]
fn restart_prepares_a_hidden_paired_computer_but_not_a_hidden_local_window() {
    let home = Fixture::new();
    save_last_thread(&home.0, "codex:paired").unwrap();
    let (mut app, mut commands) = startup(&home.0);
    app.product.host.visible = false;
    app.restore_last_thread();
    assert!(app.selected.is_empty());
    let mut guest = Conversation::sample_computer("test", "remote", &home.0, app);
    guest.restore_last_thread();
    assert_eq!(guest.selected, "codex:paired");
    guest.product.host.visible = true;
    guest.restore_last_thread();
    let mut opens = 0;
    while let Ok(command) = commands.try_recv() {
        if matches!(command, crate::backend::Command::Open(..)) {
            opens += 1;
        }
    }
    assert_eq!(opens, 1);
}

#[test]
fn foreground_restart_opens_before_the_window_is_shown_even_when_drafts_arrive_late() {
    use crate::backend::Command as Request;
    let home = Fixture::new();
    let (mut app, mut requests) = startup(&home.0);
    app.product.host.visible = false;
    app.foreground_launch = true;
    app.product.composer.drafts.loaded = false;
    app.initial_preferences(serde_json::json!({"prefs":{"unreadCompleted":{"codex:recent":true}}}));
    assert!(app.selected.is_empty());
    app.draft_reply(Reply::Loaded(Load {
        last_thread: "codex:recent".into(),
        ..Default::default()
    }));
    assert_eq!(app.selected, "codex:recent");
    assert!(!app.product.host.visible);
    app.sync_notices();
    assert_eq!(app.product.prefs["unreadCompleted"]["codex:recent"], true);
    app.product.host.visible = true;
    app.restore_last_thread();
    let mut opens = 0;
    let mut listed = false;
    while let Ok(command) = requests.try_recv() {
        match command {
            Request::Open(_, _) => opens += 1,
            Request::Catalog(_) => {
                assert_eq!(opens, 1);
                listed = true;
            }
            _ => {}
        }
    }
    assert!(listed);
    assert_eq!(opens, 1);
}

#[test]
fn restart_uses_embedded_preferences_and_opens_once_before_background_services() {
    use crate::backend::{Command as Request, Update};
    let home = Fixture::new();
    save_last_thread(&home.0, "codex:recent").unwrap();
    let (mut app, mut commands) = startup(&home.0);
    app.foreground_launch = true;
    app.product.host.visible = false;
    app.product.ready = false;
    app.product.connected = false;
    let info = arco_proto::rpc::AppInfo {
        version: "1".into(),
        protocol_version: arco_proto::PROTOCOL_VERSION,
        platform: "windows".into(),
        hostname: "local".into(),
        home_dir: "C:/fixture".into(),
        data_dir: "C:/fixture/.arco".into(),
        remote_client: false,
        content_connections: false,
        relay_actions_v1: false,
    };
    app.update_model(Update::DesktopReady(
        info,
        serde_json::json!({"prefs":{"language":"zh"}}),
    ));
    app.restore_last_thread();
    assert_eq!(app.product.prefs["language"], "zh");
    assert_eq!(app.selected, "codex:recent");
    let mut opens = 0;
    while let Ok(command) = commands.try_recv() {
        match command {
            Request::Open(_, id) => {
                assert_eq!(id, "codex:recent");
                opens += 1;
            }
            Request::Catalog(_) | Request::Rpc(_, "agents.list" | "settings.get", _) => {
                assert_eq!(opens, 1)
            }
            Request::Rpc(_, "prefs.get", _) => panic!("repeated local preference fetch"),
            _ => {}
        }
    }
    assert_eq!(opens, 1);
}
