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
fn restart_falls_back_once_when_the_lookup_times_out_on_a_live_connection() {
    let mut app = Conversation::default();
    app.product.host.visible = true;
    app.product.connected = true;
    app.product.ready = true;
    app.restoring_thread = true;
    app.product.pending.insert(
        13,
        crate::application::Pending::RestoreLast("codex:saved".into()),
    );
    app.reject_reply(13, "delivery_unknown".into(), "timed out".into());
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:saved");
    assert_eq!(app.generation, 1);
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

/// Where the open conversations stand, with the one that has the focus marked.
fn arranged(app: &mut Conversation) -> Vec<String> {
    let focused = app.selected.clone();
    let mut open = Vec::new();
    app.each_pane(|view| open.push(view.selected.clone()));
    open.sort();
    for thread in &mut open {
        if *thread == focused {
            thread.push('*');
        }
    }
    open
}

#[test]
fn restart_shows_the_conversations_of_a_split_window_again() {
    use crate::backend::Command as Request;
    let home = Fixture::new();
    let wake = || cpui::Waker::new(|| {});
    let opens = |requests: &mut tokio::sync::mpsc::UnboundedReceiver<Request>| {
        let mut opens = Vec::new();
        while let Ok(command) = requests.try_recv() {
            if let Request::Open(generation, thread) = command {
                opens.push((generation, thread));
            }
        }
        opens
    };
    {
        let (mut app, _requests) = startup(&home.0);
        app.open("codex:one".into());
        opened(&mut app, "codex:one");
        for thread in ["claude:two", "codex:three"] {
            app.open_beside(thread.into());
            opened(&mut app, thread);
        }
        app.open("claude:two".into());
        app.poll_drafts(wake());
    }
    let (mut app, mut requests) = startup(&home.0);
    app.restore_last_thread();
    app.return_split();
    // The one with the focus is read first.
    let first = opens(&mut requests);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].1, "claude:two");
    opened(&mut app, "claude:two");
    app.return_split();
    let shown = ["claude:two*", "codex:one", "codex:three"];
    assert_eq!(arranged(&mut app), shown);
    let rest = opens(&mut requests);
    assert_eq!(rest.len(), 2);
    app.poll_drafts(wake());
    assert_eq!(load(&home.0).unwrap().split, app.changed_layout_for_test());

    // One of them is gone by now.
    let gone = rest.iter().find(|(_, thread)| thread == "codex:three");
    let gone = crate::backend::Update::ThreadFailed(gone.unwrap().0, "not_found".into(), "".into());
    app.deliver(gone);
    assert_eq!(arranged(&mut app), ["claude:two*", "codex:one"]);
    app.close_split_of("codex:one");
    app.poll_drafts(wake());
    drop(app);
    assert!(load(&home.0).unwrap().split.is_none());

    // The user has gone elsewhere before the others were back.
    let (mut app, _requests) = startup(&home.0);
    app.open("codex:one".into());
    app.open_beside("claude:two".into());
    app.poll_drafts(wake());
    drop(app);
    let (mut app, _requests) = startup(&home.0);
    app.restore_last_thread();
    app.open("codex:chosen".into());
    opened(&mut app, "codex:chosen");
    app.return_split();
    assert_eq!(arranged(&mut app), ["codex:chosen*"]);

    // The page of a new conversation had the focus, in the place of another one.
    let (mut app, _requests) = startup(&home.0);
    app.open("codex:one".into());
    opened(&mut app, "codex:one");
    for thread in ["claude:two", "codex:three"] {
        app.open_beside(thread.into());
        opened(&mut app, thread);
    }
    app.poll_drafts(wake());
    app.new_thread(None);
    app.poll_drafts(wake());
    drop(app);
    let (mut app, _requests) = startup(&home.0);
    app.restore_last_thread();
    let first = app.selected.clone();
    opened(&mut app, &first);
    app.return_split();
    let shown: Vec<_> = arranged(&mut app);
    let shown: Vec<_> = shown.iter().map(|id| id.trim_end_matches('*')).collect();
    assert_eq!(shown, ["claude:two", "codex:one"]);

    // The first one is read twice, because its file had grown since it was indexed.
    let (mut app, _requests) = startup(&home.0);
    app.restore_last_thread();
    app.reopen();
    app.return_split();
    assert_eq!(arranged(&mut app).len(), 1);
    let first = app.selected.clone();
    opened(&mut app, &first);
    app.return_split();
    assert_eq!(arranged(&mut app).len(), 2);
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
fn failed_draft_load_releases_the_catalogue_on_startup_and_reconnect() {
    use crate::backend::{Backend, Command as Request, Update};
    use serde_json::json;

    for (reconnect, fail_offline) in [(false, false), (true, false), (true, true)] {
        let mut app = Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        let _writes = recording_writer(&mut app);
        app.product.composer.drafts.loaded = false;
        app.product.connected = true;
        let prefs = json!({"prefs":{}});
        let failed = || Reply::LoadStatus("unavailable".into());
        app.initial_preferences(prefs.clone());
        assert!(app.product.catalogue.again && !app.catalog_pending);
        if reconnect {
            app.update_model(Update::Disconnected("offline".into()));
            if fail_offline {
                app.draft_reply(failed());
                assert!(app.product.catalogue.again && !app.catalog_pending);
            }
            let info = serde_json::from_value(json!({
                "version":"1", "protocolVersion":arco_proto::PROTOCOL_VERSION,
                "platform":"windows", "hostname":"fixture", "homeDir":"", "dataDir":"",
                "remoteClient":true
            }))
            .unwrap();
            app.update_model(Update::Connected(info));
            let id = std::iter::from_fn(|| commands.try_recv().ok())
                .find_map(|request| match request {
                    Request::Rpc(id, "prefs.get", _) => Some(id),
                    Request::Catalog(_) => panic!("listed before preferences"),
                    _ => None,
                })
                .unwrap();
            app.receive_reply(id, prefs);
        }
        if !fail_offline {
            assert!(app.drafts_loading() && !app.catalog_pending);
            app.draft_reply(failed());
        }
        app.draft_reply(failed());
        assert!(app.drafts_send_blocked("codex:a") && app.draft_error().is_some());
        assert!(app.catalog_pending && !app.product.catalogue.again);
        let requests = std::iter::from_fn(|| commands.try_recv().ok());
        let listed = requests
            .filter(|r| matches!(r, Request::Catalog(_)))
            .count();
        assert_eq!(listed, 1);
    }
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
        full_access: true,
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

#[test]
fn restart_keeps_places_until_the_whole_split_is_back() {
    use crate::reading::{Place, Spot};
    let home = Fixture::new();
    let place = Place {
        spot: Spot::Past(18, 7, 2),
        above: 12.,
    };
    {
        let (mut app, _requests) = startup(&home.0);
        app.open("codex:one".into());
        opened(&mut app, "codex:one");
        app.open_beside("codex:two".into());
        opened(&mut app, "codex:two");
        app.bookmarks.insert("codex:one".into(), place);
    }
    let (mut app, _requests) = startup(&home.0);
    app.update_model(crate::backend::Update::Disconnected("offline".into()));
    app.remember_places(true);
    assert_eq!(app.product.composer.drafts.places["codex:one"], place);
    app.product.connected = true;
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:two");
    app.remember_places(true);
    drop(app);
    assert_eq!(load(&home.0).unwrap().places["codex:one"], place);
}

#[test]
fn restart_returns_to_the_place_in_an_earlier_session() {
    use crate::reading::{Place, Spot};
    let home = Fixture::new();
    let place = Place {
        spot: Spot::Past(18, 7, 2),
        above: 12.,
    };
    // Before, a message of an earlier session had no parts.
    let older = r#"{"spot":{"Past":[18,7]},"above":12.0}"#;
    let older: Place = serde_json::from_str(older).unwrap();
    assert_eq!((older.spot, older.above), (Spot::Past(18, 7, 0), 12.));
    {
        let (mut app, _) = startup(&home.0);
        app.open("codex:resume".into());
        opened(&mut app, "codex:resume");
        app.bookmarks.insert("codex:resume".into(), place);
        app.bookmarks.insert("codex:closed".into(), place);
    }
    let (mut app, _) = startup(&home.0);
    app.restore_last_thread();
    assert_eq!(app.selected, "codex:resume");
    assert_eq!(app.restore, Some(place));
    assert!(!app.bookmarks.contains_key("codex:closed"));
    opened(&mut app, "codex:resume");
    // One in the open session is not kept: that opens at its newest message.
    app.restore = None;
    app.bookmarks
        .insert("codex:resume".into(), Place::item(3, 0, 0.));
    drop(app);
    let (mut app, _) = startup(&home.0);
    app.restore_last_thread();
    assert_eq!(app.restore, None);
}
