use super::*;
use crate::{Backend, Update, document::Block, reading::Place};
use arco_proto::{Item, ItemKind, ThreadEvent, rpc::ThreadOpenResult};

fn item(ordinal: u64, text: &str) -> Item {
    Item {
        id: format!("message-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![arco_proto::ContentBlock::Text { text: text.into() }]),
    }
}

fn fixture() -> (Conversation, tokio::sync::mpsc::UnboundedReceiver<Command>) {
    let mut app = crate::render_tests::conversation_fixture();
    app.selected.clear();
    app.clear_session_snapshot();
    app.product.thread = None;
    app.product.connected = true;
    let template = app.catalog[0].clone();
    for name in ["a", "b", "c"] {
        let mut thread = template.clone();
        thread.id = name.into();
        thread.title = name.into();
        app.upsert(vec![thread]);
    }
    let (backend, commands) = Backend::recording();
    app.backend = Some(backend);
    (app, commands)
}

fn snapshot(app: &Conversation, items: Vec<Item>, seq: u64) -> ThreadOpenResult {
    ThreadOpenResult {
        thread: app.product.thread.clone().unwrap(),
        items,
        has_more: true,
        seq,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
        pending_requests: vec![],
    }
}

fn load(app: &mut Conversation, id: &str, text: &str) {
    app.open(id.into());
    let result = snapshot(app, vec![item(201, text)], 41);
    app.update_model(Update::opened(app.generation, result));
    app.finish_history_for_test();
    assert!(app.snapshot_ready && !app.opening);
}

fn drain(commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> Vec<Command> {
    let mut result = Vec::new();
    while let Ok(command) = commands.try_recv() {
        result.push(command);
    }
    result
}

fn contents(app: &Conversation) -> Vec<&str> {
    app.timeline
        .rows
        .iter()
        .filter_map(|row| match row.block.content() {
            Block::User(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
#[ignore = "time UI delivery of shared item replacements while another thread is open"]
fn perf_inactive_items() {
    use std::{sync::Arc, time::Instant};
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "A");
    load(&mut app, "b", "B");
    drain(&mut commands);
    let mut times = Vec::new();
    for round in 0..6 {
        // The core's replay log keeps its own reference to each event.
        let events: Vec<_> = (0..64)
            .map(|i| {
                let seq = 42 + round * 64 + i;
                let mut answer = item(201, "");
                answer.kind = ItemKind::AgentMessage {
                    text: "x".repeat(128 * 1024),
                    streaming: true,
                };
                Arc::new(arco_proto::rpc::ServerEvent::Thread {
                    thread_id: "a".into(),
                    seq,
                    event: ThreadEvent::ItemUpdated { item: answer },
                })
            })
            .collect();
        let start = Instant::now();
        for event in &events {
            app.deliver(Update::Event(event.clone()));
        }
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        if round != 0 {
            times.push(elapsed);
        }
        assert_eq!(contents(&app), ["B"]);
    }
    app.open("a".into());
    assert!(app.opening);
    assert_eq!(opens(&drain(&mut commands)), 1);
    println!("INACTIVE {times:?}");
}

#[test]
fn rotating_short_threads_uses_snapshots_without_another_open() {
    let (mut app, mut commands) = fixture();
    for id in ["d", "e", "f"] {
        let mut thread = app.catalog[0].clone();
        thread.id = id.into();
        app.upsert(vec![thread]);
    }
    let ids = ["a", "b", "c", "d", "e", "f"];
    for id in ids {
        load(&mut app, id, id);
    }
    drain(&mut commands);
    for id in ids {
        app.open(id.into());
        assert!(app.snapshot_ready && !app.opening);
        assert_eq!(contents(&app), [id]);
        assert_eq!(app.recent.ids().count(), ids.len() - 1);
    }
    assert!(
        !drain(&mut commands)
            .iter()
            .any(|cmd| matches!(cmd, Command::Open(..)))
    );
}

#[test]
fn oversized_session_restores_a_page_and_only_an_anchor_inside_that_page() {
    for (items, expected, anchor) in [(450, 1, None), (650, 601, Some(632)), (650, 601, Some(4))] {
        let (mut app, mut commands) = fixture();
        app.open("a".into());
        let rows = (1..=items).map(|n| item(n, "page")).collect();
        let result = snapshot(&app, rows, 41);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        if let Some(at) = anchor {
            app.bookmarks.insert("a".into(), Place::item(at, 0, -3.));
        }
        load(&mut app, "b", "B");
        drain(&mut commands);
        app.open("a".into());
        assert!(app.snapshot_ready && !app.opening);
        assert_eq!(app.timeline.item_count(), (items - expected + 1) as usize);
        assert_eq!(app.timeline.rows.front().unwrap().ordinal, expected);
        assert_eq!(
            app.restore.and_then(Place::ordinal),
            anchor.filter(|&n| n >= expected)
        );
        assert!(
            !drain(&mut commands)
                .iter()
                .any(|cmd| matches!(cmd, Command::Open(..)))
        );
        app.earlier();
        assert!(
            drain(&mut commands)
                .iter()
                .any(|cmd| matches!(cmd, Command::Earlier(_, _, n, 41) if *n == expected))
        );
    }
}

fn opens(commands: &[Command]) -> usize {
    let open = |command: &&Command| matches!(command, Command::Open(..) | Command::Reopen(..));
    commands.iter().filter(open).count()
}

#[test]
fn an_interrupted_return_to_an_earlier_session_keeps_its_place() {
    let place = Place {
        spot: crate::reading::Spot::Past(18, 7, 2),
        above: 12.,
    };
    for (cached, dirty) in [(false, false), (true, false), (true, true)] {
        let (mut app, mut commands) = fixture();
        if cached {
            load(&mut app, "a", "A");
            load(&mut app, "b", "B");
            if dirty {
                app.recent.item_changed("a", 42);
            }
        }
        drain(&mut commands);
        app.bookmarks.insert("a".into(), place);
        app.open("a".into());
        assert_eq!(app.restore, Some(place));
        if dirty {
            let sent = drain(&mut commands);
            assert!(sent.iter().any(|c| matches!(c, Command::Open(..))));
        }
        app.reopen();
        assert_eq!(app.restore, Some(place));
        app.open("b".into());
        assert_eq!(app.restore, None);
        app.open("a".into());
        assert_eq!(app.restore, Some(place));
        app.new_thread(None);
        assert!(app.restore.is_none(), "a blank pane cannot restore a place");
        assert_eq!(app.bookmarks["a"], place);
    }
}

#[test]
fn a_pending_search_follows_a_refresh_but_not_a_switch() {
    for switch in [false, true] {
        let (mut app, _) = fixture();
        load(&mut app, "a", "A");
        app.search_jump = Some(("message-200".into(), "needle".into()));
        app.resolve_search_jump();
        let lookup = app.product.next;

        if switch {
            app.open("b".into());
        } else {
            app.reopen();
        }
        app.reject_reply(lookup, "busy".into(), "Old lookup".into());
        assert!(app.status.is_empty());
        let result = snapshot(&app, vec![item(200, "needle")], 42);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        assert_eq!(app.find_reveal, (!switch).then_some(200));
        assert!(app.search_jump.is_none());
    }
}

#[test]
fn a_rejected_option_cannot_survive_a_switch_in_the_cached_snapshot() {
    for away in [false, true] {
        let (mut app, mut commands) = fixture();
        load(&mut app, "a", "A");
        let options = serde_json::json!([{
            "id":"effort", "name":"Effort", "category":"thought_level", "currentValue":"low",
            "choices":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]
        }]);
        app.report_options(serde_json::from_value(options.clone()).unwrap());
        app.change_option("effort", "high");
        let request = app.product.next;
        assert_eq!(app.product.options[0].current_value, "high");
        load(&mut app, "b", "B");
        let reject = |app: &mut Conversation| {
            app.reject_reply(request, "busy".into(), "Refused".into());
        };
        if away {
            reject(&mut app);
        }
        drain(&mut commands);
        app.open("a".into());
        assert!(app.snapshot_ready && app.product.options.is_empty());
        let sent = drain(&mut commands);
        assert_eq!(opens(&sent), 0);
        let read = sent.into_iter().find_map(|cmd| match cmd {
            Command::Rpc(id, "agents.options", params) if params["threadId"] == "a" => Some(id),
            _ => None,
        });
        if !away {
            reject(&mut app);
        }
        app.receive_reply(
            read.unwrap(),
            serde_json::json!({"options":options,"commands":[],"needsSession":false}),
        );
        assert_eq!(app.product.options[0].current_value, "low");
    }
}

#[test]
fn an_answer_that_grew_out_of_sight_is_there_without_another_open() {
    // The control brings the same text for an item that is not the open answer.
    for (target, expected) in [("message-50", 0), ("message-49", 1)] {
        let (mut app, mut commands) = fixture();
        app.open("a".into());
        let mut items: Vec<_> = (1..=50).map(|n| item(n, "page")).collect();
        items[49].kind = ItemKind::AgentMessage {
            text: "Begin".into(),
            streaming: true,
        };
        let result = snapshot(&app, items, 41);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        load(&mut app, "b", "B");
        drain(&mut commands);

        let part = " 词";
        app.update_model(Update::Deltas(crate::backend::Deltas {
            thread: "a".into(),
            item: target.into(),
            first: 42,
            text: part.repeat(64),
            ends: (1..=64).map(|n| n * part.len()).collect(),
        }));
        assert_eq!(contents(&app), ["B"]);
        app.open("a".into());
        assert_eq!(opens(&drain(&mut commands)), expected, "{target}");
        assert_eq!(app.snapshot_ready, expected == 0, "{target}");
        if expected != 0 {
            continue;
        }
        let text = |app: &Conversation| {
            let actions = &app.timeline.actions;
            actions.streaming_text(50, target).unwrap().to_owned()
        };
        let grown = ["Begin", &part.repeat(64)].concat();
        assert_eq!(text(&app), grown);
        // Older pages still belong to the snapshot, and live text goes on from the run.
        assert_eq!((app.seq, app.snapshot_seq), (105, 41));
        app.event(
            106,
            ThreadEvent::TextDelta {
                item_id: target.into(),
                delta: " end".into(),
            },
        );
        assert_eq!(text(&app), [grown.as_str(), " end"].concat());
        app.earlier();
        let sent = drain(&mut commands);
        assert_eq!(opens(&sent), 0);
        assert!(
            sent.iter()
                .any(|sent| matches!(sent, Command::Earlier(_, _, 1, 41)))
        );
    }
}

#[test]
fn the_kept_end_of_a_long_changed_session_shows_at_once_and_never_joins_the_new_page() {
    // It changed before the reader left, or after that.
    for away in [false, true] {
        let (mut app, mut commands) = fixture();
        app.open("a".into());
        let items = (1..=650).map(|n| item(n, "old")).collect();
        let result = snapshot(&app, items, 41);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        let change = Update::event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: "a".into(),
            seq: 42,
            event: ThreadEvent::ItemUpdated {
                item: item(650, "changed"),
            },
        });
        if away {
            load(&mut app, "b", "B");
            app.update_model(change);
        } else {
            app.update_model(change);
            load(&mut app, "b", "B");
        }
        drain(&mut commands);

        app.open("a".into());
        assert!(app.opening && !app.snapshot_ready);
        assert_eq!(contents(&app).len(), 50, "the end shows at once");
        app.earlier();
        let sent = drain(&mut commands);
        assert_eq!(opens(&sent), 1);
        assert!(!sent.iter().any(|sent| matches!(sent, Command::Earlier(..))));

        // The pages overlap and their items have the same IDs. Joined, 601 to 611 would stay old.
        let items = (612..=661).map(|n| item(n, "new")).collect();
        let result = snapshot(&app, items, 60);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        assert_eq!(contents(&app), ["new"; 50]);
        assert_eq!(
            (app.history_before, app.has_more, app.seq, app.snapshot_seq),
            (Some(612), true, 60, 60)
        );
        app.earlier();
        assert!(
            drain(&mut commands)
                .iter()
                .any(|sent| matches!(sent, Command::Earlier(_, _, 612, 60)))
        );
    }
}

#[test]
fn a_switch_sends_only_the_final_subscription_set() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "First");
    load(&mut app, "b", "Second");
    drain(&mut commands);
    app.open("a".into());
    let updates = drain(&mut commands)
        .into_iter()
        .filter_map(|cmd| match cmd {
            Command::Subscriptions(ids) => Some(ids),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].len(), 2);
    assert!(updates[0].iter().any(|id| id == "b"));
    assert!(updates[0].iter().any(|id| id == "a"));
}

#[test]
fn switching_back_moves_prepared_messages_keeps_drafts_and_loads_older_only_on_demand() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "Latest A");
    let original_text = contents(&app)[0].as_ptr();
    app.drafts.insert("a".into(), "Unsent 中文".into());
    app.bookmarks.insert("a".into(), Place::item(1, 0, -6.));
    load(&mut app, "b", "Latest B");
    app.open("a".into());
    assert!(!app.opening && !app.loading);
    assert!(app.snapshot_ready);
    assert_eq!(contents(&app), ["Latest A"]);
    assert_eq!(contents(&app)[0].as_ptr(), original_text);
    assert_eq!(app.drafts["a"], "Unsent 中文");
    assert!(app.restore.is_none() && !app.bookmarks.contains_key("a"));
    assert_eq!(
        (app.seq, app.snapshot_seq, app.history_before),
        (41, 41, Some(201))
    );
    let generation = app.generation;
    app.open("a".into());
    assert_eq!(app.generation, generation);
    let sent = drain(&mut commands);
    let opens: Vec<&str> = sent
        .iter()
        .filter_map(|command| match command {
            Command::Open(_, id) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(opens, ["a", "b"]);
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::Earlier(..)))
    );
    app.earlier();
    app.earlier();
    let sent = drain(&mut commands);
    assert_eq!(sent.len(), 1);
    assert!(matches!(&sent[0], Command::Earlier(g, id, 201, 41) if *g == generation && id == "a"));
}

#[test]
fn an_earlier_page_ahead_of_the_subscription_is_visible_but_revalidated_on_return() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "Tail");
    app.earlier();
    app.update_model(Update::Earlier(
        app.generation,
        arco_proto::rpc::ThreadItemsResult {
            items: vec![item(200, "Earlier")],
            has_more: true,
            seq: Some(42),
        },
    ));
    app.finish_history_for_test();
    assert_eq!(app.seq, 41);
    load(&mut app, "b", "Other");
    app.open("a".into());
    assert_eq!(contents(&app), ["Earlier", "Tail"]);
    assert!(app.opening && !app.snapshot_ready);
    let page = snapshot(&app, vec![item(201, "Tail")], 42);
    app.update_model(Update::opened(app.generation, page));
    app.finish_history_for_test();
    assert_eq!(contents(&app), ["Tail"]);
    assert_eq!(app.history_before, Some(201));
}

#[test]
fn changed_inactive_history_stays_visible_until_a_fresh_snapshot_and_replays_new_events_once() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "Old A still visible");
    load(&mut app, "b", "B stays isolated");
    app.update_model(Update::event(arco_proto::rpc::ServerEvent::Thread {
        thread_id: "a".into(),
        seq: 42,
        event: ThreadEvent::ItemUpdated {
            item: item(201, "Background change"),
        },
    }));
    assert_eq!(contents(&app), ["B stays isolated"]);
    app.open("a".into());
    assert!(app.opening && !app.snapshot_ready);
    assert_eq!(contents(&app), ["Old A still visible"]);
    let result = snapshot(&app, vec![item(301, "Fresh snapshot")], 42);
    app.update_model(Update::opened(app.generation, result));
    assert_eq!(contents(&app), ["Old A still visible"]);
    app.event(
        43,
        ThreadEvent::ItemAdded {
            item: item(302, "New event once"),
        },
    );
    app.finish_history_for_test();
    assert_eq!(contents(&app), ["Fresh snapshot", "New event once"]);
    assert_eq!(app.seq, 43);
    assert!(app.pending.is_empty() && app.snapshot_ready);
    assert_eq!(
        drain(&mut commands)
            .iter()
            .filter(|command| matches!(command, Command::Open(..)))
            .count(),
        3
    );
}

#[test]
fn child_and_recent_subscriptions_share_references_and_removed_threads_never_return_from_cache() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "A");
    load(&mut app, "b", "B");
    app.open_child("a".into(), None);
    app.close_child();
    let sent = drain(&mut commands);
    let last = sent
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::Subscriptions(ids) => Some(ids),
            _ => None,
        })
        .unwrap();
    assert_eq!(last.iter().filter(|id| id.as_str() == "a").count(), 1);
    assert!(last.iter().any(|id| id == "b"));
    app.remove_threads(vec!["b".into()]);
    assert!(app.selected.is_empty());
    assert!(!app.recent.ids().any(|id| id == "b"));
    app.remove_threads(vec!["a".into()]);
    assert!(app.recent.ids().next().is_none());
    assert!(
        matches!(drain(&mut commands).last(), Some(Command::Subscriptions(ids)) if ids.is_empty())
    );
}

#[test]
fn resync_and_disconnect_never_reuse_an_unvalidated_snapshot_as_current() {
    for resync in [false, true] {
        let (mut app, mut commands) = fixture();
        load(&mut app, "a", "A");
        load(&mut app, "b", "B");
        if resync {
            app.update_model(Update::event(arco_proto::rpc::ServerEvent::AppResync {}));
        } else {
            app.update_model(Update::Disconnected("Connection lost".into()));
        }
        app.open("a".into());
        assert!(app.opening && !app.snapshot_ready);
        assert_eq!(contents(&app), ["A"]);
        assert!(
            drain(&mut commands)
                .iter()
                .any(|command| matches!(command, Command::Open(_, id) if id == "a"))
        );
    }
}

#[test]
fn resync_keeps_settings_unread_work_and_the_open_summary() {
    let (mut app, mut commands) = fixture();
    app.open("a".into());
    let mut open = snapshot(&app, vec![item(201, "A")], 41);
    open.thread.title = "Newer than the catalogue".into();
    app.update_model(Update::opened(app.generation, open));
    app.finish_history_for_test();
    app.product.host.visible = true;
    app.product.settings_page = Some("general".into());
    app.product.prefs["unreadCompleted"] = serde_json::json!({"a":true});
    drain(&mut commands);
    app.update_model(Update::event(arco_proto::rpc::ServerEvent::AppResync {}));
    assert_eq!(opens(&drain(&mut commands)), 1);
    assert_eq!(app.product.settings_page.as_deref(), Some("general"));
    assert_eq!(app.product.prefs["unreadCompleted"]["a"], true);
    assert_eq!(
        app.product.thread.as_ref().unwrap().title,
        "Newer than the catalogue"
    );
    app.open("b".into());
    app.open("a".into());
    assert!(app.product.settings_page.is_none());
    assert_ne!(app.product.prefs["unreadCompleted"]["a"], true);
}

#[test]
fn a_failed_refresh_keeps_rows_and_allows_the_error_toast() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "A");
    app.earlier();
    assert!(app.loading);
    app.update_model(Update::Disconnected("Offline".into()));
    assert!(!app.loading);
    app.product.connected = true;
    app.reopen();
    let pending = item(202, "Pending");
    app.event(42, ThreadEvent::ItemAdded { item: pending });
    assert!(!app.pending.is_empty());
    app.update_model(Update::ThreadFailed(
        app.generation,
        "busy".into(),
        "Retry later".into(),
    ));
    assert!(!app.opening && app.pending.is_empty());
    assert_eq!(contents(&app), ["A"]);
    assert_eq!(app.status, "Retry later");
    assert!(app.open_error.is_none());
}

#[test]
fn a_failed_refresh_leaves_deferred_tool_output_loadable() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "A");
    let read = |app: &mut Conversation, id: &str| {
        app.product.tools.loads.insert(id.into(), ToolLoad::Loading);
        app.rpc(
            "threads.items",
            serde_json::json!({"threadId":"a","before":202,"limit":1}),
            Pending::Tool {
                generation: app.generation,
                id: id.into(),
                ordinal: 201,
                revision: 1,
            },
        );
        app.product.next
    };
    let request = read(&mut app, "old");
    app.reopen();
    read(&mut app, "new");
    app.product
        .tools
        .loads
        .insert("other".into(), ToolLoad::Failed("Retry".into()));
    app.update_model(Update::ThreadFailed(
        app.generation,
        "busy".into(),
        "Try again".into(),
    ));
    app.reject_reply(request, "busy".into(), "Old read".into());
    let loads = &app.product.tools.loads;
    assert!(!loads.contains_key("old"));
    assert!(matches!(loads.get("new"), Some(ToolLoad::Loading)));
    assert!(matches!(loads.get("other"), Some(ToolLoad::Failed(_))));
    assert_eq!(app.status, "Try again");
}

#[test]
fn reconnecting_to_the_same_core_keeps_replicas_and_the_view_usable() {
    let info = |version: &str| arco_proto::rpc::AppInfo {
        version: version.into(),
        protocol_version: arco_proto::PROTOCOL_VERSION,
        platform: "windows".into(),
        hostname: "host".into(),
        home_dir: "C:/Users/host".into(),
        data_dir: "C:/Users/host/.arco".into(),
        remote_client: true,
        full_access: true,
        relay_actions_v1: true,
        content_connections: false,
    };
    for (version, same) in [("1.0.0", true), ("1.0.1", false)] {
        let (mut app, mut commands) = fixture();
        app.update_model(Update::Connected(info("1.0.0")));
        // The host's preferences arrived.
        app.product.ready = true;
        load(&mut app, "a", "A");
        load(&mut app, "b", "B");
        // The host was installing an update when the connection ended.
        app.product.updates.status =
            serde_json::json!({"available": true, "progress": {"stage": "installing"}});
        app.update_model(Update::Disconnected("relay closed".into()));
        app.update_model(Update::Connected(info(version)));
        assert_eq!(app.product.ready, same, "{version}");
        let updates = &app.product.updates.status;
        assert_eq!(updates["available"] == true, same, "{version}");
        assert!(updates["progress"].is_null(), "{version}");
        drain(&mut commands);
        app.open("a".into());
        // A kept replica shows at once and is reopened behind it; another core starts empty.
        let shown: Vec<&str> = if same { vec!["A"] } else { vec![] };
        assert_eq!(contents(&app), shown, "{version}");
        assert!(app.opening && !app.snapshot_ready);
        assert!(
            drain(&mut commands)
                .iter()
                .any(|command| matches!(command, Command::Open(_, id) if id == "a"))
        );
    }
}

#[test]
fn a_resync_rereads_global_state_and_a_broadcast_outdates_older_reads() {
    let (mut app, mut commands) = fixture();
    drain(&mut commands);
    app.update_model(Update::event(arco_proto::rpc::ServerEvent::AppResync {}));
    let methods: Vec<_> = drain(&mut commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Rpc(_, method, _) => Some(method),
            _ => None,
        })
        .collect();
    for method in [
        "settings.get",
        "agents.list",
        "projects.list",
        "threads.active",
        "remote.status",
    ] {
        assert!(methods.contains(&method), "{method} was not read again");
    }

    app.fetch("projects.list", serde_json::json!({}), "projects");
    let stale = app.product.next;
    let project = arco_proto::Project {
        path: "/broadcast".into(),
        name: "broadcast".into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: false,
        thread_count: 1,
        last_activity_at: None,
        root_thread_count: 1,
        last_root_activity_at: None,
    };
    app.update_model(Update::event(
        arco_proto::rpc::ServerEvent::ProjectsUpdated {
            projects: vec![project.clone()],
        },
    ));
    app.receive_reply(stale, serde_json::json!({"projects": []}));
    assert_eq!(app.product.catalogue.projects, vec![project]);
}

#[test]
fn inspecting_a_cached_thread_as_a_child_cannot_leave_a_clean_stale_main_snapshot() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "Cached A before child inspection");
    load(&mut app, "b", "B");
    app.open_child("a".into(), None);
    let epoch = app.child.epoch;
    let mut result = snapshot(&app, vec![item(301, "Updated child A")], 42);
    result.thread = app.catalog[app.product.catalogue.ids["a"]].clone();
    app.child_reply(
        epoch,
        crate::child::Read::Open,
        serde_json::to_value(result).unwrap(),
    );
    app.finish_history_for_test();
    app.open("a".into());
    assert!(app.opening && !app.snapshot_ready);
    assert_eq!(contents(&app), ["Cached A before child inspection"]);
    let result = snapshot(&app, vec![item(301, "Latest A after child inspection")], 42);
    app.update_model(Update::opened(app.generation, result));
    app.finish_history_for_test();
    assert_eq!(contents(&app), ["Latest A after child inspection"]);
}

#[test]
fn switching_or_starting_a_conversation_closes_the_files_and_git_panel() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "A");
    app.workspace.open = true;
    app.open("a".into());
    assert!(
        app.workspace.open,
        "reopening the same conversation keeps the panel"
    );
    load(&mut app, "b", "B");
    assert!(!app.workspace.open, "another conversation closes the panel");
    app.workspace.open = true;
    app.earlier();
    assert!(app.loading);
    app.new_thread(None);
    assert!(!app.loading);
    assert!(!app.workspace.open, "a new conversation closes the panel");
}

/// The core tells only once that a child has ended. A lost connection can take the news with it.
#[test]
fn opening_a_conversation_again_asks_for_a_child_that_seems_to_work() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "A");
    let mut child = app.catalog[0].clone();
    child.id = "child".into();
    child.status = arco_proto::ThreadStatus::Running;
    child.parent = Some(arco_proto::ThreadParent::delegated("a".into()));
    app.upsert(vec![child.clone()]);
    let mut open_again = |app: &mut Conversation| {
        app.reopen();
        let result = snapshot(app, vec![item(201, "A")], 41);
        app.update_model(Update::opened(app.generation, result));
        app.finish_history_for_test();
        let asked = drain(&mut commands).into_iter().filter_map(|command| {
            let Command::Rpc(id, "threads.list", params) = command else {
                return None;
            };
            Some((id, params["parentId"].clone()))
        });
        asked.collect::<Vec<_>>()
    };
    let asked = open_again(&mut app);
    let [(request, parent)] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(*parent, "a");
    assert_eq!(app.child_in_hand().unwrap().id, "child");
    child.status = arco_proto::ThreadStatus::Idle;
    let page = serde_json::json!({"threads":[child],"nextCursor":null});
    app.receive_reply(*request, page);
    assert!(app.child_in_hand().is_none());
    assert_eq!(open_again(&mut app), [], "there is nothing left to ask");
}

/// The dialog of a workflow's step shows the conversation below it and takes its events. Whichever
/// way the reader comes back to that conversation, it has what the dialog heard of.
#[test]
fn a_conversation_that_a_workflow_showed_is_read_again() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.render(ui);
        }
    }
    let ways: [fn(&mut Conversation); 4] = [
        // From another conversation.
        |app| {
            app.open("b".into());
            app.open("a".into());
        },
        // The same, after the dialog went on to a child.
        |app| {
            app.open_child("c".into(), None);
            app.open("b".into());
            app.open("a".into());
        },
        // The dialog closes there.
        |app| {
            app.open_child("c".into(), None);
            app.close_child();
        },
        // The dialog gives way to the whole conversation.
        |app| {
            app.close_child();
            app.open("a".into());
        },
    ];
    let read = ways.map(|leave| {
        let (mut app, mut commands) = fixture();
        load(&mut app, "a", "first");
        app.child.id = "a".into();
        app.update_model(Update::event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: "a".into(),
            seq: 42,
            event: ThreadEvent::ItemAdded {
                item: item(202, "later"),
            },
        }));
        drain(&mut commands);
        leave(&mut app);
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1200., 800.);
        d.frame();
        let mut sent = drain(&mut commands).into_iter();
        sent.any(|command| matches!(command, Command::Open(_, id) if id == "a"))
    });
    assert_eq!(read, [true; 4]);
}

#[test]
fn a_page_that_is_read_again_keeps_what_reaches_further_back() {
    let (mut app, mut commands) = fixture();
    app.open("a".into());
    let items = |from: u64, to: u64, text: &str| {
        let items = (from..to).map(|at| Item {
            id: format!("{text}-{at}"),
            ..item(at, text)
        });
        items.collect::<Vec<_>>()
    };
    let result = snapshot(&app, items(100, 150, "First"), 41);
    app.update_model(Update::opened(app.generation, result));
    app.finish_history_for_test();
    let place = Place::item(110, 0, 3.);
    app.bookmarks.insert("a".into(), place);
    let (view, generation) = (app.view, app.generation);
    drain(&mut commands);

    app.reopen();
    assert_eq!((app.view, app.generation), (view, generation + 1));
    let sent = drain(&mut commands);
    assert!(
        sent.iter()
            .any(|sent| matches!(sent, Command::Reopen(_, id) if id == "a"))
    );
    assert_eq!(
        app.timeline.item_count(),
        50,
        "nothing goes until the answer is there"
    );
    let result = snapshot(&app, items(140, 153, "First"), 60);
    app.update_model(Update::opened(app.generation, result));
    app.finish_history_for_test();
    assert_eq!(app.timeline.item_count(), 53);
    assert_eq!(
        (app.history_before, app.has_more, app.seq),
        (Some(100), true, 60)
    );
    assert_eq!((app.restore, app.bookmarks["a"]), (None, place));

    // The end was rewritten meanwhile: another history takes its place.
    app.reopen();
    let result = snapshot(&app, items(145, 150, "Second"), 70);
    app.update_model(Update::opened(app.generation, result));
    app.finish_history_for_test();
    assert_eq!(
        (app.timeline.item_count(), app.history_before),
        (5, Some(145))
    );
    assert_eq!(app.restore, Some(place), "the reader goes back there");
}
