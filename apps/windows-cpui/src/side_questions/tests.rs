mod composer;
mod selection;
mod toolbar;

use super::*;
use crate::{
    backend::{Backend, Command, Update},
    test_driver::Driver,
};
use arco_proto::{ContentBlock, ThreadStatus};
use cpui::accesskit::{Node, Rect, Role};
use tokio::sync::mpsc::UnboundedReceiver;

struct Fixture(Conversation);

impl cpui::App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

fn fixture(language: &str, dark: bool) -> (Fixture, UnboundedReceiver<Command>) {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.agents = serde_json::from_value(json!([{
        "id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    }]))
    .unwrap();
    app.product.prefs["language"] = json!(language);
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.connected = true;
    app.snapshot_ready = true;
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = ThreadStatus::Running;
    thread.live = true;
    let (backend, receiver) = Backend::recording();
    app.backend = Some(backend);
    (Fixture(app), receiver)
}

fn rpcs(receiver: &mut UnboundedReceiver<Command>) -> Vec<(u64, &'static str, Value)> {
    let mut result = Vec::new();
    while let Ok(command) = receiver.try_recv() {
        match command {
            Command::Rpc(id, method, params) => result.push((id, method, params)),
            // A message with a picture.
            Command::Submission(id, method, params) => {
                result.push((id, method, std::sync::Arc::unwrap_or_clone(params)));
            }
            _ => {}
        }
    }
    result
}

fn question(receiver: &mut UnboundedReceiver<Command>) -> (u64, Value) {
    let requests = rpcs(receiver);
    assert!(!requests.iter().any(|(_, method, _)| matches!(
        *method,
        "threads.send"
            | "threads.start"
            | "threads.interrupt"
            | "threads.fork"
            | "threads.sideQuestion"
            | "threads.respond"
            | "conversations.submit"
    )));
    let mut asks = requests
        .into_iter()
        .filter(|(_, method, _)| *method == "threads.sideChat");
    let (id, _, params) = asks.next().expect("one side question");
    assert!(asks.next().is_none());
    (id, params)
}

fn visible_text(driver: &Driver<Fixture>, text: &str) -> Node {
    driver
        .nodes()
        .into_iter()
        .find_map(|(_, node)| {
            (matches!(node.role(), Role::Label | Role::Heading)
                && [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|value| value.contains(text)))
            .then_some(node)
        })
        .unwrap_or_else(|| panic!("missing rendered text {text:?}"))
}

fn in_view(node: &Node, width: f32, height: f32) -> Rect {
    let bounds = node.bounds().expect("laid out control or text");
    assert!(
        bounds.x0 >= 0.
            && bounds.y0 >= 0.
            && bounds.x1 <= f64::from(width) + 1.
            && bounds.y1 <= f64::from(height) + 1.
            && bounds.x1 > bounds.x0
            && bounds.y1 > bounds.y0,
        "{node:?} is outside the window",
    );
    bounds
}

#[test]
fn sol_effort_and_speed_stay_in_the_side_panel() {
    for (width, dark) in [(1280., false), (770., true)] {
        let (mut app, mut wire) = fixture("zh", dark);
        let labels = words(&app.0.product.prefs);
        install_side_options(&mut app);
        let before = app.0.product.options.clone();
        app.0.open_side_chat();
        let mut d = Driver::with_size(app, width, 820.);
        let clock = std::cell::Cell::new(std::time::Instant::now());
        let settle = |d: &mut Driver<Fixture>| {
            for _ in 0..6 {
                clock.set(clock.get() + std::time::Duration::from_millis(60));
                d.ctx.input.time = Some(clock.get());
                d.frame();
            }
        };
        settle(&mut d);
        rpcs(&mut wire);
        let pick = |d: &mut Driver<Fixture>, label: &str, value: &str| {
            pick_option(d, label, value, width, dark, labels, &settle);
        };
        pick(&mut d, labels.effort, "Max");
        pick(&mut d, labels.speed, "Fast");
        crate::render_tests::save(
            &d.r,
            if dark {
                "options-narrow"
            } else {
                "options-wide"
            },
        );
        assert!(rpcs(&mut wire).is_empty());
        assert!(d.app.0.ask_side("First", None));
        let (id, first) = question(&mut wire);
        assert_eq!(
            first["inference"],
            json!({"effort":"max","serviceTier":"priority"})
        );
        d.app.0.receive_reply(id, json!({"answer":"One"}));
        settle(&mut d);
        pick(&mut d, labels.effort, labels.inherit);
        assert!(d.app.0.ask_side("Second", None));
        let (id, second) = question(&mut wire);
        assert_eq!(second["chatId"], first["chatId"]);
        assert_eq!(second["inference"], json!({"serviceTier":"priority"}));
        d.app.0.receive_reply(id, json!({"answer":"Two"}));
        settle(&mut d);
        pick(&mut d, labels.speed, labels.inherit);
        assert!(d.app.0.ask_side("Third", None));
        let (id, third) = question(&mut wire);
        assert_eq!(third["chatId"], first["chatId"]);
        assert!(third.get("inference").is_none());
        d.app.0.receive_reply(id, json!({"answer":"Three"}));
        assert_eq!(d.app.0.product.options, before);
        settle(&mut d);
        check_reset(&mut d, &mut wire, labels, pick);
    }
}

fn install_side_options(app: &mut Fixture) {
    let choices = |ids: &[&str]| {
        ids.iter()
            .map(|id| json!({"name":id,"value":id}))
            .collect::<Vec<_>>()
    };
    app.0.product.options=serde_json::from_value(json!([
                {"id":"model","category":"model","name":"Model","currentValue":"gpt-6.2-sol","choices":choices(&["gpt-6.2-sol"])},
                {"id":"effort","category":"thought_level","name":"Effort","currentValue":"high","choices":choices(&["low","medium","high","xhigh","max","ultra"])},
                {"id":"serviceTier","category":"other","name":"Speed","currentValue":"default","choices":choices(&["default","priority","ultrafast"])}
            ])).unwrap();
    app.0.product.thread.as_mut().unwrap().model = Some("gpt-6.2-sol".into());
}

fn pick_option(
    d: &mut Driver<Fixture>,
    label: &str,
    value: &str,
    width: f32,
    dark: bool,
    labels: &Words,
    settle: &impl Fn(&mut Driver<Fixture>),
) {
    d.click(Role::Button, label);
    settle(d);
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.label() == Some("Ultrafast"))
    );
    if value == "Max" {
        crate::render_tests::save(&d.r, if dark { "effort-narrow" } else { "effort-wide" });
    }
    if value == "Fast" {
        crate::render_tests::save(&d.r, if dark { "speed-narrow" } else { "speed-wide" });
    }
    let row = d.node(Role::ListBoxOption, value);
    in_view(&row, width, 820.);
    if value == labels.inherit {
        let kind = if label == labels.speed {
            "speed"
        } else {
            "effort"
        };
        let size = if dark { "narrow" } else { "wide" };
        crate::render_tests::save(&d.r, &format!("{kind}-selected-{size}"));
    }
    d.click_node(&row);
    settle(d);
}

fn check_reset(
    d: &mut Driver<Fixture>,
    wire: &mut UnboundedReceiver<Command>,
    labels: &Words,
    pick: impl Fn(&mut Driver<Fixture>, &str, &str),
) {
    pick(d, labels.effort, "Low");
    pick(d, labels.speed, "Standard");
    assert!(d.app.0.ask_side("Fourth", None));
    let (id, fourth) = question(wire);
    assert_eq!(
        fourth["inference"],
        json!({"effort":"low","serviceTier":"default"})
    );
    d.app.0.receive_reply(id, json!({"answer":"Four"}));
    d.app.0.close_side_chat();
    d.app.0.open_side_chat();
    assert!(
        d.app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .inference
            .inherits()
    );
}

#[test]
fn btw_keeps_a_draft_that_carries_a_file_attachment() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let thread = app.selected.clone();
    let file = ContentBlock::File {
        path: "C:/fixture/workspace/notes.md".into(),
        name: Some("notes.md".into()),
    };
    app.drafts
        .insert(thread.clone(), "/btw what is this?".into());
    app.product
        .composer
        .attachments
        .insert(thread.clone(), vec![file.clone()]);
    app.send_draft();
    assert_eq!(
        app.product.composer.attachments.get(&thread),
        Some(&vec![file])
    );
    assert_eq!(app.drafts[&thread], "/btw what is this?");
    assert!(rpcs(&mut wire).is_empty());
    assert!(!app.side_open());
}

#[test]
fn btw_is_reserved_when_unsupported_and_stays_out_of_the_main_queue() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let owner = app.selected.clone();
    app.product.agents.clear();
    app.drafts.insert(owner.clone(), "/btw question".into());
    app.send_draft();
    assert_eq!(app.drafts[&owner], "/btw question");
    assert!(app.side_open());
    assert!(rpcs(&mut wire).is_empty());
    assert_eq!(command("/btw-something"), None);
    assert_eq!(command(" /btw\t  question "), Some("question"));
}

#[test]
fn side_chat_survives_switch_but_clear_and_disconnect_invalidate_old_replies() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let parent = app.selected.clone();
    app.drafts
        .insert(parent.clone(), "/btw first question".into());
    app.send_draft();
    let (first, params) = question(&mut wire);
    assert_eq!(params["threadId"], parent);
    assert_eq!(params["question"], "first question");
    assert!(!app.drafts.contains_key(&parent));

    app.clear_side_chat();
    assert!(rpcs(&mut wire).iter().any(|(_, method, close)| {
        *method == "threads.closeSideChat" && close["chatId"] == params["chatId"]
    }));
    ignore_late_answer(&mut app, first);
    let (second, next) = question(&mut wire);
    assert_ne!(params["chatId"], next["chatId"]);
    app.update_model(Update::Disconnected("fixture offline".into()));
    app.receive_reply(second, json!({"answer":"stale result"}));
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(
        matches!(&panel.entries[0].state, Answer::Error(message) if message.contains("Reconnect"))
    );
    assert!(!panel.requested);
    assert!(panel.ended && panel.entries[0].archived);
    app.product.connected = true;
    assert!(!app.ask_side("retry after reconnect", Some(second)));
    assert!(rpcs(&mut wire).is_empty());
    app.restart_side_chat();
    assert!(app.ask_side("a new explicit question", None));
    let (pending, retry) = question(&mut wire);
    assert_ne!(retry["chatId"], next["chatId"]);
    assert_eq!(retry["requireExisting"], false);
    app.open("codex:another".into());
    assert!(!app.side_open());
    assert!(
        !rpcs(&mut wire)
            .iter()
            .any(|(_, method, _)| *method == "threads.closeSideChat")
    );
    app.recent.clear();
    app.sync_subscriptions();
    assert!(matches!(wire.try_recv(), Ok(Command::Subscriptions(ids)) if ids.contains(&parent)));
    app.open_side_chat();
    app.receive_reply(pending, json!({"answer":"Background answer"}));
    assert!(
        app.product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );
    app.open(parent);
    let restored = app.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(restored.chat, retry["chatId"].as_u64().unwrap());
    assert!(restored.requested && !restored.ended);
    let answer = restored.entries.last().unwrap();
    assert!(!answer.archived);
    assert!(matches!(&answer.state, Answer::Text(text) if text == "Background answer"));
}

#[test]
fn returning_while_a_side_question_runs_preserves_its_draft_and_followup() {
    let (Fixture(mut app), mut wire) = fixture("zh", false);
    let parent = app.selected.clone();
    app.open_side_chat();
    assert!(app.ask_side("检查主分支", None));
    let (id, first) = question(&mut wire);
    app.product.side_questions.panel.as_mut().unwrap().draft = "下一问".into();
    app.new_thread(None);
    assert!(!app.side_open());
    app.open(parent);
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(panel.busy());
    assert_eq!(panel.draft, "下一问");
    app.receive_reply(id, json!({"answer":"已确认主分支"}));
    let mut d = Driver::with_size(Fixture(app), 1440., 900.);
    for _ in 0..3 {
        d.frame();
    }
    visible_text(&d, "已确认主分支");
    crate::render_tests::save(&d.r, "side-chat-restored");
    assert!(d.app.0.ask_side("下一问", None));
    let (_, next) = question(&mut wire);
    assert_eq!(next["chatId"], first["chatId"]);
    assert_eq!(next["requireExisting"], true);
}

#[test]
fn offline_archives_do_not_evict_drafts_or_reopen_the_child_drawer() {
    let (Fixture(mut app), _wire) = fixture("en", false);
    let original = app.selected.clone();
    app.open_children(original.clone());
    app.open_side_chat();
    app.product.side_questions.panel.as_mut().unwrap().draft = "keep this".into();
    app.reload_child();
    assert!(app.side_open());
    app.close_side_chat();
    for n in 0..SIDE_CHAT_LIMIT {
        app.selected = format!("codex:{n}");
        app.open_side_chat();
        assert!(app.ask_side("question", None));
        app.park_side_chat();
    }
    app.side_link_lost();
    app.selected = original;
    app.open_side_chat();
    assert_eq!(
        app.product.side_questions.panel.as_ref().unwrap().draft,
        "keep this"
    );
}

#[test]
fn resync_keeps_the_workspace_in_front_of_a_background_chat() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    app.open_side_chat();
    assert!(app.ask_side("running", None));
    let (id, _) = question(&mut wire);
    app.show_workspace_at("files", "C:/workspace".into());
    app.reopen();
    assert!(app.workspace.open && !app.side_open());
    app.receive_reply(id, json!({"answer":"ready"}));
    app.open_side_chat();
    assert!(
        matches!(&app.product.side_questions.panel.as_ref().unwrap().entries[0].state, Answer::Text(text) if text == "ready")
    );
}

#[test]
fn background_side_chats_keep_twelve_active_questions_and_release_only_idle_handles() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    let mut pending = Vec::new();
    for n in 0..12 {
        app.selected = format!("codex:{n}");
        app.open_side_chat();
        assert!(app.ask_side("question", None));
        pending.push(question(&mut wire));
        app.park_side_chat();
    }
    app.selected = "codex:next".into();
    app.open_side_chat();
    assert!(!app.ask_side("blocked", None));
    assert!(app.status.contains("12"));
    assert!(rpcs(&mut wire).is_empty());
    app.product.side_questions.panel.as_mut().unwrap().draft = "unsent".into();
    app.park_side_chat();
    app.open_side_chat();
    assert_eq!(
        app.product.side_questions.panel.as_ref().unwrap().draft,
        "unsent"
    );
    app.receive_reply(pending[3].0, json!({"answer":"Done"}));
    app.receive_reply(pending[1].0, json!({"answer":"Later"}));
    assert!(app.ask_side("next", None));
    let requests = rpcs(&mut wire);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].1, "threads.closeSideChat");
    assert_eq!(requests[0].2["chatId"], pending[3].1["chatId"]);
    assert_eq!(requests[1].1, "threads.sideChat");
    app.park_side_chat();
    app.selected = "codex:3".into();
    app.open_side_chat();
    let saved = app.product.side_questions.panel.as_ref().unwrap();
    assert!(matches!(&saved.entries[0].state, Answer::Text(text) if text == "Done"));
    app.remove_threads(vec!["codex:4".into()]);
    assert!(
        rpcs(&mut wire)
            .iter()
            .any(|(_, method, p)| *method == "threads.closeSideChat"
                && p["chatId"] == pending[4].1["chatId"])
    );
    app.update_model(Update::Disconnected("offline".into()));
    assert!(app.product.side_questions.background.is_empty());
    assert!(
        !app.product
            .pending
            .values()
            .any(|p| matches!(p, Pending::SideQuestion { .. }))
    );
}

fn ignore_late_answer(app: &mut Conversation, first: u64) {
    let status = app.status.clone();
    app.update_model(Update::SideChatRejected(
        first,
        "busy".into(),
        "late close error".into(),
    ));
    app.receive_reply(first, json!({"answer":"late answer"}));
    assert_eq!(app.status, status);
    assert!(
        app.product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .entries
            .is_empty()
    );

    assert!(app.ask_side("second question", None));
}

#[test]
fn side_chat_renders_light_and_dark_and_quotes_to_the_main_draft() {
    for (width, dark, language) in [(1440., false, "en"), (770., true, "zh")] {
        let (mut app, mut wire) = fixture(language, dark);
        let parent = app.0.selected.clone();
        app.0.drafts.insert(parent.clone(), "Main draft".into());
        app.0.open_side_chat();
        assert!(rpcs(&mut wire).is_empty());
        let mut driver = Driver::with_size(app, width, 900.);
        for _ in 0..3 {
            driver.frame();
        }
        let label = assets::t("side.placeholder");
        driver.click(Role::MultilineTextInput, label);
        driver.type_text("Side question");
        driver.click(Role::Button, assets::t("side.ask"));
        let (id, ask) = question(&mut wire);
        assert_eq!(ask["question"], "Side question");
        assert_eq!(ask["follow"], true);
        driver.app.0.receive_reply(
            id,
            json!({
                "answer":"## Side result\n\n**Scoped answer**\n\n```rust\nlet side = 1;\n```",
            }),
        );
        for _ in 0..4 {
            driver.frame();
        }
        crate::render_tests::save(
            &driver.r,
            if dark {
                "btw-narrow-dark"
            } else {
                "btw-wide-light"
            },
        );
        assert_side_layout(&driver, width, label, dark);
        driver.click(Role::Button, assets::t("selection.quote"));
        assert!(driver.app.0.drafts[&parent].starts_with("Main draft\n\n> ## Side result"));
        driver.frame();
        assert!(
            driver
                .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                .value()
                .is_some_and(|text| text.contains("> ## Side result"))
        );
        assert!(
            !rpcs(&mut wire)
                .iter()
                .any(|(_, method, _)| *method == "threads.send")
        );
        assert_eq!(
            driver.app.0.product.thread.as_ref().unwrap().status,
            ThreadStatus::Running
        );
    }
}

fn assert_side_layout(driver: &Driver<Fixture>, width: f32, label: &str, dark: bool) {
    let main = in_view(
        &driver.node(Role::MultilineTextInput, assets::t("native.messageLabel")),
        width,
        900.,
    );
    let side = in_view(&driver.node(Role::MultilineTextInput, label), width, 900.);
    let clear = in_view(
        &driver.node(Role::Button, assets::t("side.clear")),
        width,
        900.,
    );
    let ask = in_view(
        &driver.node(Role::Button, assets::t("side.ask")),
        width,
        900.,
    );
    let quote = in_view(
        &driver.node(Role::Button, assets::t("selection.quote")),
        width,
        900.,
    );
    let heading = in_view(&visible_text(driver, "Side result"), width, 900.);
    let body = in_view(&visible_text(driver, "Scoped answer"), width, 900.);
    assert!(clear.y1 < heading.y0 && heading.y1 <= body.y0);
    assert!(body.y1 < quote.y0 && quote.y1 <= side.y0);
    assert!(side.y1 <= ask.y0);
    if dark {
        assert!(main.y1 <= clear.y0);
    } else {
        assert!(main.x1 <= side.x0 && main.x1 < quote.x0);
    }
}

#[test]
fn answer_links_use_the_thread_directory_and_keep_the_live_side_chat() {
    let (mut app, mut wire) = fixture("zh", false);
    app.0.product.cwd = "C:/unrelated".into();
    #[cfg(windows)]
    app.0.open_link("index.html");
    app.0.open_side_chat();
    assert!(app.0.ask_side("Show results", None));
    let (id, first) = question(&mut wire);
    app.0.receive_reply(id, json!({"answer":
        "[完整性能对照表](reports/full%20table.html#summary)\n\n[仍落后于 RocksDB 的项目清单](notes/items.md#L12)"
    }));
    app.0.product.side_questions.panel.as_mut().unwrap().draft = "下一条问题".into();
    let mut d = Driver::with_size(app, 1440., 860.);
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "side-local-links");
    d.click(Role::Link, "仍落后于 RocksDB 的项目清单");
    assert!(!d.app.0.side_open());
    assert!(d.app.0.workspace.open);
    assert_eq!(d.app.0.workspace.cwd, "C:/fixture/workspace");
    assert_eq!(d.app.0.workspace.path, "notes/items.md");
    assert_eq!(d.app.0.workspace.note_jump, Some(("source".into(), 12)));
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, assets::t("common.close"));
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.0.side_open());
    #[cfg(windows)]
    {
        d.click(Role::Link, "完整性能对照表");
        assert!(d.app.0.browser_open());
        assert!(!d.app.0.side_open());
        d.frame();
        d.click(Role::Button, "收起浏览器");
        assert!(d.app.0.side_open());
    }
    let panel = d.app.0.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(panel.draft, "下一条问题");
    assert!(panel.requested && !panel.entries[0].archived);
    assert!(
        !rpcs(&mut wire)
            .iter()
            .any(|(_, m, _)| *m == "threads.closeSideChat")
    );
    assert!(d.app.0.ask_side("Follow up", None));
    let (_, next) = question(&mut wire);
    assert_eq!(next["chatId"], first["chatId"]);
    assert_eq!(next["requireExisting"], true);
}

#[cfg(windows)]
#[test]
fn main_html_link_wins_over_the_side_pane_in_the_same_frame() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.timeline.set(arco_proto::Item {
        id: "main-report".into(),
        ordinal: 4,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::AgentMessage {
            text: "[Main report](reports/index.html)".into(),
            streaming: false,
        },
    });
    app.0.open_side_chat();
    let mut d = Driver::with_size(app, 1440., 900.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Link, "Main report");
    d.frame();
    assert!(d.app.0.browser_open() && !d.app.0.side_open());
    d.click(Role::Button, "Hide browser");
    assert!(d.app.0.side_open());
    assert!(
        !rpcs(&mut wire)
            .iter()
            .any(|(_, m, _)| *m == "threads.closeSideChat")
    );
}

#[cfg(windows)]
#[test]
fn internal_browser_keeps_a_pending_side_reply_and_draft() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("First", None));
    let (id, first) = question(&mut wire);
    app.0.receive_reply(
        id,
        json!({"answer":"[Preview](http://localhost:4321/report)"}),
    );
    assert!(app.0.ask_side("Second", None));
    let (pending, _) = question(&mut wire);
    app.0.product.side_questions.panel.as_mut().unwrap().draft = "Unsent".into();
    let mut d = Driver::with_size(app, 1440., 860.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Link, "Preview");
    assert!(d.app.0.browser_open() && !d.app.0.side_open());
    d.app
        .0
        .receive_reply(pending, json!({"answer":"Second answer"}));
    d.app.0.close_browser();
    assert!(d.app.0.side_open());
    let panel = d.app.0.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(panel.draft, "Unsent");
    assert!(matches!(&panel.entries[1].state, Answer::Text(text) if text == "Second answer"));
    assert!(
        !rpcs(&mut wire)
            .iter()
            .any(|(_, m, _)| *m == "threads.closeSideChat")
    );
    assert!(d.app.0.ask_side("Third", None));
    let (_, next) = question(&mut wire);
    assert_eq!(next["chatId"], first["chatId"]);
    assert_eq!(next["requireExisting"], true);
}

#[test]
fn side_chat_resizes_and_keeps_only_text_after_close() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.workspace.open = true;
    app.0.workspace.tab = "changes".into();
    app.0.open_side_chat();
    app.0.ask_side("Side question", None);
    let (id, _) = question(&mut wire);
    app.0.receive_reply(id, json!({"answer":"Kept answer"}));
    let mut driver = Driver::with_size(app, 1440., 900.);
    let labels = words(&driver.app.0.product.prefs);
    drag_divider(&mut driver, labels.resize);
    driver.click(Role::Button, labels.live);
    driver.frame();
    assert!(
        !driver
            .app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .following
    );
    driver.frame();
    crate::render_tests::save(&driver.r, "btw-fixed-side-chat");
    in_view(&visible_text(&driver, "Kept answer"), 1440., 900.);
    driver.app.0.close_side_chat();
    assert!(driver.app.0.workspace.open);
    assert_eq!(driver.app.0.workspace.tab, "changes");
    let entries = &driver.app.0.product.side_questions.recent[0].entries;
    assert!(entries[0].blocks.is_none());
    assert!(matches!(&entries[0].state, Answer::Text(text) if text == "Kept answer"));
    driver.app.0.open_side_chat();
    let panel = driver.app.0.product.side_questions.panel.as_ref().unwrap();
    assert_eq!(panel.entries.len(), 1);
    assert!(!panel.requested);
    driver.frame();
    in_view(&visible_text(&driver, labels.archive), 1440., 900.);
    in_view(&visible_text(&driver, "Kept answer"), 1440., 900.);
}

fn drag_divider(driver: &mut Driver<Fixture>, label: &str) {
    driver.frame();
    let bar = driver.node(Role::Splitter, label);
    let (x, y) = crate::test_driver::center(&bar);
    let zoom = driver.ctx.zoom();
    // The panel's edges and the room beside it.
    let pane = 1440. / zoom - 256. - (crate::surface::MARGIN + 2.);
    let original = split_width(pane, None);
    assert!((x - 257. - original).abs() < 2., "x={x}, zoom={zoom}");
    driver.ctx.input.pointer = Some((x, y));
    driver.ctx.input.pressed = true;
    driver.ctx.input.down = true;
    driver.frame();
    driver.ctx.input.pointer = Some((x - 100., y));
    driver.frame();
    driver.ctx.input.released = true;
    driver.ctx.input.down = false;
    driver.frame();
    assert!(
        driver
            .app
            .0
            .product
            .side_questions
            .share
            .is_some_and(|share| share < 0.56)
    );
}

const OTHER: &str = "codex:other";

fn add_other(app: &mut Conversation) {
    let mut other = app.catalog[0].clone();
    other.id = OTHER.into();
    app.upsert(vec![other]);
}

#[test]
fn btw_counts_the_other_panes_chat_before_sending() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    add_other(&mut app);
    for n in 0..SIDE_CHAT_LIMIT {
        app.selected = format!("codex:{n}");
        app.open_side_chat();
        assert!(app.ask_side("busy", None));
        if n + 1 < SIDE_CHAT_LIMIT {
            app.park_side_chat();
        }
    }
    app.open_beside(OTHER.into());
    rpcs(&mut wire);
    app.drafts.insert(OTHER.into(), "/btw keep me".into());
    app.send_draft();
    assert_eq!(app.drafts[OTHER], "/btw keep me");
    assert_eq!(app.product.side_questions.background.len(), SIDE_CHAT_LIMIT);
    assert!(rpcs(&mut wire).is_empty());
}

/// A question on its way, and another conversation in the list.
fn asked() -> (Conversation, u64) {
    let (Fixture(mut app), mut wire) = fixture("zh", false);
    add_other(&mut app);
    app.open_side_chat();
    assert!(app.ask_side("What is this?", None));
    let (id, _) = question(&mut wire);
    (app, id)
}

/// The conversation leaves its pane while the question waits, and comes back in another one.
fn moved_question() -> (Conversation, u64) {
    let (mut app, id) = asked();
    let first = app.selected.clone();
    app.open(OTHER.into());
    app.open_beside(first);
    (app, id)
}

#[test]
fn an_answer_follows_its_side_chat_to_another_pane() {
    let (mut app, id) = moved_question();
    app.deliver(Update::Reply(id, json!({"answer":"Done"})));
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(matches!(&panel.entries[0].state, Answer::Text(text) if text == "Done"));
}

#[test]
fn a_question_that_was_not_sent_follows_its_side_chat_too() {
    let (mut app, id) = moved_question();
    app.deliver(Update::SideChatOpenDeferred(id));
    let panel = app.product.side_questions.panel.as_ref().unwrap();
    assert!(matches!(&panel.entries[0].state, Answer::Error(_)));
    // Nothing was opened, so the next try may open it.
    assert!(!panel.requested);
}

/// The side panel stays when the focus goes to another conversation. What the user does in it is
/// still about its own.
#[test]
fn a_link_in_a_side_chat_opens_for_its_own_conversation() {
    let (mut app, id) = asked();
    let answer = "[the guide](https://docs.example.test/guide)";
    app.deliver(Update::Reply(id, json!({"answer": answer})));
    let owner = app.selected.clone();
    app.open_beside(OTHER.into());
    let mut d = Driver::with_size(Fixture(app), 1700., 900.);
    for _ in 0..4 {
        d.frame();
    }
    let found = (0..200).any(|_| {
        d.key(cpui::Key::Tab);
        let tree = d.ctx.accessibility();
        let mut nodes = tree.nodes.iter();
        nodes.any(|(id, node)| *id == tree.focus && node.label() == Some("the guide"))
    });
    assert!(found && d.app.0.selected == OTHER);
    d.key(cpui::Key::Enter);
    d.frame();
    let mut nodes = d.nodes().into_iter();
    assert!(nodes.any(|(_, node)| node.role() == Role::Dialog));
    assert_eq!(d.app.0.selected, owner);
}
