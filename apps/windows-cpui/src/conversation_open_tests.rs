use super::*;
use crate::test_driver::Driver;
use arco_proto::rpc::ThreadOpenResult;
use cpui::{
    Context, Offscreen, Theme,
    accesskit::{Node, Role},
};
use serde_json::json;

struct Page {
    conversation: Conversation,
    child: bool,
}

impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.conversation.product.prefs, ui.theme().is_dark());
        ui.column().fill().children(|ui| {
            if self.child {
                self.conversation.child_ui(ui);
            } else {
                self.conversation.conversation(ui);
            }
        });
    }
}

fn fixture(child: bool, width: f32) -> Driver<Page> {
    let mut conversation = crate::render_tests::conversation_fixture();
    conversation.product.prefs =
        json!({"language":"en","theme":"light","themeId":"default","chatFontSize":14.});
    conversation.product.connected = true;
    conversation.timeline = Timeline::default();
    if child {
        let mut thread = conversation.product.thread.clone().unwrap();
        thread.id = "codex:loading-child".into();
        thread.title = "Loading child".into();
        conversation.upsert(vec![thread.clone()]);
        conversation.open_child(thread.id, None);
    } else {
        conversation.open(conversation.selected.clone());
    }
    let fonts = assets::fonts(&conversation.product.prefs);
    let mut driver = Driver {
        r: Offscreen::with_fonts(width, 720., 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: Page {
            conversation,
            child,
        },
    };
    for _ in 0..3 {
        driver.frame();
    }
    driver
}

fn pump(driver: &mut Driver<Page>, updates: impl IntoIterator<Item = Update>) {
    driver.app.conversation.backend = Some(Backend::with_updates(updates));
    driver.app.conversation.pump_backend();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while driver
        .app
        .conversation
        .history
        .active(crate::history_load::Lane::Main)
        || driver
            .app
            .conversation
            .history
            .active(crate::history_load::Lane::Child)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "history preparation did not finish"
        );
        driver
            .app
            .conversation
            .poll_history(cpui::Waker::new(|| {}));
        driver.frame();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    for _ in 0..3 {
        driver.frame();
    }
}

fn has_text(driver: &Driver<Page>, text: &str) -> bool {
    driver
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
}

fn has_button(driver: &Driver<Page>, text: &str) -> bool {
    driver
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == Role::Button && node.label() == Some(text))
}

fn progress(driver: &Driver<Page>) -> Vec<Node> {
    driver
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::ProgressIndicator)
        .map(|(_, node)| node)
        .collect()
}

/// Empty open options trigger a separate model lookup. Check the history state
/// before completing that request, then let callers check the whole surface.
fn finish_model_lookup(driver: &mut Driver<Page>) {
    assert!(
        progress(driver)
            .iter()
            .all(|node| node.label() != Some("Loading…"))
    );
    let app = &mut driver.app.conversation;
    let request = app
        .product
        .pending
        .iter()
        .find_map(|(id, pending)| {
            matches!(pending, crate::application::Pending::Data("options", generation, _)
            if *generation == app.generation)
            .then_some(*id)
        })
        .expect("the model list was requested separately");
    let options = &crate::render_tests::conversation_fixture().product.options;
    app.receive_reply(
        request,
        json!({"options":options,"commands":[],"needsSession":false}),
    );
    for _ in 0..3 {
        driver.frame();
    }
}

fn opened(conversation: &Conversation, id: &str) -> ThreadOpenResult {
    ThreadOpenResult {
        thread: conversation.catalog[conversation.product.catalogue.ids[id]].clone(),
        items: vec![],
        has_more: false,
        seq: 0,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
        pending_requests: vec![],
    }
}

#[test]
fn opening_preview_is_bounded_and_belongs_to_the_target_only() {
    let mut d = fixture(false, 740.);
    let text = "New preview 中文";
    let app = &mut d.app.conversation;
    let mut thread = app.catalog[0].clone();
    thread.id = app.selected.clone();
    thread.preview = Some(text.into());
    app.product.thread = Some(thread);
    d.frame();
    assert!(has_text(&d, text));
    assert!(d.app.conversation.timeline.rows.is_empty());
    d.app.conversation.product.thread.as_mut().unwrap().preview = Some("文".repeat(800));
    d.frame();
    assert!(has_text(&d, &"文".repeat(170)));
    d.app.conversation.selected = "unrelated".into();
    d.frame();
    assert!(!has_text(&d, &"文".repeat(170)));
}

#[test]
fn opening_history_delays_the_spinner_but_keeps_the_reference_body_position() {
    for width in [600., 900.] {
        let mut driver = fixture(false, width);
        assert!(driver.app.conversation.history.show_loading_at.is_some());
        driver.app.conversation.history.show_loading_at =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        driver.frame();
        assert!(progress(&driver).is_empty());
        driver.app.conversation.history.show_loading_at = Some(std::time::Instant::now());
        driver.frame();
        let indicators = progress(&driver);
        let indicator = indicators
            .iter()
            .find(|node| node.label() == Some("Loading…"))
            .expect("The current history read must visibly report loading");
        let bounds = indicator.bounds().unwrap();
        assert!((bounds.x0 + bounds.x1 - f64::from(width)).abs() < 2.);
        assert!(bounds.y0 >= 112. && bounds.y0 < 130., "{bounds:?}");
        assert!(!has_text(&driver, "No messages yet."));
        assert!(!has_button(&driver, "Retry"));
    }
}

#[test]
fn failed_history_is_visible_and_retry_reopens_only_the_current_thread() {
    for code in ["not_found", "invalid_response"] {
        let mut driver = fixture(false, 900.);
        let generation = driver.app.conversation.generation;
        let selected = driver.app.conversation.selected.clone();
        let update = Update::ThreadFailed(
            generation,
            code.into(),
            "The history request timed out.".into(),
        );
        pump(&mut driver, [update]);
        assert!(has_text(&driver, "This thread could not be loaded."));
        assert!(has_text(&driver, "The history request timed out."));
        assert!(progress(&driver).is_empty());
        let retry = driver.node(Role::Button, "Retry").bounds().unwrap();
        assert!(retry.y0 > 200. && retry.y1 < 650., "{retry:?}");
        driver.click(Role::Button, "Retry");
        driver.frame();
        assert_eq!(driver.app.conversation.selected, selected);
        assert_eq!(driver.app.conversation.generation, generation + 1);
        assert!(driver.app.conversation.opening);
        assert!(driver.app.conversation.open_error.is_none());
        assert!(!has_text(&driver, "The history request timed out."));
        driver.app.conversation.history.show_loading_at = Some(std::time::Instant::now());
        driver.frame();
        assert!(!progress(&driver).is_empty());
    }
}

#[test]
fn catalogue_failure_does_not_interrupt_an_open_or_discard_its_buffered_events() {
    let mut driver = fixture(false, 900.);
    let mut thread = driver.app.conversation.product.thread.clone().unwrap();
    thread.id = "codex:next-history".into();
    thread.title = "Next history".into();
    driver.app.conversation.upsert(vec![thread.clone()]);
    driver.app.conversation.open(thread.id.clone());
    let generation = driver.app.conversation.generation;
    driver.app.conversation.event(
        1,
        ThreadEvent::ItemAdded {
            item: arco_proto::Item {
                id: "buffered".into(),
                ordinal: 0,
                ts: None,
                turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: "Buffered history event is retained.".into(),
                    streaming: false,
                },
            },
        },
    );
    pump(
        &mut driver,
        [Update::Failed("The catalogue could not be read.".into())],
    );
    assert!(driver.app.conversation.opening);
    assert!(driver.app.conversation.open_error.is_none());
    assert_eq!(driver.app.conversation.pending.len(), 1);
    driver.app.conversation.history.show_loading_at = Some(std::time::Instant::now());
    driver.frame();
    assert!(!progress(&driver).is_empty());
    assert!(!has_text(&driver, "This thread could not be loaded."));
    assert!(!has_button(&driver, "Retry"));
    let result = opened(&driver.app.conversation, &thread.id);
    pump(&mut driver, [Update::opened(generation, result)]);
    assert!(!driver.app.conversation.opening);
    assert!(driver.app.conversation.pending.is_empty());
    assert!(has_text(&driver, "Buffered history event is retained."));
    finish_model_lookup(&mut driver);
    assert!(progress(&driver).is_empty());
}

#[test]
fn late_history_success_and_failure_cannot_replace_the_new_thread_state() {
    let mut driver = fixture(false, 900.);
    let old_generation = driver.app.conversation.generation;
    let old = opened(&driver.app.conversation, &driver.app.conversation.selected);
    let mut next = old.thread.clone();
    next.id = "codex:next-history".into();
    next.title = "Next history".into();
    driver.app.conversation.upsert(vec![next.clone()]);
    driver.app.conversation.open(next.id.clone());
    let generation = driver.app.conversation.generation;
    pump(
        &mut driver,
        [
            Update::ThreadFailed(old_generation, "timeout".into(), "Obsolete failure".into()),
            Update::opened(old_generation, old.clone()),
        ],
    );
    assert_eq!(driver.app.conversation.selected, next.id);
    assert!(driver.app.conversation.opening);
    assert!(driver.app.conversation.open_error.is_none());
    assert!(!has_text(&driver, "Obsolete failure"));
    pump(
        &mut driver,
        [Update::ThreadFailed(
            generation,
            "timeout".into(),
            "Current failure".into(),
        )],
    );
    pump(&mut driver, [Update::opened(old_generation, old)]);
    assert_eq!(driver.app.conversation.selected, next.id);
    assert_eq!(
        driver.app.conversation.open_error.as_deref(),
        Some("Current failure")
    );
    assert!(has_text(&driver, "Current failure"));
}

#[test]
fn an_opened_empty_thread_and_a_new_draft_do_not_keep_a_loading_or_error_state() {
    let mut driver = fixture(false, 900.);
    let generation = driver.app.conversation.generation;
    pump(
        &mut driver,
        [Update::ThreadFailed(
            generation,
            "timeout".into(),
            "Previous failure".into(),
        )],
    );
    driver.click(Role::Button, "Retry");
    let generation = driver.app.conversation.generation;
    let result = opened(&driver.app.conversation, &driver.app.conversation.selected);
    pump(&mut driver, [Update::opened(generation, result)]);
    assert!(!driver.app.conversation.opening);
    assert!(driver.app.conversation.open_error.is_none());
    finish_model_lookup(&mut driver);
    assert!(progress(&driver).is_empty());
    assert!(has_text(&driver, "No messages yet."));
    assert!(!has_button(&driver, "Retry"));
    driver.app.conversation.new_thread(None);
    for _ in 0..3 {
        driver.frame();
    }
    assert!(!driver.app.conversation.opening);
    assert!(driver.app.conversation.open_error.is_none());
    assert!(!has_text(&driver, "No messages yet."));
    assert!(!has_text(&driver, "Previous failure"));
}

#[test]
fn disconnected_open_shows_the_specific_failure_without_an_endless_spinner() {
    let mut driver = fixture(false, 900.);
    pump(
        &mut driver,
        [Update::Disconnected(
            "The desktop connection closed.".into(),
        )],
    );
    assert!(!driver.app.conversation.opening);
    assert!(has_text(&driver, "The desktop connection closed."));
    assert!(progress(&driver).is_empty());
    assert!(driver.node(Role::Button, "Retry").is_disabled());
}

#[test]
fn a_short_first_page_fills_the_viewport_without_waiting_for_a_wheel_event() {
    let mut driver = fixture(false, 900.);
    let app = &mut driver.app.conversation;
    let mut result = opened(app, &app.selected);
    let message = |ordinal| arco_proto::Item {
        id: format!("row-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
            text: format!("Message {ordinal}"),
        }]),
    };
    result.has_more = true;
    result.items = vec![message(300)];
    let generation = app.generation;
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.update_model(Update::opened(generation, result));
    app.finish_history_for_test();
    for _ in 0..6 {
        driver.frame();
    }
    let earlier = |cmd: &Command| matches!(cmd, Command::Earlier(_, _, 300, _));
    let requested = std::iter::from_fn(|| commands.try_recv().ok())
        .filter(earlier)
        .count();
    assert_eq!(requested, 1);
    assert!(has_text(&driver, "Message 300"));
    let app = &mut driver.app.conversation;
    app.begin_history_earlier(
        generation,
        arco_proto::rpc::ThreadItemsResult {
            seq: None,
            items: (100..300).map(message).collect(),
            has_more: true,
        },
    );
    app.finish_history_for_test();
    for _ in 0..6 {
        driver.frame();
    }
    assert!(has_text(&driver, "Message 300"));
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok())
            .any(|cmd| matches!(cmd, Command::Earlier(..)))
    );
}

#[test]
fn latest_page_stays_at_the_end_and_older_history_waits_for_an_upward_scroll() {
    let mut driver = fixture(false, 900.);
    let mut result = opened(&driver.app.conversation, &driver.app.conversation.selected);
    result.has_more = true;
    result.items = (100..150)
        .map(|ordinal| arco_proto::Item {
            id: format!("latest-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: if ordinal == 149 {
                    "Latest visible message".into()
                } else {
                    format!("Earlier page message {ordinal}")
                },
            }]),
        })
        .collect();
    let generation = driver.app.conversation.generation;
    pump(&mut driver, [Update::opened(generation, result)]);
    finish_model_lookup(&mut driver);
    assert!(has_text(&driver, "Latest visible message"));
    assert!(!has_text(&driver, "Earlier page message 100"));
    let original = driver.app.conversation.selected.clone();
    driver
        .app
        .conversation
        .bookmarks
        .insert(original.clone(), crate::reading::Place::item(100, 0, -4.));
    let mut other = driver.app.conversation.product.thread.clone().unwrap();
    other.id = "codex:other-latest-page".into();
    driver.app.conversation.upsert(vec![other.clone()]);
    driver.app.conversation.open(other.id.clone());
    let mut other_result = opened(&driver.app.conversation, &other.id);
    other_result.items = vec![arco_proto::Item {
        id: "other-body".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
            text: "Other latest page".into(),
        }]),
    }];
    reject_stale_page(driver, other_result, original)
}

fn reject_stale_page(
    mut driver: crate::test_driver::Driver<crate::conversation_open_tests::Page>,
    other_result: arco_proto::rpc::ThreadOpenResult,
    original: String,
) {
    let other_generation = driver.app.conversation.generation;
    pump(
        &mut driver,
        [Update::opened(other_generation, other_result)],
    );
    let (backend, mut commands) = Backend::recording();
    driver.app.conversation.backend = Some(backend);
    driver.app.conversation.open(original);
    assert!(!driver.app.conversation.opening);
    let generation = driver.app.conversation.generation;
    for _ in 0..3 {
        driver.frame();
    }
    assert!(has_text(&driver, "Latest visible message"));
    assert!(!has_text(&driver, "Earlier page message 100"));
    assert!(progress(&driver).is_empty());
    while let Ok(command) = commands.try_recv() {
        assert!(matches!(command, Command::Subscriptions(_)));
    }
    driver.ctx.input.pointer = Some((450., 300.));
    driver.ctx.input.scroll = -100_000.;
    driver.frame();
    for _ in 0..3 {
        driver.frame();
    }
    let mut pages = 0;
    while let Ok(command) = commands.try_recv() {
        if let Command::Earlier(g, id, before, _) = command {
            assert_eq!(g, generation);
            assert_eq!(id, driver.app.conversation.selected);
            assert_eq!(before, 100);
            pages += 1;
        }
    }
    assert_eq!(pages, 1);
    assert!(driver.app.conversation.loading);
    assert_eq!(driver.app.conversation.timeline.item_count(), 50);
    driver.frame();
    assert!(
        !has_text(&driver, "Load older messages"),
        "the reader scrolling up loads older history; no button asks for it"
    );
}

fn live_item(id: &str, ordinal: u64, kind: arco_proto::ItemKind) -> arco_proto::Item {
    arco_proto::Item {
        id: id.into(),
        ordinal,
        ts: None,
        turn_id: Some("turn-1".into()),
        kind,
    }
}

fn texts(driver: &Driver<Page>) -> Vec<String> {
    driver
        .nodes()
        .iter()
        .flat_map(|(_, node)| [node.value().or(node.label()), node.description()])
        .flatten()
        .map(str::to_owned)
        .collect()
}

#[test]
fn running_clocks_survive_switches_missing_timestamps_and_short_pages() {
    use arco_proto::ThreadStatus;
    let mut d = fixture(false, 900.);
    let app = &mut d.app.conversation;
    let mut a = app.product.thread.clone().unwrap();
    a.status = ThreadStatus::Running;
    a.live = true;
    let mut b = a.clone();
    b.agent_id = "magpie".into();
    b.id = "magpie:second".into();
    app.upsert(vec![a.clone(), b.clone()]);
    let mut page = opened(app, &a.id);
    let mut sent = live_item("user", 3, arco_proto::ItemKind::user(vec![]));
    sent.ts = Some(crate::wall_time::now_ms() - 42_000);
    page.items.push(sent);
    let generation = app.generation;
    pump(&mut d, [Update::opened(generation, page)]);
    let app = &mut d.app.conversation;
    let first = app.working_since().unwrap();
    assert!(first.elapsed().as_secs() >= 41);
    app.open(b.id.clone());
    let mut page = opened(app, &b.id);
    page.items.push(live_item(
        "unstamped",
        1,
        arco_proto::ItemKind::user(vec![]),
    ));
    let generation = app.generation;
    pump(&mut d, [Update::opened(generation, page)]);
    let app = &mut d.app.conversation;
    let second = app.working_since().unwrap();
    assert!(second > first);
    app.open(a.id.clone());
    assert_eq!(app.working_since(), Some(first));
    app.reopen();
    let mut page = opened(app, &a.id);
    page.has_more = true;
    let mut step = live_item(
        "later",
        54,
        arco_proto::ItemKind::Reasoning {
            text: "checking".into(),
            streaming: true,
        },
    );
    step.ts = Some(crate::wall_time::now_ms());
    page.items.push(step);
    let generation = app.generation;
    pump(&mut d, [Update::opened(generation, page)]);
    assert_eq!(d.app.conversation.working_since(), Some(first));
    assert!(texts(&d).iter().any(|s| {
        s.rsplit_once("·  ")
            .map(|(_, time)| time)
            .and_then(|t| t.strip_suffix('s'))
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|secs| secs >= 41)
    }));
    crate::render_tests::save(&d.r, "turn-after-switch");
    let app = &mut d.app.conversation;
    app.open(b.id.clone());
    assert_eq!(app.working_since(), Some(second));
    app.product.connected = false;
    assert_eq!(app.working_since(), None);
    app.product.connected = true;
    assert_eq!(app.working_since(), Some(second));
    a.status = ThreadStatus::Idle;
    app.upsert(vec![a.clone()]);
    assert!(!app.product.catalogue.turn_clocks.contains_key(&a.id));
    a.status = ThreadStatus::Running;
    app.upsert(vec![a.clone()]);
    app.open(a.id);
    assert!(app.working_since().unwrap() > second);
    app.remove_threads(vec![b.id.clone()]);
    assert!(!app.product.catalogue.turn_clocks.contains_key(&b.id));
}

#[test]
fn a_running_turn_shows_progress_and_streams_its_thinking() {
    let mut driver = fixture(false, 900.);
    let mut thread = driver.app.conversation.product.thread.clone().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    driver.app.conversation.upsert(vec![thread.clone()]);
    let generation = driver.app.conversation.generation;
    let mut result = opened(&driver.app.conversation, &thread.id);
    result.thread = thread.clone();
    pump(&mut driver, [Update::opened(generation, result)]);
    let conversation = &mut driver.app.conversation;
    conversation.event(
        1,
        ThreadEvent::ItemAdded {
            item: live_item(
                "user",
                0,
                arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
                    text: "Is it broken?".into(),
                }]),
            ),
        },
    );
    for _ in 0..3 {
        driver.frame();
    }
    verify_streamed_progress(driver)
}

fn verify_streamed_progress(
    mut driver: crate::test_driver::Driver<crate::conversation_open_tests::Page>,
) {
    let shown = texts(&driver);
    eprintln!("after user: {shown:?}");
    assert!(shown.iter().any(|text| text == "Working"), "{shown:?}");
    driver.app.conversation.event(
        2,
        ThreadEvent::ItemAdded {
            item: live_item(
                "rs",
                1,
                arco_proto::ItemKind::Reasoning {
                    text: String::new(),
                    streaming: true,
                },
            ),
        },
    );
    for _ in 0..3 {
        driver.frame();
    }
    let shown = texts(&driver);
    eprintln!("after reasoning start: {shown:?}");
    assert!(
        shown.iter().any(|text| text.contains("Thinking")),
        "{shown:?}"
    );
    // The turn's own line stays, with its time.
    assert!(
        shown.iter().any(|text| text.starts_with("·  ")),
        "{shown:?}"
    );
    driver.app.conversation.event(
        3,
        ThreadEvent::TextDelta {
            item_id: "rs".into(),
            delta: "**Setting the work plan**".into(),
        },
    );
    for _ in 0..3 {
        driver.frame();
    }
    let shown = texts(&driver);
    eprintln!("after reasoning delta: {shown:?}");
    assert!(
        shown
            .iter()
            .any(|text| text.contains("Setting the work plan")),
        "{shown:?}"
    );
}

#[path = "conversation_open_tests/children.rs"]
mod children;
