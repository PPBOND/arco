use super::*;
use crate::{Backend, Update, document::Block};
use arco_proto::{Item, ItemKind, ThreadEvent, rpc::ThreadOpenResult};

fn item(ordinal: u64, text: &str) -> Item {
    Item {
        id: format!("message-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::UserMessage {
            content: vec![arco_proto::ContentBlock::Text { text: text.into() }],
        },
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
    }
}

fn load(app: &mut Conversation, id: &str, text: &str) {
    app.open(id.into());
    let result = snapshot(app, vec![item(201, text)], 41);
    app.update_model(Update::Opened(app.generation, result));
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
fn switching_back_moves_prepared_messages_keeps_drafts_and_loads_older_only_on_demand() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "Latest A");
    let original_text = contents(&app)[0].as_ptr();
    app.drafts.insert("a".into(), "Unsent 中文".into());
    app.bookmarks.insert("a".into(), (1, 0, -6.));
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
fn changed_inactive_history_stays_visible_until_a_fresh_snapshot_and_replays_new_events_once() {
    let (mut app, mut commands) = fixture();
    load(&mut app, "a", "Old A still visible");
    load(&mut app, "b", "B stays isolated");
    app.update_model(Update::Event(arco_proto::rpc::ServerEvent::Thread {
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
    app.update_model(Update::Opened(app.generation, result));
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
            app.update_model(Update::Event(arco_proto::rpc::ServerEvent::AppResync {}));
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
fn a_resync_rereads_global_state_and_a_broadcast_outdates_older_reads() {
    let (mut app, mut commands) = fixture();
    drain(&mut commands);
    app.update_model(Update::Event(arco_proto::rpc::ServerEvent::AppResync {}));
    let methods: Vec<_> = drain(&mut commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Rpc(_, method, _) => Some(method),
            _ => None,
        })
        .collect();
    for method in ["agents.list", "projects.list", "remote.status"] {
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
    app.update_model(Update::Event(
        arco_proto::rpc::ServerEvent::ProjectsUpdated {
            projects: vec![project.clone()],
        },
    ));
    app.receive_reply(stale, serde_json::json!({"projects": []}));
    assert_eq!(app.product.projects, vec![project]);
}

#[test]
fn inspecting_a_cached_thread_as_a_child_cannot_leave_a_clean_stale_main_snapshot() {
    let (mut app, _) = fixture();
    load(&mut app, "a", "Cached A before child inspection");
    load(&mut app, "b", "B");
    app.open_child("a".into(), None);
    let epoch = app.child.epoch;
    let mut result = snapshot(&app, vec![item(301, "Updated child A")], 42);
    result.thread = app.catalog[app.product.catalog_ids["a"]].clone();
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
    app.update_model(Update::Opened(app.generation, result));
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
    app.new_thread(None);
    assert!(!app.workspace.open, "a new conversation closes the panel");
}
