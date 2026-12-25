use super::*;
use crate::assets;
use crate::backend::{Backend, Command};
use crate::test_driver::{Driver, center};
use arco_proto::{Item, ItemKind, rpc::ThreadOpenResult};
use cpui::{Key, Shortcut, accesskit::Role};
use serde_json::json;
use tokio::sync::mpsc::UnboundedReceiver;

pub(super) struct Page(pub Conversation);
impl cpui::App for Page {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        self.0.render(ui);
    }
}

const A: &str = "codex:a";
const B: &str = "codex:b";
const C: &str = "codex:c";

fn app() -> (Conversation, UnboundedReceiver<Command>) {
    let app = crate::render_tests::conversation_fixture();
    let mut app = crate::render_tests::unscaled(app);
    app.selected.clear();
    app.clear_session_snapshot();
    app.product.thread = None;
    app.product.connected = true;
    app.product.host.visible = true;
    let agent = json!({"id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,
        "resume":true,"listSessions":true}});
    app.product.agents = vec![serde_json::from_value(agent).unwrap()];
    let template = app.catalog[0].clone();
    for (id, title) in [
        (A, "Alpha"),
        (B, "Beta"),
        (C, "Gamma"),
        ("codex:d", "Delta"),
    ] {
        let mut thread = template.clone();
        (thread.id, thread.native_id) = (id.into(), id[6..].into());
        (thread.title, thread.live, thread.child_count) = (title.into(), true, 0);
        app.upsert(vec![thread]);
    }
    let (backend, commands) = Backend::recording();
    app.backend = Some(backend);
    (app, commands)
}

fn message(ordinal: u64, text: &str) -> Item {
    Item {
        id: ["item-", &ordinal.to_string()].concat(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![arco_proto::ContentBlock::Text { text: text.into() }]),
    }
}

fn page(app: &Conversation, thread: &str, items: Vec<Item>) -> Box<crate::history_load::Opening> {
    let at = app.product.catalogue.ids[thread];
    let open = ThreadOpenResult {
        thread: app.catalog[at].clone(),
        items,
        has_more: false,
        seq: 41,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
        pending_requests: vec![],
    };
    Box::new(crate::history_load::Opening::new(open, None))
}

/// Answers the opens that were asked for, the last one first.
fn answer_opens(app: &mut Conversation, commands: &mut UnboundedReceiver<Command>) -> usize {
    let mut opens = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Open(generation, thread) = command {
            opens.push((generation, thread));
        }
    }
    for (generation, thread) in opens.iter().rev() {
        let page = page(app, thread, vec![message(1, &thread[6..])]);
        app.deliver(Update::Opened(*generation, page));
    }
    app.each_pane(Conversation::finish_history_for_test);
    opens.len()
}

fn texts(app: &Conversation) -> Vec<String> {
    let rows = app.timeline.rows.iter();
    let texts = rows.filter_map(|row| match row.block.content() {
        crate::document::Block::User(text) => Some(text.as_str().to_owned()),
        _ => None,
    });
    texts.collect()
}

/// Runs `work` for the pane with this conversation.
fn in_pane<R>(
    app: &mut Conversation,
    thread: &str,
    work: impl FnOnce(&mut Conversation) -> R,
) -> R {
    let pane = if app.selected == thread {
        app.split.current
    } else {
        app.pane_showing(thread).unwrap()
    };
    app.with_pane(pane, work)
}

fn open_two(size: (f32, f32)) -> (Driver<Page>, UnboundedReceiver<Command>) {
    let (mut app, mut commands) = app();
    app.open(A.into());
    let mut d = Driver::with_size(Page(app), size.0, size.1);
    d.app.0.open_beside(B.into());
    assert_eq!(answer_opens(&mut d.app.0, &mut commands), 2);
    settle(&mut d);
    while commands.try_recv().is_ok() {}
    (d, commands)
}

fn settle(d: &mut Driver<Page>) {
    for _ in 0..4 {
        d.frame();
    }
}

/// The message boxes, from left to right and from top to bottom.
fn inputs(d: &Driver<Page>) -> Vec<cpui::accesskit::Node> {
    let label = assets::t("native.messageLabel");
    let nodes = d.nodes().into_iter().map(|(_, node)| node);
    let mut inputs: Vec<_> = nodes
        .filter(|node| node.label() == Some(label) && node.bounds().is_some())
        .collect();
    let place = |node: &cpui::accesskit::Node| {
        let at = node.bounds().unwrap();
        (at.x0 as i64, at.y0 as i64)
    };
    inputs.sort_by_key(place);
    inputs
}

fn sent(commands: &mut UnboundedReceiver<Command>) -> Vec<(String, String)> {
    let mut sent = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(_, "threads.send", params) = command {
            let text = |field: &serde_json::Value| field.as_str().unwrap().to_owned();
            sent.push((
                text(&params["threadId"]),
                text(&params["content"][0]["text"]),
            ));
        }
    }
    sent
}

fn closes(d: &Driver<Page>) -> Vec<cpui::accesskit::Node> {
    let nodes = d.nodes().into_iter().map(|(_, node)| node);
    let closes = nodes.filter(|node| {
        node.role() == Role::Button && node.label() == Some(assets::t("split.close"))
    });
    closes.collect()
}

#[test]
fn answers_and_events_reach_the_conversation_they_are_for() {
    let (d, mut commands) = open_two((1300., 800.));
    let mut app = d.app.0;
    assert_eq!(app.selected, B);
    assert_eq!(texts(&app), ["b"]);
    assert_eq!(in_pane(&mut app, A, |view| texts(view)), ["a"]);
    // The one in the background goes on.
    let event = |thread: &str, seq, text: &str| {
        Update::event(ServerEvent::Thread {
            thread_id: thread.into(),
            seq,
            event: ThreadEvent::ItemAdded {
                item: message(seq, text),
            },
        })
    };
    app.deliver(event(A, 42, "more a"));
    app.deliver(event(B, 42, "more b"));
    assert_eq!(texts(&app), ["b", "more b"]);
    assert_eq!(in_pane(&mut app, A, |view| texts(view)), ["a", "more a"]);
    let mut done = app.catalog[app.product.catalogue.ids[A]].clone();
    done.title = "Renamed".into();
    app.deliver(Update::event(ServerEvent::ThreadsUpserted {
        threads: vec![done],
    }));
    let title = in_pane(&mut app, A, |view| {
        view.product.thread.as_ref().unwrap().title.clone()
    });
    assert_eq!(title, "Renamed");
    assert_eq!(app.product.thread.as_ref().unwrap().title, "Beta");

    // Both look for something at once.
    while commands.try_recv().is_ok() {}
    for thread in [A, B] {
        in_pane(&mut app, thread, |view| {
            view.product.finder.query = thread.into();
            view.submit_find();
        });
    }
    let mut finds = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(id, "threads.find", params) = command {
            finds.push((id, params["threadId"].as_str().unwrap().to_owned()));
        }
    }
    assert_eq!(finds.len(), 2);
    for (id, thread) in finds.into_iter().rev() {
        let count = if thread == A { 3 } else { 5 };
        app.deliver(Update::Reply(
            id,
            json!({"matches":[{"ordinal":1,"count":count}]}),
        ));
    }
    assert_eq!(app.product.finder.results.total(), 5);
    let found = in_pane(&mut app, A, |view| view.product.finder.results.total());
    assert_eq!(found, 3);
}

#[test]
fn a_message_goes_where_it_was_written_and_drafts_stay_apart() {
    let (mut d, mut commands) = open_two((1300., 800.));
    let boxes = inputs(&d);
    assert_eq!(boxes.len(), 2);
    d.click_node(&boxes[0]);
    d.type_text("for a");
    assert_eq!(d.app.0.selected, A, "a click takes the focus");
    d.click_node(&boxes[1]);
    d.type_text("for b");
    settle(&mut d);
    assert_eq!(d.app.0.selected, B);
    assert_eq!(d.app.0.drafts[A], "for a");
    assert_eq!(d.app.0.drafts[B], "for b");
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(sent(&mut commands), [(B.to_owned(), "for b".to_owned())]);
    // The receipt arrives while the other one has the focus.
    let id = d.app.0.product.next;
    d.click_node(&boxes[0]);
    settle(&mut d);
    d.app.0.deliver(Update::Reply(id, json!({})));
    assert!(d.app.0.product.pending_sends.is_empty());
    assert_eq!(d.app.0.drafts[A], "for a");
    d.key(Key::Enter);
    settle(&mut d);
    assert_eq!(sent(&mut commands), [(A.to_owned(), "for a".to_owned())]);
}

#[test]
fn closing_neither_stops_the_conversation_nor_loses_its_draft() {
    let (mut d, mut commands) = open_two((1300., 800.));
    let running = |app: &mut Conversation, thread: &str| {
        let mut summary = app.catalog[app.product.catalogue.ids[thread]].clone();
        summary.status = arco_proto::ThreadStatus::Running;
        app.upsert(vec![summary]);
    };
    running(&mut d.app.0, B);
    d.app.0.drafts.insert(B.into(), "not sent yet".into());
    let buttons = closes(&d);
    assert_eq!(buttons.len(), 2);
    let right = |node: &&cpui::accesskit::Node| node.bounds().unwrap().x0 as i64;
    d.click_node(buttons.iter().max_by_key(right).unwrap());
    settle(&mut d);
    let app = &mut d.app.0;
    assert_eq!(app.selected, A);
    assert!(!app.split.many() && app.split.grid.is_empty());
    assert_eq!(app.drafts[B], "not sent yet");
    let mut subscribed = Vec::new();
    while let Ok(command) = commands.try_recv() {
        match command {
            Command::Subscriptions(ids) => subscribed = ids,
            Command::Rpc(_, method, _) => assert_ne!(method, "threads.interrupt"),
            _ => {}
        }
    }
    assert!(subscribed.iter().any(|id| id == B), "{subscribed:?}");
    // It is still here, so it shows at once.
    d.app.0.open(B.into());
    assert!(d.app.0.snapshot_ready);
    assert_eq!(texts(&d.app.0), ["b"]);
    d.frame();
    assert!(closes(&d).is_empty());
}

#[test]
fn a_conversation_started_beside_takes_the_keyboard() {
    let (mut d, _commands) = open_two((1700., 1000.));
    d.click(Role::Button, assets::t("thread.more"));
    settle(&mut d);
    d.click(Role::MenuItem, assets::t("split.new"));
    settle(&mut d);
    assert_eq!(d.app.0.split.ids().len(), 3);
    assert!(d.app.0.product.composer.focused);
    // Its header tells what it is.
    let title = Some(assets::t("sidebar.newThread"));
    let mut titles = d.nodes().into_iter().map(|(_, node)| node);
    assert!(titles.any(|node| node.role() == Role::Label && node.value() == title));
}

#[test]
fn a_pane_keeps_its_conversation_while_it_is_drawn() {
    let (mut d, mut commands) = open_two((1700., 1000.));
    let (a, b) = (d.app.0.pane_showing(A).unwrap(), d.app.0.split.current);
    let app = &mut d.app.0;
    app.split.drawing = true;
    // One that another pane has open only moves the focus.
    app.open(A.into());
    assert_eq!((app.selected.as_str(), app.split.focused), (B, a));
    // One beside it waits for the end of the frame.
    app.open_beside(C.into());
    assert_eq!((app.selected.as_str(), app.split.ids().len()), (B, 2));
    app.split.drawing = false;
    settle(&mut d);
    let app = &mut d.app.0;
    assert_eq!((app.selected.as_str(), app.split.ids().len()), (C, 3));
    assert_eq!(answer_opens(app, &mut commands), 1);
    // It stands next to the pane in which it was chosen.
    let order: Vec<_> = app.split.grid.panes().collect();
    assert_eq!(order.iter().position(|pane| *pane == b), Some(1));
    assert_eq!(order[2], app.split.current);
}

#[test]
fn closing_a_conversation_leads_back_to_the_one_before() {
    let (mut d, mut commands) = open_two((1700., 1000.));
    d.app.0.open_beside(C.into());
    answer_opens(&mut d.app.0, &mut commands);
    settle(&mut d);
    // The user writes in the first one, and closes the last one with its button.
    let boxes = inputs(&d);
    d.click_node(&boxes[0]);
    settle(&mut d);
    assert_eq!(d.app.0.selected, A);
    d.click_node(&closes(&d)[2]);
    settle(&mut d);
    assert!(!d.app.0.is_open(C));
    assert_eq!(d.app.0.selected, A);
}

#[test]
fn a_conversation_has_one_place() {
    let (mut d, mut commands) = open_two((1300., 800.));
    let app = &mut d.app.0;
    app.open(A.into());
    assert_eq!((app.selected.as_str(), app.split.ids().len()), (A, 2));
    app.open_beside(B.into());
    assert_eq!((app.selected.as_str(), app.split.ids().len()), (B, 2));
    // One that is not open takes the place of the one with the focus.
    app.open(C.into());
    assert_eq!(app.selected, C);
    assert!(app.is_open(A) && !app.is_open(B));
    assert_eq!(answer_opens(app, &mut commands), 1);
    // So does the page of a new one. It exists once, as its draft does.
    app.new_thread(None);
    app.open_beside(B.into());
    assert_eq!(app.split.ids().len(), 3);
    app.new_thread(None);
    assert!(app.selected.is_empty() && app.product.new_thread_open);
    assert!(app.is_open(A) && app.is_open(B));
    app.start_beside();
    assert_eq!(app.split.ids().len(), 3);
    app.open_beside(C.into());
    assert!(app.split.full());
    app.open_beside("codex:d".into());
    assert!(!app.is_open("codex:d"));
    assert_eq!(app.status, assets::t("split.full"));
}

#[test]
fn the_side_panel_stays_with_the_conversation_that_opened_it() {
    let (mut d, _commands) = open_two((1700., 800.));
    let holder = |app: &mut Conversation| {
        let open = |view: &mut Conversation| (view.workspace.open, view.selected.clone());
        app.with_panel(open)
    };
    d.app.0.show_workspace("files");
    settle(&mut d);
    let boxes = inputs(&d);
    assert_eq!(boxes.len(), 2, "both conversations still show");
    d.click_node(&boxes[0]);
    settle(&mut d);
    assert_eq!(d.app.0.selected, A);
    assert!(!d.app.0.workspace.open);
    assert_eq!(holder(&mut d.app.0), (true, B.to_owned()));
    // Another conversation opens its own in the same place.
    d.app.0.show_workspace("changes");
    settle(&mut d);
    assert_eq!(holder(&mut d.app.0), (true, A.to_owned()));
    assert!(!in_pane(&mut d.app.0, B, |view| view.workspace.open));
    d.app.0.workspace.open = false;
    settle(&mut d);
    assert_eq!(d.app.0.split.holder, None);
}

#[test]
fn keys_act_on_the_conversation_with_the_focus() {
    let (mut d, _commands) = open_two((1300., 800.));
    let press = |d: &mut Driver<Page>, key| {
        d.ctx.input.shortcuts.push(Shortcut::command(key));
        settle(d);
    };
    press(&mut d, 'f');
    assert!(d.app.0.product.finder.open);
    assert!(!in_pane(&mut d.app.0, A, |view| view.product.finder.open));
    press(&mut d, '1');
    assert_eq!(d.app.0.selected, A);
    assert!(d.app.0.product.composer.focused);
    d.type_text("typed");
    settle(&mut d);
    assert_eq!(d.app.0.drafts[A], "typed");
    // The Tab key can reach the other message box. What is typed goes where the mark is.
    let boxes = inputs(&d);
    for _ in 0..60 {
        d.key(Key::Tab);
        if d.app.0.selected == B {
            break;
        }
    }
    assert_eq!(d.app.0.selected, B);
    d.type_text("by keyboard");
    settle(&mut d);
    assert_eq!(d.app.0.drafts[B], "by keyboard");
    d.click_node(&boxes[0]);
    settle(&mut d);
    press(&mut d, 'w');
    assert_eq!(d.app.0.selected, B);
    assert!(!d.app.0.split.many());
    // Whoever closes one with the keyboard goes on writing in the next.
    assert!(d.app.0.product.composer.focused);
    // The last one stays.
    press(&mut d, 'w');
    assert_eq!(d.app.0.selected, B);
}

#[test]
fn files_go_to_the_conversation_they_are_dropped_on() {
    for (over, owner) in [(0, A), (1, B)] {
        let (mut d, _commands) = open_two((1300., 800.));
        let boxes = inputs(&d);
        d.ctx.input.pointer = Some(center(&boxes[over]));
        d.ctx.input.dropped.push("C:/fixture/notes.md".into());
        settle(&mut d);
        let app = &d.app.0;
        let with = |thread: &str| {
            let text = app
                .drafts
                .get(thread)
                .is_some_and(|text| text.contains("notes.md"));
            let files = app.product.composer.attachments.get(thread);
            text || files.is_some_and(|files| !files.is_empty())
                || app.product.pending.values().any(|pending| {
                    matches!(pending, application::Pending::Attachment { thread: of, .. }
                        if of == thread)
                })
        };
        assert_eq!((with(A), with(B)), (owner == A, owner == B));
    }
}

#[test]
fn a_small_window_hides_one_and_it_comes_back_where_it_was() {
    let (mut d, _commands) = open_two((1300., 700.));
    in_pane(&mut d.app.0, A, |view| {
        for ordinal in 2..90 {
            view.timeline.set(message(ordinal, "a line to scroll by"));
        }
    });
    settle(&mut d);
    let left = inputs(&d)[0].bounds().unwrap();
    d.ctx.input.pointer = Some((left.x0 as f32 + 20., 300.));
    d.ctx.input.scroll = -900.;
    settle(&mut d);
    let place = d.app.0.bookmarks[A];
    let fonts = assets::fonts(&d.app.0.product.prefs);
    d.ctx.input.pointer = None;
    d.r = cpui::Offscreen::with_fonts(660., 460., 1., &fonts).unwrap();
    settle(&mut d);
    assert_eq!(inputs(&d).len(), 1);
    assert_eq!(d.app.0.selected, B, "the one with the focus stays");
    assert!(!d.app.0.on_screen(A) && d.app.0.on_screen(B));
    d.r = cpui::Offscreen::with_fonts(1300., 700., 1., &fonts).unwrap();
    settle(&mut d);
    assert_eq!(inputs(&d).len(), 2);
    assert_eq!(d.app.0.bookmarks[A].0, place.0);
}

/// The lists of both forget where they were while the settings are shown.
#[test]
fn the_settings_give_every_conversation_back_where_it_was() {
    for many in [false, true] {
        let (mut d, _commands) = open_two((1300., 700.));
        if !many {
            d.app.0.close_split_of(B);
        }
        in_pane(&mut d.app.0, A, |view| {
            for ordinal in 2..90 {
                view.timeline.set(message(ordinal, "a line to scroll by"));
            }
        });
        settle(&mut d);
        let left = inputs(&d)[0].bounds().unwrap();
        d.ctx.input.pointer = Some((left.x0 as f32 + 20., 300.));
        d.ctx.input.scroll = -900.;
        settle(&mut d);
        d.ctx.input.pointer = None;
        let place = d.app.0.bookmarks[A];
        d.app.0.product.settings_page = Some("general".into());
        settle(&mut d);
        d.app.0.settings_back();
        settle(&mut d);
        let now = d.app.0.bookmarks.get(A).copied();
        assert_eq!(now.map(|place| place.0), Some(place.0), "many: {many}");
    }
}

#[test]
fn a_removed_conversation_closes_its_pane() {
    let (mut d, _commands) = open_two((1300., 800.));
    let removed = |thread: &str| {
        Update::event(ServerEvent::ThreadsRemoved {
            thread_ids: vec![thread.into()],
        })
    };
    d.app.0.deliver(removed(B));
    settle(&mut d);
    assert_eq!(d.app.0.selected, A);
    assert!(!d.app.0.split.many());
    assert!(!d.app.0.recent.ids().any(|id| id == B));
    d.app.0.deliver(removed(A));
    settle(&mut d);
    assert!(d.app.0.selected.is_empty());
}

#[test]
fn what_is_on_the_screen_counts_as_read() {
    let (mut d, _commands) = open_two((1300., 800.));
    let app = &mut d.app.0;
    app.product.catalogue.loaded = true;
    app.product.notices.focus(true);
    app.open_beside(C.into());
    settle(&mut d);
    let app = &mut d.app.0;
    let end = |app: &mut Conversation, thread: &str| {
        let thread = app.catalog[app.product.catalogue.ids[thread]].clone();
        app.deliver(Update::event(ServerEvent::ThreadCompleted { thread }));
    };
    end(app, A);
    end(app, "codex:d");
    let unread = &app.product.prefs["unreadCompleted"];
    assert_eq!(*unread, json!({"codex:d":true}));
}

#[test]
fn every_conversation_opens_again_after_the_connection_was_lost() {
    let (mut d, mut commands) = open_two((1300., 800.));
    let app = &mut d.app.0;
    app.drafts.insert(A.into(), "from a".into());
    in_pane(app, A, Conversation::send_draft);
    assert_eq!(sent(&mut commands).len(), 1);
    app.deliver(Update::Disconnected("Lost".into()));
    assert!(!app.snapshot_ready);
    assert!(!in_pane(app, A, |view| view.snapshot_ready));
    app.product.connected = true;
    app.each_pane(Conversation::reopen);
    assert_eq!(answer_opens(app, &mut commands), 2);
    assert!(app.snapshot_ready);
    assert_eq!(in_pane(app, A, |view| texts(view)), ["a"]);
}

/// The menu of a row opens the conversation beside the others and takes it off again.
#[test]
fn the_menu_of_a_row_opens_and_closes_a_split() {
    let (mut app, _commands) = app();
    app.product.prefs["projectExpanded"] = json!({"C:/fixture/workspace":true});
    let project = json!({"path":"C:/fixture/workspace","name":"workspace","exists":true,
        "pinned":false,"hidden":false,"added":true,"threadCount":4,"rootThreadCount":4,
        "lastActivityAt":1,"lastRootActivityAt":1});
    app.product.catalogue.projects = vec![serde_json::from_value(project).unwrap()];
    app.product.catalogue.loaded = true;
    app.open(A.into());
    let mut d = Driver::with_size(Page(app), 1300., 800.);
    settle(&mut d);
    let row = |d: &Driver<Page>, title: &str| {
        let nodes = d.nodes().into_iter().map(|(_, node)| node);
        let mut rows = nodes.filter(|node| {
            let at = node.bounds();
            node.label() == Some(title) && at.is_some_and(|at| at.x1 < 256. && at.height() > 0.)
        });
        center(&rows.next().unwrap())
    };
    let menu = |d: &mut Driver<Page>, title: &str| {
        d.app.0.product.sidebar.places.settle();
        d.ctx.input.pointer = Some(row(d, title));
        d.ctx.input.secondary = true;
        settle(d);
        let nodes = d.nodes().into_iter();
        let items = nodes.filter(|(_, node)| node.role() == Role::MenuItem);
        let names = items.filter_map(|(_, node)| node.label().map(str::to_owned));
        names.collect::<Vec<_>>()
    };
    let (open, close) = (assets::t("split.open"), assets::t("split.close"));
    // The only conversation has nothing to be beside.
    let names = menu(&mut d, "Alpha");
    assert!(!names.is_empty() && !names.iter().any(|name| name == open || name == close));
    d.key(Key::Escape);
    settle(&mut d);
    let names = menu(&mut d, "Beta");
    assert_eq!(names[0], open);
    d.click(Role::MenuItem, open);
    settle(&mut d);
    assert_eq!(d.app.0.selected, B);
    assert_eq!(inputs(&d).len(), 2);
    // From there on both can be closed.
    let names = menu(&mut d, "Alpha");
    assert_eq!(names[0], close);
    d.click(Role::MenuItem, close);
    settle(&mut d);
    assert_eq!(d.app.0.selected, B);
    assert_eq!(inputs(&d).len(), 1);
    // The key for a new tab in a browser does the same as the menu.
    d.app.0.product.sidebar.places.settle();
    d.ctx.input.command = true;
    let at = row(&d, "Gamma");
    d.click_at(at);
    d.ctx.input.command = false;
    settle(&mut d);
    assert_eq!(d.app.0.selected, C);
    assert!(d.app.0.is_open(B));
}

/// An open in one pane must not drop the answer that another one waits for.
#[test]
fn panes_count_on_their_own() {
    let (mut app, _commands) = app();
    app.open(A.into());
    let first = app.generation;
    app.open_beside(B.into());
    assert_ne!(pane_of(first), pane_of(app.generation));
    assert!(app.generation > first);
    app.fetch("agents.list", json!({}), "agents");
    assert_eq!(pane_of(app.product.next), pane_of(app.generation));
    let counted = app.product.next & 0xffff;
    in_pane(&mut app, A, |view| {
        view.fetch("agents.list", json!({}), "agents");
        assert_eq!(view.product.next, counted + 1);
    });
}

/// Two conversations of a real core, over the one connection of the window. It reads the folders that
/// the environment names, which have to be empty ones.
#[test]
#[ignore = "starts a core"]
fn a_real_core_fills_both_halves() {
    let home = std::path::PathBuf::from(std::env::var("CODEX_HOME").unwrap());
    assert!(
        home.starts_with(std::env::temp_dir()) || home.to_string_lossy().contains("arco-check")
    );
    let folder = home.join("sessions/2027/01/15");
    std::fs::create_dir_all(&folder).unwrap();
    let id = |half: usize| format!("2000000{half}-0000-4000-8000-000000000002");
    for half in 1..=2 {
        let source =
            include_str!("../../../../crates/arco-core/tests/fixtures/codex_rollout.jsonl");
        let text = source.replace("20000000-0000-4000-8000-000000000002", &id(half));
        let text = text.replace("Name a fruit.", &format!("Question {half}"));
        let text = text
            .replace("\"codex_exec\"", "\"codex_cli_rs\"")
            .replace("\"exec\"", "\"cli\"");
        let name = format!("rollout-2027-01-15T08-00-0{half}-{}.jsonl", id(half));
        std::fs::write(folder.join(name), text).unwrap();
    }
    let mut app = Conversation::default();
    app.product.host.visible = true;
    app.backend = Some(Backend::start(cpui::Waker::new(|| {}), true));
    let wait = |app: &mut Conversation, what: &str, done: &dyn Fn(&mut Conversation) -> bool| {
        let started = Instant::now();
        while !done(app) {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{what}: {}",
                app.status
            );
            app.pump_backend();
            app.poll_pages(cpui::Waker::new(|| {}));
            app.poll_drafts(cpui::Waker::new(|| {}));
            std::thread::sleep(Duration::from_millis(2));
        }
        started.elapsed()
    };
    let thread = |half: usize| format!("codex:{}", id(half));
    wait(&mut app, "list", &|app| {
        let ids = &app.product.catalogue.ids;
        app.product.ready && (1..=2).all(|half| ids.contains_key(&thread(half)))
    });
    app.open(thread(1));
    app.open_beside(thread(2));
    let time = wait(&mut app, "open", &|app| {
        let mut ready = true;
        app.each_pane(|view| ready &= view.snapshot_ready);
        ready
    });
    println!("both read after {:.1} ms", time.as_secs_f64() * 1000.);
    assert_eq!(texts(&app), ["Question 2"]);
    let first = in_pane(&mut app, &thread(1), |view| texts(view));
    assert_eq!(first, ["Question 1"]);
    // Both are told what changes, here their name.
    for half in 1..=2 {
        let params = json!({"threadId":thread(half),"title":format!("Named {half}")});
        app.action("threads.update", params);
    }
    wait(&mut app, "names", &|app| {
        let mut named = 0;
        app.each_pane(|view| {
            let title = &view.product.thread.as_ref().unwrap().title;
            named += usize::from(title.starts_with("Named"));
        });
        named == 2
    });
    // A pane that closes leaves the connection to the other one.
    app.close_split_of(&thread(1));
    app.each_pane(Conversation::reopen);
    wait(&mut app, "reopen", &|app| app.snapshot_ready);
    assert_eq!(texts(&app), ["Question 2"]);
}
