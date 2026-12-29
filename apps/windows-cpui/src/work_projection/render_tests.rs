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
            pending_requests: vec![],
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

#[test]
fn started_child_rows_spin_until_their_own_completion() {
    let mut f = fixture();
    // Native completion events carry an unqualified child ID; production parent IDs are agent-qualified.
    let mut root = f.0.product.thread.clone().unwrap();
    root.id = "codex:fixture".into();
    f.0.selected = root.id.clone();
    f.0.product.thread = Some(root.clone());
    f.0.upsert(vec![root]);
    let activity = |n, name: &str, kind: &str| {
        item(n, ItemKind::ToolCall(serde_json::from_value(json!({
            "callId":n.to_string(),"kind":"agent","title":kind,"status":"completed",
            "output":{"agentThreadId":name},"content":[],"locations":[],
            "childThreadIds": if kind == "started" {vec![format!("codex:{name}")]} else {vec![]}
        })).unwrap()))
    };
    for (i, name) in ["desktop_relay", "drive_relay", "mobile"]
        .into_iter()
        .enumerate()
    {
        let mut child = f.0.product.thread.clone().unwrap();
        child.id = format!("codex:{name}");
        child.title = name.into();
        child.parent = Some(arco_proto::ThreadParent {
            thread_id: f.0.selected.clone(),
            call_id: None,
            confidence: arco_proto::LinkConfidence::Exact,
            delegated: false,
        });
        f.0.upsert(vec![child]);
        f.0.timeline.set(activity(i as u64 + 1, name, "started"));
    }
    let mut d = crate::test_driver::Driver::with_size(f, 1152., 720.);
    let count = |d: &crate::test_driver::Driver<Fixture>, key| {
        d.nodes()
            .iter()
            .filter(|(_, n)| n.description() == Some(crate::assets::t(key)))
            .count()
    };
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "running-children");
    assert_eq!(count(&d, "status.running"), 3);
    let mut mobile = d
        .app
        .0
        .catalog
        .iter()
        .find(|t| t.id == "codex:mobile")
        .unwrap()
        .clone();
    mobile.can_accept_direct_input = Some(false);
    mobile.resumable = false;
    d.app.0.upsert(vec![mobile]);
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(count(&d, "status.running"), 2);
    d.app.0.timeline.set(activity(4, "mobile", "completed"));
    for _ in 0..3 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "completed-child");
    assert_eq!(count(&d, "status.running"), 2);
    assert_eq!(count(&d, "notify.finished"), 1);
}

#[test]
fn an_open_turn_review_gains_earlier_files_without_retargeting_comments() {
    let change = |n, path: &str| {
        let mut row = tool(n);
        let ItemKind::ToolCall(call) = &mut row.kind else {
            unreachable!()
        };
        call.kind = ToolKind::Edit;
        call.content.push(arco_proto::ToolContent::Diff {
            path: path.to_owned(),
            old_text: Some("old".into()),
            new_text: Some("new".into()),
            unified: None,
        });
        row
    };
    let mut f = fixture();
    f.0.timeline.set(change(5, "src/b.rs"));
    f.0.timeline.set(item(
        6,
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            usage: None,
            duration_ms: None,
        },
    ));
    let mut d = crate::test_driver::Driver::with_size(f, 1450., 800.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "查看");
    d.frame();
    assert_eq!(d.app.0.workspace.review["snapshot"], "turn:6:5:0");
    let app = &mut d.app.0;
    app.workspace.note = "keep draft".into();
    app.begin_history_earlier(
        app.generation,
        arco_proto::rpc::ThreadItemsResult {
            seq: None,
            items: vec![change(1, "src/a.rs"), change(2, "src/b.rs")],
            has_more: false,
        },
    );
    app.finish_history_for_test();
    for _ in 0..5 {
        d.frame();
    }
    assert_eq!(d.app.0.workspace.path, "src/b.rs");
    assert_eq!(d.app.0.workspace.review["snapshot"], "turn:6:5:0");
    assert_eq!(d.app.0.workspace.note, "keep draft");
    assert!(has(&d, "2 / 2"));
    crate::render_tests::save(&d.r, "turn-paged");
    let (_, file) = d
        .nodes()
        .into_iter()
        .find(|(_, node)| {
            node.role() == Role::Button
                && node.label() == Some("src/a.rs")
                && node.bounds().is_some_and(|b| b.x0 > 1000.)
        })
        .expect("new file in the right-hand tree");
    d.click_node(&file);
    d.frame();
    assert_eq!(d.app.0.workspace.path, "src/a.rs");
    assert_eq!(d.app.0.workspace.review["snapshot"], "turn:6:1:0");
}

#[test]
fn visible_change_card_follows_replacements_and_turn_boundaries() {
    let change = |path: &str| {
        let mut row = tool(1);
        let ItemKind::ToolCall(call) = &mut row.kind else {
            unreachable!()
        };
        call.kind = ToolKind::Edit;
        call.content.push(arco_proto::ToolContent::Diff {
            path: path.into(),
            old_text: Some("old".into()),
            new_text: Some("new".into()),
            unified: None,
        });
        row
    };
    let end = |at| {
        item(
            at,
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
        )
    };
    let mut f = fixture();
    f.0.timeline.set(change("before.rs"));
    f.0.timeline.set(end(4));
    let mut d = crate::test_driver::Driver::with_size(f, 1152., 720.);
    d.frame();
    d.node(Role::Button, "before.rs");
    d.app.0.timeline.set(change("after.rs"));
    d.frame();
    d.node(Role::Button, "after.rs");
    let mut foreign = end(4);
    foreign.turn_id = Some("other".into());
    d.app.0.timeline.set(foreign);
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.label() == Some("after.rs") && n.role() == Role::Button)
    );
    d.app.0.timeline.set(end(4));
    d.frame();
    d.node(Role::Button, "after.rs");
    d.app.0.timeline.set(item(3, ItemKind::user(vec![])));
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.label() == Some("after.rs") && n.role() == Role::Button)
    );
}

#[test]
fn completed_turn_groups_file_changes_and_keeps_other_turns_out() {
    let mut f = fixture();
    f.0.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: "test".into(),
        protocol_version: 1,
        platform: "windows".into(),
        hostname: "fixture".into(),
        home_dir: "C:/fixture".into(),
        data_dir: "C:/fixture/.arco".into(),
        remote_client: false,
        full_access: true,
        relay_actions_v1: false,
        content_connections: false,
    });
    for (n, path) in [
        "src/main.rs",
        "src/assets.rs",
        "src/main.rs",
        "docs/guide.md",
        "src/ui.rs",
        "src/worker.rs",
        "failed.rs",
        "different.rs",
    ]
    .iter()
    .enumerate()
    {
        let mut change = tool(n as u64 + 1);
        if n == 7 {
            change.turn_id = Some("elsewhere".into());
        }
        let ItemKind::ToolCall(call) = &mut change.kind else {
            unreachable!()
        };
        call.kind = ToolKind::Edit;
        if n == 6 {
            call.status = ToolStatus::Failed;
        }
        call.content.push(arco_proto::ToolContent::Diff {
            path: path.to_string(),
            old_text: Some("previous".into()),
            new_text: Some("updated".into()),
            unified: None,
        });
        f.0.timeline.set(change);
    }
    f.0.timeline.set(item(
        9,
        ItemKind::AgentMessage {
            text: "已更新相关文件。".into(),
            streaming: false,
        },
    ));
    let mut d = crate::test_driver::Driver::with_size(f, 1152., 720.);
    assert!(!has(&d, "src/main.rs"));
    d.app.0.timeline.set(item(
        10,
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            usage: None,
            duration_ms: Some(100),
        },
    ));
    for _ in 0..5 {
        d.frame();
    }
    d.node(Role::Button, "5 个文件有改动");
    d.node(Role::Button, "提交并创建 PR");
    d.node(Role::Button, "撤销更改");
    crate::render_tests::save(&d.r, "turn-changes");
    d.click(Role::Button, "再显示 2 个文件");
    d.frame();
    d.node(Role::Button, "src/worker.rs");
    d.click(Role::Button, "src/main.rs");
    for _ in 0..5 {
        d.frame();
    }
    assert!(has(&d, "updated"));
    assert_eq!(d.app.0.workspace.tab, "turn");
    assert_eq!(d.app.0.workspace.path, "src/main.rs");
    assert!(!has(&d, "failed.rs") && !has(&d, "different.rs"));
    crate::render_tests::save(&d.r, "turn-review");
    d.click(Role::Button, "1");
    d.frame();
    d.node(Role::MultilineTextInput, crate::assets::t("review.add"));
    d.type_text("Keep this change local");
    d.frame();
    crate::render_tests::save(&d.r, "turn-comment");
    d.key(cpui::Key::Enter);
    assert!(d.app.0.product.pending_sends.is_empty());
    d.frame();
    let note = &d.app.0.product.composer.reviews["fixture"][0];
    assert!(note.message().contains("main.rs:1"));
    assert_eq!(note.text(), "Keep this change local");
    assert!(note.message().contains("#10") && note.message().contains("编辑 #1 "));
    let saved = serde_json::to_vec(note).unwrap();
    let restored: crate::review::Draft = serde_json::from_slice(&saved).unwrap();
    assert_eq!(&restored, note);
    assert!(d.app.0.workspace.selection.is_none());
    d.frame();
    crate::render_tests::save(&d.r, "turn-comment-staged");
    d.click(Role::Button, "src");
    d.frame();
    assert!(!has(&d, "worker.rs"));
    d.click(Role::Button, "src");
    d.frame();
    d.click(Role::Button, "›");
    d.frame();
    assert_eq!(d.app.0.workspace.review["snapshot"], "turn:10:3:0");
    assert!(
        d.app.0.workspace.review["notes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    d.click(Role::Button, "1");
    d.frame();
    d.click(Role::MultilineTextInput, crate::assets::t("review.add"));
    d.type_text("Keep this change local");
    d.frame();
    d.click(Role::Button, crate::assets::t("common.save"));
    d.frame();
    let notes = &d.app.0.product.composer.reviews["fixture"];
    assert_eq!(notes.len(), 2);
    assert_ne!(notes[0].label(false), notes[1].label(false));
    assert!(notes[1].message().contains("#10") && notes[1].message().contains("编辑 #3 "));
    d.app.0.workspace.open = false;
    // Another computer undoes and commits as well, unless its Arco is older.
    let info = d.app.0.product.host.app_info.as_mut().unwrap();
    info.remote_client = true;
    d.frame();
    d.node(Role::Button, "撤销更改");
    d.app.0.product.host.app_info.as_mut().unwrap().full_access = false;
    d.frame();
    assert!(!has(&d, "撤销更改"));
    d.click(Role::Button, "查看");
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.0.workspace.open);
    assert_eq!(d.app.0.workspace.path, "docs/guide.md");
    d.app.0.workspace.open = false;
    let info = d.app.0.product.host.app_info.as_mut().unwrap();
    (info.remote_client, info.full_access) = (false, true);
    d.app.0.product.prefs["sidebarCollapsed"] = json!(true);
    d.app.0.product.prefs["theme"] = json!("dark");
    let mut d = crate::test_driver::Driver::with_size(d.app, 390., 750.);
    for _ in 0..5 {
        d.frame();
    }
    for title in ["撤销更改", "查看", "提交并创建 PR"] {
        let b = d.node(Role::Button, title).bounds().unwrap();
        assert!(b.x0 >= 0. && b.x1 <= 390. && b.y1 <= 750., "{title}: {b:?}");
    }
    crate::render_tests::save(&d.r, "turn-changes-narrow");
    d.click(Role::Button, "5 个文件有改动");
    d.frame();
    assert!(!has(&d, "src/main.rs"));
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
            ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: "steer".into(),
            }]),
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
            seq: None,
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
    f.0.bookmarks.insert(
        "fixture".into(),
        crate::reading::Place::item(1, usize::MAX, 0.),
    );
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
            pending_requests: vec![],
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

/// After a stop the queue waits for the user, who can send one of the messages as it is.
#[test]
fn a_queue_that_waits_for_the_user_offers_to_send_its_messages() {
    use crate::{assets, test_driver::Driver};
    use arco_proto::{StopReason, ThreadStatus};
    for (width, dark, name) in [
        (880., false, "queue-stopped-light"),
        (880., true, "queue-stopped-dark"),
        (390., false, "queue-stopped-narrow"),
    ] {
        let mut app = queued_fixture(dark, width, &[]);
        app.product.thread.as_mut().unwrap().status = ThreadStatus::Idle;
        app.timeline.set(item(
            4,
            ItemKind::Notice {
                level: arco_proto::NoticeLevel::Info,
                text: "已停止，排队的消息会在你的下一条消息之后发出。".into(),
                detail: None,
            },
        ));
        app.timeline.set(item(
            5,
            ItemKind::TurnEnd {
                stop_reason: StopReason::Cancelled,
                usage: None,
                duration_ms: Some(12_000),
            },
        ));
        let (backend, mut recorded) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let fonts = assets::fonts(&app.product.prefs);
        let mut d = Driver {
            r: cpui::Offscreen::with_fonts(width, 560., 1., &fonts).unwrap(),
            ctx: cpui::Context::new(cpui::Theme {
                motion: 0.,
                ..assets::theme(&app.product.prefs, dark)
            }),
            app: Pane(app),
        };
        for _ in 0..4 {
            d.frame();
        }
        crate::render_tests::save(&d.r, name);
        let nodes = d.nodes();
        let offers = |label: &str| {
            let named = nodes.iter().filter(|(_, node)| node.label() == Some(label));
            named
                .filter(|(_, node)| node.role() == Role::Button)
                .count()
        };
        assert_eq!((offers("引导"), offers("停止并发送")), (0, 0));
        // The composer has a button of this name as well, which comes last.
        let queued = d.app.0.product.queue.len();
        assert_eq!(offers("发送"), queued + 1);
        assert_eq!(offers("退回编辑"), queued);
        d.click(Role::Button, "发送");
        let sent = std::iter::from_fn(|| recorded.try_recv().ok()).find_map(|command| {
            let crate::backend::Command::Rpc(_, method, params) = command else {
                return None;
            };
            (method == "threads.steerQueued").then_some(params)
        });
        let sent = sent.expect("the first message is sent");
        assert_eq!(sent["queueId"], "queue-one");
        assert!(sent["stopAndSend"].is_null());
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
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    // Only an attached session has queued messages, and only it can be steered.
    thread.live = true;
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
        }]
        .into(),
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
            ]
            .into(),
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
        first.height() >= 28.
            && first.height() <= 36.
            && second.y0 >= first.y1 - 0.5
            && second.y0 - first.y1 <= 2.,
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

#[test]
fn history_preserves_a_readable_reply_between_prompts_even_with_a_shared_turn_id() {
    let mut items = Vec::new();
    // No turn_end rows, the same native turn throughout. Previously the first
    // two responses disappeared into the work group before the third answer.
    for n in 0..3 {
        let at = 1 + n * 4;
        items.push(item(
            at,
            ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: format!("问题 {}：请检查这一项。", n + 1),
            }]),
        ));
        items.push(item(
            at + 1,
            ItemKind::AgentMessage {
                text: format!("第 {} 条回复：检查结果保留在正文里。", n + 1),
                streaming: false,
            },
        ));
        items.push(tool(at + 2));
        items.push(tool(at + 3));
    }
    let f = opened_fixture(items, false);
    let mut d = crate::test_driver::Driver::with_size(f, 1152., 940.);
    for _ in 0..8 {
        d.frame();
    }
    for n in 0..3 {
        assert!(
            has(&d, &format!("第 {} 条回复", n + 1)),
            "hidden answer {n}"
        );
        assert!(!has(&d, &format!("command {}", 3 + n * 4)));
    }
    crate::render_tests::save(&d.r, "history-readable-replies");
}

fn image_step(n: u64, name: &str, path: Option<&str>, data: Option<String>) -> Item {
    let title = if name == "imageView" {
        "View image"
    } else {
        "Generated image"
    };
    let locations: Vec<_> = path
        .map(|path| json!({"path": path, "line": null}))
        .into_iter()
        .collect();
    let content: Vec<_> = data
        .map(|data| json!({"type": "image", "mimeType": "image/png", "data": data}))
        .into_iter()
        .collect();
    let call = json!({"callId": n.to_string(), "kind": "read", "name": name, "title": title,
        "status": "completed", "content": content, "locations": locations, "childThreadIds": []});
    item(n, ItemKind::ToolCall(serde_json::from_value(call).unwrap()))
}

fn answer(n: u64, text: &str) -> Item {
    item(
        n,
        ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        },
    )
}

/// The pictures that can be opened, from left to right.
fn pictures(d: &crate::test_driver::Driver<Fixture>) -> Vec<cpui::accesskit::Node> {
    let mut nodes: Vec<_> = d
        .nodes()
        .into_iter()
        .map(|(_, node)| node)
        .filter(|node| {
            node.role() == Role::Button
                && node.label() == Some(crate::assets::t("native.previewImage"))
        })
        .collect();
    // A wide picture reaches past its tile, which shows the middle of it.
    let middle = |node: &cpui::accesskit::Node| {
        let at = node.bounds().unwrap();
        at.x0 + at.x1
    };
    nodes.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    nodes
}

fn dialog(d: &crate::test_driver::Driver<Fixture>) -> bool {
    d.nodes()
        .iter()
        .any(|(_, node)| node.role() == Role::Dialog)
}

/// Draws frames and answers each picture's read as the core does, until `done`.
fn read_pictures(
    d: &mut crate::test_driver::Driver<Fixture>,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
    done: impl Fn(&crate::test_driver::Driver<Fixture>) -> bool,
) -> Vec<(String, Option<u64>)> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut read = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        d.frame();
        while let Ok(command) = requests.try_recv() {
            let crate::backend::Command::Rpc(id, method, params) = command else {
                continue;
            };
            if !matches!(method, "workspace.inlineImage" | "workspace.readFile") {
                continue;
            }
            let path = params["path"].as_str().unwrap().to_owned();
            let edge = params["edge"].as_u64();
            read.push((path.clone(), edge));
            let file = std::path::Path::new(params["cwd"].as_str().unwrap()).join(&path);
            let Ok(image) = image::ImageReader::open(file).map(|file| file.decode().unwrap())
            else {
                d.app.0.update_model(crate::backend::Update::Rejected(
                    id,
                    "bad_request".into(),
                    "File does not exist".into(),
                ));
                continue;
            };
            let full = [image.width(), image.height()];
            let shown = match edge {
                Some(edge) => image.thumbnail(edge as u32, edge as u32),
                None => image,
            };
            let mut png = std::io::Cursor::new(Vec::new());
            shown.write_to(&mut png, image::ImageFormat::Png).unwrap();
            let mut content = json!({"kind": "image", "mimeType": "image/png",
                "base64": STANDARD.encode(png.into_inner())});
            if edge.is_some() {
                content["fullSize"] = json!(full);
            }
            let reply = if method == "workspace.readFile" {
                json!({"content": content})
            } else {
                content
            };
            d.app.0.receive_reply(id, reply);
        }
        if done(d) {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{} pictures, read {read:?}",
            pictures(d).len()
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn save_diagram(folder: &std::path::Path, name: &str, png: String) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let path = folder.join(name);
    std::fs::write(&path, STANDARD.decode(png).unwrap()).unwrap();
    path.to_str().unwrap().replace('\\', "/")
}

#[test]
fn pictures_stay_in_their_steps_and_open_from_there() {
    let folder = tempfile::tempdir().unwrap();
    let first = save_diagram(folder.path(), "drawing-0.png", test_diagram(900, false));
    let wide = save_diagram(folder.path(), "drawing-1.png", diagram_png(2048, 341, true));
    let mut app = fixture();
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    for step in [
        tool(1),
        tool(2),
        image_step(3, "imageGeneration", Some(&first), None),
        image_step(4, "imageView", Some(&format!("file:///{wide}")), None),
        image_step(5, "imageGeneration", None, Some(test_diagram(300, true))),
        tool(6),
        answer(7, "Three images above"),
    ] {
        app.0.timeline.set(step);
    }
    let mut d = crate::test_driver::Driver::with_size(app, 1140., 1070.);
    let read = read_pictures(&mut d, &mut requests, |d| pictures(d).len() == 3);
    // Only a thumbnail of each file is read, and the third is in the call itself.
    let mut read: Vec<_> = read
        .iter()
        .map(|(path, edge)| (path.rsplit('/').next().unwrap(), *edge))
        .collect();
    read.sort_unstable();
    assert_eq!(
        read,
        [("drawing-0.png", Some(192)), ("drawing-1.png", Some(192))]
    );
    // The gallery takes no row of its own: the group's summary, and the reply.
    assert_eq!(d.app.0.timeline.projection.len(), 2);
    let header = d
        .nodes()
        .into_iter()
        .map(|(_, node)| node)
        .find(|node| {
            node.role() == Role::Button
                && node
                    .label()
                    .is_some_and(|label| label.starts_with("已执行 6 步"))
        })
        .expect("group");
    assert!(header.label().unwrap().contains("3 张图片"));
    let row = header.bounds().unwrap();
    let tiles = pictures(&d);
    for pair in tiles.windows(2) {
        let (a, b) = (pair[0].bounds().unwrap(), pair[1].bounds().unwrap());
        assert!((a.y0 + a.y1 - b.y0 - b.y1).abs() < 4., "{a:?} {b:?}");
    }
    for tile in &tiles {
        let at = tile.bounds().unwrap();
        let middle = (at.y0 + at.y1) / 2.;
        assert!(row.y0 < middle && middle < row.y1, "{at:?} {row:?}");
    }
    assert!(!has(&d, "drawing-"));
    crate::render_tests::save(&d.r, "codex-image-results");

    // The viewer opens the file itself, in its own size.
    d.click_node(&tiles[1]);
    read_pictures(&mut d, &mut requests, |d| {
        d.app.0.viewer.shows_whole() && has(d, "2048 × 341")
    });
    assert!(dialog(&d));
    crate::render_tests::save(&d.r, "codex-image-zoom");
    d.key(cpui::Key::Escape);
    for _ in 0..3 {
        d.frame();
    }
    assert!(!dialog(&d));

    // An open group names each picture on its own step, whose whole row opens it.
    d.click_node(&header);
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(d.app.0.timeline.projection.len(), 8);
    assert!(pictures(&d).is_empty());
    let step = |d: &crate::test_driver::Driver<Fixture>, label: &str| {
        d.nodes()
            .into_iter()
            .map(|(_, node)| node)
            .find(|node| node.role() == Role::Button && node.label() == Some(label))
    };
    assert!(step(&d, "生成图片").is_some());
    crate::render_tests::save(&d.r, "codex-image-steps");
    d.click_node(&step(&d, "查看图片 drawing-1.png").expect("the viewed image's step"));
    for _ in 0..3 {
        d.frame();
    }
    assert!(dialog(&d));
}

/// Draws a recorded `threads.open` result with the pictures it names, for a look at a real gallery.
#[test]
#[ignore = "needs ARCO_PAGE, a threads.open result recorded from a core"]
fn a_recorded_page_keeps_its_gallery_in_the_steps() {
    let page = std::fs::read(std::env::var_os("ARCO_PAGE").expect("ARCO_PAGE")).unwrap();
    let page: arco_proto::rpc::ThreadOpenResult = serde_json::from_slice(&page).unwrap();
    let mut app = opened_fixture(page.items, page.has_more);
    app.0.product.thread.as_mut().unwrap().cwd = page.thread.cwd;
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1280., 900.);
    let settled = std::cell::Cell::new(0);
    let read = read_pictures(&mut d, &mut requests, |_| {
        settled.set(settled.get() + 1);
        settled.get() > 400
    });
    eprintln!("{} pictures were read", read.len());
    crate::render_tests::save(&d.r, "recorded-gallery-end");
    for (n, name) in [(4, "recorded-gallery-middle"), (40, "recorded-gallery-top")] {
        for _ in 0..n {
            d.ctx.input.pointer = Some((760., 420.));
            d.ctx.input.scroll = -600.;
            d.frame();
        }
        settled.set(200);
        read_pictures(&mut d, &mut requests, |_| {
            settled.set(settled.get() + 1);
            settled.get() > 400
        });
        crate::render_tests::save(&d.r, name);
    }
}

#[test]
fn a_long_gallery_shows_its_last_pictures_and_counts_the_rest() {
    let mut app = fixture();
    for n in 1..=5 {
        let data = test_diagram(80 + n as u32, false);
        app.0
            .timeline
            .set(image_step(n, "imageView", None, Some(data)));
    }
    let mut d = crate::test_driver::Driver::with_size(app, 760., 640.);
    let (_backend, mut requests) = crate::backend::Backend::recording();
    read_pictures(&mut d, &mut requests, |d| pictures(d).len() == 3);
    assert!(has(&d, "+2"));
    assert_eq!(d.app.0.timeline.projection.len(), 1);
    assert!(!dialog(&d));
}

#[test]
fn a_missing_picture_says_so_and_a_reply_keeps_its_link() {
    let folder = tempfile::tempdir().unwrap();
    let gone = folder.path().join("gone.png");
    let gone = gone.to_str().unwrap().replace('\\', "/");
    let mut app = fixture();
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    app.0
        .timeline
        .set(image_step(1, "imageView", Some(&gone), None));
    app.0
        .timeline
        .set(answer(2, &format!("[高清原图]({gone})")));
    let mut d = crate::test_driver::Driver::with_size(app, 760., 640.);
    let unavailable = crate::assets::t("native.imageUnavailable");
    read_pictures(&mut d, &mut requests, |d| {
        has(d, unavailable) && has(d, "gone.png")
    });
    crate::render_tests::save(&d.r, "missing-image");
    // The reader can look again once the file is back.
    save_diagram(folder.path(), "gone.png", test_diagram(300, false));
    d.click(Role::Button, crate::assets::t("common.retry"));
    read_pictures(&mut d, &mut requests, |d| {
        !has(d, unavailable)
            && d.nodes().iter().any(|(_, node)| {
                node.role() == Role::Button && node.label() == Some("查看图片 gone.png")
            })
    });
}

#[test]
fn images_that_a_page_left_out_are_read_where_they_show() {
    let user = item(
        1,
        ItemKind::user(vec![
            arco_proto::ContentBlock::Text {
                text: "look at this".into(),
            },
            arco_proto::ContentBlock::Image {
                mime_type: "image/png".into(),
                data: Some(String::new()),
                uri: None,
            },
        ]),
    );
    let mut app = fixture();
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    app.0.timeline.set(user);
    app.0
        .timeline
        .set(image_step(2, "imageGeneration", None, Some(String::new())));
    app.0.timeline.set(answer(3, "Done"));
    let mut shot = image_step(4, "take_screenshot", None, Some(String::new()));
    let ItemKind::ToolCall(call) = &mut shot.kind else {
        unreachable!()
    };
    (call.kind, call.title) = (arco_proto::ToolKind::Mcp, "browser: screenshot".into());
    app.0.timeline.set(shot.clone());
    let mut d = crate::test_driver::Driver::with_size(app, 900., 760.);
    let mut read = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while pictures(&d).is_empty() || read.len() < 2 {
        d.frame();
        while let Ok(command) = requests.try_recv() {
            if let crate::backend::Command::Rpc(id, "threads.readImage", params) = command {
                read.push((params["ordinal"].as_u64(), params["index"].as_u64()));
                let content = json!({"kind": "image", "mimeType": "image/png",
                    "base64": test_diagram(240, false), "fullSize": [960, 720]});
                d.app.0.receive_reply(id, content);
            }
        }
        assert!(std::time::Instant::now() < deadline, "read {read:?}");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    read.sort_unstable();
    assert_eq!(read, [(Some(1), Some(1)), (Some(2), Some(0))]);
    let frame = pictures(&d)[0].bounds().unwrap();
    assert!(frame.height() > 100., "the message's own frame, {frame:?}");
    crate::render_tests::save(&d.r, "left-out-images");

    // A call's other images come with the whole call, once its details open.
    d.click(Role::Button, "browser: screenshot");
    d.frame();
    let whole = loop {
        match requests.try_recv().expect("the whole call is read") {
            crate::backend::Command::Rpc(id, "threads.items", params) => break (id, params),
            _ => continue,
        }
    };
    assert_eq!(
        (&whole.1["before"], &whole.1["limit"]),
        (&json!(5), &json!(1))
    );
    let ItemKind::ToolCall(call) = &mut shot.kind else {
        unreachable!()
    };
    call.content = vec![arco_proto::ToolContent::Image {
        mime_type: "image/png".into(),
        data: test_diagram(200, true),
    }];
    d.app
        .0
        .receive_reply(whole.0, json!({"items": [shot], "hasMore": true}));
    read_pictures(&mut d, &mut requests, |d| pictures(d).len() == 2);
}

#[test]
fn a_reply_shows_its_picture_large_beside_small_steps() {
    // Optional local replay. Only paired fixture files are read, never a session store.
    let fixture_image = |key: &str, width| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        std::env::var_os(key)
            .map(|path| STANDARD.encode(std::fs::read(path).unwrap()))
            .unwrap_or_else(|| test_diagram(width, false))
    };
    let folder = tempfile::tempdir().unwrap();
    let made = save_diagram(
        folder.path(),
        "exec.png",
        fixture_image("ARCO_TEST_ORIGINAL_PNG", 384),
    );
    let checked = save_diagram(
        folder.path(),
        "check.png",
        fixture_image("ARCO_TEST_CHECK_PNG", 192),
    );
    let mut app = fixture();
    let (backend, mut requests) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    for step in [
        tool(1),
        image_step(2, "imageGeneration", Some(&made), None),
        image_step(3, "imageView", Some(&checked), None),
        answer(4, &format!("[高清原图]({made})")),
    ] {
        app.0.timeline.set(step);
    }
    let mut d = crate::test_driver::Driver::with_size(app, 1140., 1070.);
    read_pictures(&mut d, &mut requests, |d| pictures(d).len() == 3);
    let mut heights: Vec<_> = pictures(&d)
        .iter()
        .map(|node| node.bounds().unwrap().height())
        .collect();
    heights.sort_by(f64::total_cmp);
    assert!(heights[1] < 40. && heights[2] > 200., "{heights:?}");
    let delivered = d.app.0.inline_images.get("C:/fixture", &made).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while matches!(&*delivered.borrow(), crate::document::Picture::Preview(_, scaled) if scaled.pending())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "reply image sampling stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        d.frame();
    }
    let used = delivered.borrow().memory_usage();
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(delivered.borrow().memory_usage(), used);
    crate::render_tests::save(&d.r, "one-delivered-image");
}

fn test_diagram(width: u32, variant: bool) -> String {
    diagram_png(width, width * 3 / 4, variant)
}

fn diagram_png(width: u32, height: u32, variant: bool) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut png = Vec::new();
    {
        let mut e = png::Encoder::new(&mut png, width, height);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        let mut data = Vec::<u8>::new();
        for y in 0..height {
            for x in 0..width {
                let (a, b) = (x * 24 / width, y * 24 / height);
                let color = if (3..21).contains(&a) && (4..9).contains(&b) {
                    if variant {
                        [141, 79, 200]
                    } else {
                        [49, 96, 218]
                    }
                } else if ((3..11).contains(&a) || (13..21).contains(&a)) && (14..20).contains(&b) {
                    [43, 158, 140]
                } else if (8..16).contains(&a)
                    && (9..14).contains(&b)
                    && (b == 11 || a == 11 || a == 12)
                {
                    [93, 112, 132]
                } else {
                    [239, 244, 250]
                };
                data.extend(color);
            }
        }
        e.write_header().unwrap().write_image_data(&data).unwrap();
    }
    STANDARD.encode(png)
}

#[test]
fn command_timeline_only_opens_details_on_click() {
    use crate::test_driver::Driver;
    use arco_proto::{ToolContent, ToolStatus};
    let cmds = [
        "Get-Content apps/windows-cpui/src/tool_terminal.rs | Select-Object -First 100",
        "git status --short",
        "rg -n private-query src",
        "cargo test --workspace",
        "cargo check --locked",
    ];
    for (width, dark, name) in [
        (760., false, "light"),
        (760., true, "dark"),
        (390., false, "narrow"),
    ] {
        let mut app = fixture().0;
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        for (i, cmd) in cmds.iter().enumerate() {
            let mut row = tool(i as u64 + 1);
            row.ts = Some(1_700_000_000_000);
            let ItemKind::ToolCall(call) = &mut row.kind else {
                unreachable!()
            };
            call.title = cmd.to_string();
            call.input =
                Some(json!({"completedAtMs":1_700_000_000_000i64+[468,35,122,2600,1077][i]}));
            if i == 2 {
                call.status = ToolStatus::Failed;
            }
            call.content.push(ToolContent::Terminal {
                command: Some(cmd.to_string()),
                cwd: None,
                output: if i == 2 {
                    "No matches".into()
                } else {
                    "Done".into()
                },
                output_deferred: None,
                exit_code: Some(if i == 2 { 1 } else { 0 }),
            });
            app.timeline.set(row);
        }
        app.timeline.set(item(
            6,
            ItemKind::AgentMessage {
                text: "检查完成，已核对更改和测试结果。".into(),
                streaming: false,
            },
        ));
        let mut d = Driver {
            r: cpui::Offscreen::with_fonts(
                width,
                575.,
                1.25,
                &crate::assets::fonts(&app.product.prefs),
            )
            .unwrap(),
            ctx: cpui::Context::new(crate::assets::theme(&app.product.prefs, dark)),
            app: Pane(app),
        };
        for _ in 0..4 {
            d.frame();
        }
        let header = d
            .nodes()
            .into_iter()
            .find(|(_, n)| {
                n.role() == Role::Button && n.label().is_some_and(|s| s.starts_with("已执行 5 步"))
            })
            .unwrap()
            .1;
        d.click_node(&header);
        for _ in 0..5 {
            d.frame();
        }
        let b = d.node(Role::Button, cmds[0]).bounds().unwrap();
        assert!(b.x1 <= width as f64 && b.height() >= 28.);
        let start = std::time::Instant::now();
        d.ctx.input.pointer = Some(((b.x0 + 60.) as f32, ((b.y0 + b.y1) * 0.5) as f32));
        for n in [0, 900, 1300] {
            d.ctx.input.time = Some(start + std::time::Duration::from_millis(n));
            d.frame();
        }
        let nodes = d.nodes();
        assert!(!nodes.iter().any(|(_, n)| n.role() == Role::Tooltip));
        assert!(!nodes.iter().any(
            |(_, n)| n.value().is_some_and(|s| s.contains("private-query")
                || s.contains("Select-Object")
                || s == "已完成")
        ));
        crate::render_tests::save(&d.r, &format!("commands-{name}"));
        // A disclosure exposes one button rather than separate text nodes.
        let description = |cmd: &str| {
            d.node(Role::Button, cmd)
                .description()
                .unwrap_or_default()
                .to_owned()
        };
        assert!(
            description(cmds[0]).contains("468ms"),
            "{}",
            description(cmds[0])
        );
        assert!(description(cmds[1]).contains("git status"));
        assert!(description(cmds[2]).contains(crate::assets::t("item.failed")));
        assert!(!description(cmds[2]).contains("private-query"));
        d.click(Role::Button, cmds[0]);
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(d.node(Role::Button, cmds[0]).is_expanded(), Some(true));
        assert!(d.nodes().iter().any(|(_, n)| n.value() == Some(cmds[0])));
        crate::render_tests::save(&d.r, &format!("commands-{name}-open"));
    }
}
