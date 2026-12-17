use super::*;
use cpui::{App, Ui, accesskit::Role};
use serde_json::json;
struct Fixture(crate::Conversation);
impl App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
fn fixture() -> Fixture {
    let mut app = crate::Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.product.prefs = json!({"language":"zh","theme":"light","themeId":"default"});
    let thread:arco_proto::ThreadSummary=serde_json::from_value(json!({"id":"fixture","nativeId":"fixture","agentId":"codex","title":"Fixture","cwd":"C:/fixture","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
    app.selected = "fixture".into();
    app.upsert(vec![thread.clone()]);
    app.product.thread = Some(thread);
    Fixture(app)
}
fn opened_fixture(items: Vec<Item>, has_more: bool) -> Fixture {
    let mut fixture = fixture();
    let thread = fixture.0.product.thread.clone().unwrap();
    fixture.0.update_model(crate::backend::Update::opened(
        fixture.0.generation,
        arco_proto::rpc::ThreadOpenResult {
            thread,
            items,
            has_more,
            seq: 17,
            options: vec![],
            commands: vec![],
            usage: Default::default(),
            queue: vec![],
        },
    ));
    fixture.0.finish_history_for_test();
    fixture
}
fn assert_history_request(
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
    generation: u64,
) {
    let mut reads = Vec::new();
    while let Ok(request) = requests.try_recv() {
        if let crate::backend::Command::Earlier(generation, thread, before, snapshot_seq) = request
        {
            reads.push((generation, thread, before, snapshot_seq));
        }
    }
    assert_eq!(reads, vec![(generation, "fixture".into(), 100, 17)]);
}
fn item(n: u64, kind: ItemKind) -> Item {
    Item {
        id: n.to_string(),
        ordinal: n,
        ts: None,
        turn_id: Some("turn".into()),
        kind,
    }
}
fn tool(n: u64) -> Item {
    item(n,ItemKind::ToolCall(serde_json::from_value(json!({"callId":n.to_string(),"kind":"execute","title":format!("command {n}"),"status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()))
}
fn has(d: &crate::test_driver::Driver<Fixture>, text: &str) -> bool {
    d.nodes()
        .iter()
        .any(|(_, n)| n.value().is_some_and(|v| v.contains(text)))
}
#[test]
fn collapsed_work_search_reveal_and_copy_use_the_same_visible_members() {
    let mut f = fixture();
    for item in [
        item(
            0,
            ItemKind::UserMessage {
                content: vec![arco_proto::ContentBlock::Text {
                    text: "steer".into(),
                }],
            },
        ),
        item(
            1,
            ItemKind::AgentMessage {
                text: "preamble 中文".into(),
                streaming: false,
            },
        ),
        tool(2),
        item(
            3,
            ItemKind::Reasoning {
                text: "reason details".into(),
                streaming: false,
            },
        ),
        item(
            4,
            ItemKind::AgentMessage {
                text: "final answer".into(),
                streaming: false,
            },
        ),
    ] {
        f.0.timeline.set(item);
    }
    check_collapsed_search(f)
}

fn check_collapsed_search(f: crate::work_projection::render_tests::Fixture) {
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
    let label = "已执行 3 步 · 运行 1 条命令";
    assert!(!has(&d, "preamble 中文"));
    assert!(has(&d, "final answer"));
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [0, 0, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [4, 0, 0],
            byte: usize::MAX,
        },
    };
    assert_eq!(
        d.app.0.timeline.selection_text(range),
        "steer\nfinal answer"
    );
    d.click(Role::Button, label);
    d.frame();
    assert!(has(&d, "preamble 中文"));
    assert_eq!(d.node(Role::Button, label).is_expanded(), Some(true));
    assert_eq!(
        d.app.0.timeline.selection_text(range),
        "steer\npreamble 中文\nfinal answer"
    );
    d.click(Role::Button, "思考 reason details");
    d.frame();
    assert!(has(&d, "reason details"));
    assert_eq!(
        d.app.0.timeline.selection_text(range),
        "steer\npreamble 中文\nreason details\nfinal answer"
    );
    d.app.0.timeline.projection.toggle(1);
    d.frame();
    d.app.0.product.finder.results =
        crate::application::FindResults::from_reply(&json!({"matches":[{"ordinal":1}]}));
    d.app.0.find_target();
    d.frame();
    d.frame();
    assert!(has(&d, "preamble 中文"));
}
#[test]
fn a_search_reveals_a_folded_answer_after_older_history_arrives() {
    let mut f = opened_fixture(
        vec![item(
            100,
            ItemKind::AgentMessage {
                text: "recent".into(),
                streaming: false,
            },
        )],
        true,
    );
    let (backend, mut requests) = crate::backend::Backend::recording();
    f.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
    d.app.0.product.finder.results =
        crate::application::FindResults::from_reply(&json!({"matches":[{"ordinal":1}]}));
    d.app.0.find_target();
    d.frame();
    assert_eq!(d.app.0.find_reveal, Some(1));
    assert!(d.app.0.loading);
    assert_history_request(&mut requests, d.app.0.generation);
    let older = vec![
        item(
            1,
            ItemKind::AgentMessage {
                text: "older preamble 中文".into(),
                streaming: false,
            },
        ),
        tool(2),
        item(
            3,
            ItemKind::AgentMessage {
                text: "older final".into(),
                streaming: false,
            },
        ),
    ];
    d.app.0.update_model(crate::backend::Update::Earlier(
        d.app.0.generation,
        arco_proto::rpc::ThreadItemsResult {
            items: older,
            has_more: false,
        },
    ));
    d.app.0.finish_history_for_test();
    d.frame();
    d.frame();
    assert!(has(&d, "older preamble 中文"));
    assert!(d.app.0.restore.is_none());
    assert!(d.app.0.find_reveal.is_none());
}
#[test]
fn a_group_header_bookmark_with_a_zero_row_first_member_stops_loading_history() {
    let mut f = fixture();
    let thread = f.0.product.thread.clone().unwrap();
    f.0.bookmarks.insert("fixture".into(), (1, usize::MAX, 0.));
    f.0.open("fixture".into());
    f.0.update_model(crate::backend::Update::opened(
        f.0.generation,
        arco_proto::rpc::ThreadOpenResult {
            thread,
            items: vec![
                item(
                    1,
                    ItemKind::AgentMessage {
                        text: "".into(),
                        streaming: false,
                    },
                ),
                tool(2),
                item(
                    3,
                    ItemKind::AgentMessage {
                        text: "final".into(),
                        streaming: false,
                    },
                ),
            ],
            has_more: true,
            seq: 0,
            options: vec![],
            commands: vec![],
            usage: Default::default(),
            queue: vec![],
        },
    ));
    f.0.finish_history_for_test();
    assert!(!f.0.timeline.rows.iter().any(|r| r.ordinal == 1));
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
    d.frame();
    assert!(d.app.0.restore.is_none());
    assert!(!d.app.0.loading);
    assert!(d.app.0.has_more);
}

#[test]
fn queued_messages_and_expanded_commands_fit_the_conversation_column() {
    use crate::{assets, test_driver::Driver};
    let commands = [
        r#"$ErrorActionPreference = 'Stop'; $installRoot = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA "Arco\bin"))"#,
        r#"$ErrorActionPreference = 'Stop'; Get-ChildItem -Path $installRoot -Filter "arco*.exe""#,
    ];
    for (width, dark, name) in [
        (1152., false, "queue-light"),
        (880., true, "queue-dark"),
        (390., false, "queue-narrow"),
    ] {
        let mut app = queued_fixture(dark, width, &commands);
        let (backend, mut recorded) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let height = if width < 480. { 850. } else { 620. };
        let mut d = Driver {
            r: cpui::Offscreen::with_fonts(width, height, 1., &assets::fonts(&app.product.prefs))
                .unwrap(),
            ctx: cpui::Context::new(cpui::Theme {
                motion: 0.,
                ..assets::theme(&app.product.prefs, dark)
            }),
            app: Pane(app),
        };
        for _ in 0..4 {
            d.frame();
        }
        let label = "已执行 2 步 · 运行 2 条命令";
        d.click(Role::Button, label);
        for _ in 0..4 {
            d.frame();
        }
        crate::render_tests::save(&d.r, name);
        assert_command_bounds(&d, width, commands);
        check_speed(&mut d, width, name, commands[0]);
        for (button, method) in [
            ("引导", "threads.steerQueued"),
            ("取消", "threads.cancelQueued"),
            ("退回编辑", "threads.editQueued"),
        ] {
            d.click(Role::Button, button);
            let mut sent = false;
            while let Ok(command) = recorded.try_recv() {
                if let crate::backend::Command::Rpc(request, name, params) = command
                    && name == method
                {
                    assert_eq!(params["queueId"], "queue-one");
                    assert_eq!(params["threadId"], d.app.0.selected);
                    if matches!(method, "threads.steerQueued" | "threads.cancelQueued") {
                        d.frame();
                        for action in ["引导", "取消", "退回编辑"] {
                            assert!(d.node(Role::Button, action).is_disabled());
                        }
                        d.app.0.reject_reply(request, "busy".into(), "busy".into());
                        d.frame();
                    }
                    sent = true;
                }
            }
            assert!(sent, "missing {method}");
        }
    }
}

struct Pane(crate::Conversation);
impl App for Pane {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        crate::assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
        ui.column().fill().children(|ui| self.0.conversation(ui));
    }
}
fn queued_fixture(dark: bool, width: f32, commands: &[&str]) -> crate::Conversation {
    use arco_proto::ToolContent;
    let mut app = crate::render_tests::conversation_fixture();
    app.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Running;
    app.timeline = Default::default();
    app.snapshot_ready = true;
    app.product.connected = true;
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.usage.output_speed = Some(arco_proto::OutputSpeed {
        tokens: 640,
        ms: 10000,
        approximate: true,
        basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
        elapsed_micros: None,
    });
    app.product.usage.last_turn = Some(arco_proto::TokenUsage {
        input: Some(12000),
        context_window: Some(100000),
        ..Default::default()
    });
    app.product.agents.push(serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap());
    for (i, command) in commands.iter().enumerate() {
        let mut step = tool(1 + i as u64);
        let ItemKind::ToolCall(call) = &mut step.kind else {
            unreachable!()
        };
        call.title = command.to_string();
        call.content.push(ToolContent::Terminal {
            command: Some(command.to_string()),
            cwd: None,
            output: "Arco.exe\n".into(),
            output_deferred: None,
            exit_code: Some(0),
        });
        app.timeline.set(step);
    }
    app.timeline.set(item(
        3,
        ItemKind::AgentMessage {
            text: "已找到桌面安装目录，正在核对程序路径。".into(),
            streaming: false,
        },
    ));
    add_queued_messages(&mut app, width);
    app
}
fn add_queued_messages(app: &mut crate::Conversation, width: f32) {
    use arco_proto::{ContentBlock, QueuedMessage};
    app.product.queue.push(QueuedMessage {
        id: "queue-one".into(),
        content: vec![ContentBlock::Text {
            text: "还有上下文都给我配置为 1m，950k 再压缩".into(),
        }],
    });
    if width < 900. {
        app.product.queue.push(QueuedMessage {
            id: "queue-two".into(),
            content: vec![
                ContentBlock::Text {
                    text: "检查日志并保留完整的配置文件和安装记录。".repeat(5),
                },
                ContentBlock::File {
                    name: None,
                    path: "C:/work/logs/install.log".into(),
                },
            ],
        });
    }
}
fn assert_command_bounds(d: &crate::test_driver::Driver<Pane>, width: f32, commands: [&str; 2]) {
    let nodes = d.nodes();
    let speed = d.node(Role::Button, "64.0 t/s").bounds().unwrap();
    assert!(
        speed.height() <= 28. && speed.x1 <= width as f64,
        "{speed:?}"
    );
    for (command, label) in commands.iter().zip(["命令 1", "命令 2"]) {
        let button = d.node(Role::Button, command);
        assert!(
            button
                .description()
                .is_some_and(|tip| tip.starts_with(label))
        );
    }
    assert!(!nodes.iter().any(|(_, n)| {
        n.role() != Role::Button
            && n.value()
                .or_else(|| n.label())
                .is_some_and(|v| v.contains("$installRoot"))
    }));
    let [first, second] = commands.map(|c| d.node(Role::Button, c).bounds().unwrap());
    assert!(
        first.height() >= 36. && second.y0 - first.y1 >= 4.,
        "{first:?}, {second:?}"
    );
    let edit = d.node(Role::Button, "退回编辑").bounds().unwrap();
    let steer = d.node(Role::Button, "引导").bounds().unwrap();
    let inset = ((width - 736.) * 0.5).max(20.) as f64;
    assert!(
        edit.x1 < steer.x0 && steer.x1 <= width as f64 - inset,
        "{edit:?} {steer:?}"
    );
    assert!(second.x0 >= inset && second.x1 <= width as f64 - inset);
}
fn check_speed(d: &mut crate::test_driver::Driver<Pane>, width: f32, name: &str, command: &str) {
    let speed = d.node(Role::Button, "64.0 t/s").bounds().unwrap();
    d.click(Role::Button, command);
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, &format!("{name}-detail"));
    assert_eq!(d.node(Role::Button, command).is_expanded(), Some(true));
    assert!(d.nodes().iter().any(|(_, n)| n.value() == Some(command)));
    if width == 1152. {
        d.ctx.input.pointer = Some((
            ((speed.x0 + speed.x1) * 0.5) as f32,
            ((speed.y0 + speed.y1) * 0.5) as f32,
        ));
        d.frame();
        std::thread::sleep(std::time::Duration::from_millis(550));
    } else {
        d.click(Role::Button, "64.0 t/s");
    }
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, &format!("{name}-speed"));
    let details = d.nodes();
    for text in ["640 tokens", "10.00 s"] {
        let bounds = details
            .iter()
            .find_map(|(_, n)| {
                (n.value() == Some(text) || n.label() == Some(text))
                    .then(|| n.bounds())
                    .flatten()
            })
            .expect(text);
        assert!(bounds.x0 >= 0. && bounds.x1 <= width as f64 && bounds.y1 < speed.y0);
    }
    d.ctx.input.pointer = None;
    if width != 1152. {
        d.click(Role::Button, "64.0 t/s");
    }
    for _ in 0..4 {
        d.frame();
    }
}

#[test]
fn expanded_work_groups_keep_a_virtual_window_and_fit_large_text() {
    let mut f = fixture();
    for n in 1..=2000 {
        f.0.timeline.set(tool(n));
    }
    let mut d = crate::test_driver::Driver::with_size(f, 640., 720.);
    let label = "已执行 2000 步 · 运行 2000 条命令";
    assert!(d.nodes().len() < 180);
    d.ctx.set_text_scale(cpui::TextScale::Fixed(1.5));
    d.frame();
    let bounds = d.node(Role::Button, label).bounds().unwrap();
    assert!(bounds.x0 >= 0. && bounds.x1 <= 640.);
    d.click(Role::Button, label);
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.nodes().len() < 220, "{} nodes", d.nodes().len());
    assert_eq!(d.app.0.timeline.projection.len(), 2001);
    d.app.0.timeline.delta("2000", "new output");
    d.frame();
    assert!(d.nodes().len() < 220);
}

#[path = "render_tests/grouping.rs"]
mod grouping;
