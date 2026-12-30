use super::*;
use crate::{Conversation, application::Pending};
use arco_proto::{Item, ItemKind, ToolCall};
use cpui::{App, Ui, accesskit::Role};
use serde_json::json;
struct Fixture(Conversation);
impl App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
fn summary(id: &str, title: &str) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"nativeId":id,"agentId":"codex","title":title,"cwd":"C:/fixture","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
}
fn fixture(call: ToolCall) -> Fixture {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.product.ready = true;
    app.product.prefs = json!({"language":"zh","theme":"light","themeId":"default"});
    app.product.host.voice = json!({"ready":false});
    app.selected = "parent".into();
    let parent = summary("parent", "Parent fixture");
    app.product.thread = Some(parent.clone());
    app.upsert(vec![parent, summary("child", "Child fixture")]);
    app.timeline.set(Item {
        id: "tool".into(),
        ordinal: 1,
        ts: Some(1000000),
        turn_id: Some("turn".into()),
        kind: ItemKind::ToolCall(call),
    });
    Fixture(app)
}
fn call() -> ToolCall {
    ToolCall {
        call_id: "call".into(),
        kind: ToolKind::Execute,
        name: Some("shell".into()),
        title: "run fixture".into(),
        status: ToolStatus::Completed,
        input: None,
        output: None,
        content: vec![ToolContent::Terminal {
            command: Some("echo fixture".into()),
            cwd: None,
            output: String::new(),
            output_deferred: Some(true),
            exit_code: Some(0),
        }],
        locations: vec![],
        child_thread_ids: vec![],
    }
}
#[test]
fn folded_summary_tracks_replaced_tools_with_unchanged_counts() {
    let read = |path: &str| {
        serde_json::from_value(json!({
            "callId":"read", "kind":"read", "title":"Read file", "status":"completed",
            "content":[], "locations":[{"path":path}], "childThreadIds":[]
        }))
        .unwrap()
    };
    let item = |ordinal, tool| Item {
        id: if ordinal == 1 { "tool" } else { "next" }.into(),
        ordinal,
        ts: None,
        turn_id: Some("turn".into()),
        kind: ItemKind::ToolCall(tool),
    };
    let mut f = fixture(read("src/old.rs"));
    f.0.timeline.set(item(2, call()));
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
    let label = |d: &crate::test_driver::Driver<Fixture>| {
        d.nodes()
            .into_iter()
            .find_map(|(_, node)| {
                let label = node.label()?;
                (node.is_expanded() == Some(false) && label.contains(".rs"))
                    .then(|| label.to_owned())
            })
            .unwrap()
    };
    let old = label(&d);
    assert!(old.contains("old.rs"));
    // A refreshed page can replace the whole timeline with the same number of tools.
    let mut fresh = crate::timeline::Timeline::default();
    fresh.set(item(1, read("src/new.rs")));
    fresh.set(item(2, call()));
    assert_eq!(fresh.tool_revision, d.app.0.timeline.tool_revision);
    d.app.0.timeline = fresh;
    d.frame();
    assert_eq!(label(&d), old.replace("old.rs", "new.rs"));

    // A full reply can also supply a command without changing the tool title.
    let mut full = call();
    let ToolContent::Terminal {
        command,
        output_deferred,
        ..
    } = &mut full.content[0]
    else {
        unreachable!()
    };
    *command = Some("cargo test --locked".into());
    *output_deferred = None;
    d.app.0.set_item(item(2, full));
    d.frame();
    assert!(label(&d).contains("cargo test"));
}
#[test]
fn running_header_description_uses_the_history_cutoff() {
    for ended in [false, true] {
        let mut c = call();
        c.status = ToolStatus::InProgress;
        let mut f = fixture(c);
        if ended {
            f.0.timeline.last_end = Some(2);
        }
        let d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        let n = d.node(Role::Button, "run fixture");
        assert_eq!(
            n.description()
                .unwrap_or("")
                .contains(assets::t("status.running")),
            !ended
        );
    }
}
#[test]
fn header_status_and_diff_counts_are_readable_to_assistive_technology() {
    for status in [
        ToolStatus::Pending,
        ToolStatus::Cancelled,
        ToolStatus::Failed,
    ] {
        let mut c = call();
        c.status = status;
        c.content = vec![
            ToolContent::Terminal {
                command: None,
                cwd: None,
                output: String::new(),
                output_deferred: None,
                exit_code: Some(23),
            },
            serde_json::from_value(
                json!({"type":"diff","path":"sample.rs","oldText":"old","newText":"new"}),
            )
            .unwrap(),
        ];
        let d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        let n = d.node(Role::Button, "run fixture");
        let description = n.description().unwrap();
        assert!(description.contains("+1 −1"));
        assert!(
            description.contains(match status {
                ToolStatus::Pending => assets::t("item.pending"),
                ToolStatus::Cancelled => assets::t("item.stop.cancelled"),
                _ => "23",
            }),
            "{description}"
        );
    }
}
fn pending(app: &Conversation) -> usize {
    app.product
        .pending
        .values()
        .filter(|p| matches!(p, Pending::Tool { .. }))
        .count()
}
#[test]
fn inline_disclosure_loads_deferred_output_once_and_requires_explicit_retry() {
    let mut d = crate::test_driver::Driver::with_size(fixture(call()), 1000., 720.);
    assert_eq!(pending(&d.app.0), 0);
    d.click(Role::Button, "run fixture");
    assert_eq!(pending(&d.app.0), 1);
    d.frame();
    assert_eq!(pending(&d.app.0), 1);
    let id = d.app.0.product.next;
    d.app
        .0
        .reject_reply(id, "offline".into(), "fixture failure".into());
    d.frame();
    assert_eq!(pending(&d.app.0), 0);
    d.frame();
    assert_eq!(pending(&d.app.0), 0);
    d.click(Role::Button, "重试");
    assert_eq!(pending(&d.app.0), 1);
    d.frame();
    assert_eq!(pending(&d.app.0), 1);
}
#[test]
fn output_only_tools_are_inspectable_and_raw_json_is_explicit() {
    let mut c = call();
    c.content.clear();
    c.output = Some(json!({"proof":"output only"}));
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
    d.click(Role::Button, "run fixture");
    assert!(!d.nodes().iter().any(
        |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
            || n.value().is_some_and(|s| s.contains("output only"))
    ));
    d.click(Role::Button, "原始数据");
    d.frame();
    assert!(d.nodes().iter().any(
        |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
            || n.value().is_some_and(|s| s.contains("output only"))
    ));
    d.click(Role::Button, "原始数据");
    d.frame();
    assert!(!d.nodes().iter().any(
        |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
            || n.value().is_some_and(|s| s.contains("output only"))
    ));
}
#[test]
fn mcp_completion_only_renders_as_status_and_raw_stays_available() {
    let mut tool = call();
    tool.kind = ToolKind::Mcp;
    tool.name = Some("github.fetch_file".into());
    tool.title = "github.fetch_file".into();
    tool.status = ToolStatus::Completed;
    tool.content = vec![ToolContent::Text {
        text: "Action completed.".into(),
    }];
    tool.input = Some(json!({"path":"demo.md"}));
    let mut d = crate::test_driver::Driver::with_size(fixture(tool), 600., 720.);
    d.click(Role::Button, "github.fetch_file");
    d.frame();
    let labels = d
        .nodes()
        .iter()
        .filter_map(|(_, n)| n.label().map(str::to_owned))
        .collect::<Vec<_>>();
    assert!(
        d.node(Role::Button, "github.fetch_file")
            .description()
            .is_some_and(|text| text.contains("已完成"))
    );
    assert!(
        !labels
            .iter()
            .any(|s| s.contains("Action completed.") || s.contains("原始数据 ("))
    );
    crate::render_tests::save(&d.r, "tool-details-collapsed-raw");
    d.click(Role::Button, "原始数据");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.value().is_some_and(|s| s.contains("demo.md")))
    );
    crate::render_tests::save(&d.r, "tool-details-expanded-raw");
}

#[test]
fn unnamed_tool_can_expand_raw_data() {
    let mut c = call();
    c.name = None;
    c.content.clear();
    c.output = Some(json!({"proof":"output"}));
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
    d.click(Role::Button, "run fixture");
    d.click(Role::Button, "原始数据");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.value().is_some_and(|s| s.contains("proof")))
    );
}
#[test]
fn child_card_refreshes_the_excerpt_when_the_answer_changes() {
    let mut start = call();
    start.kind = ToolKind::Agent;
    start.name = Some(arco_proto::START_CHILD_TOOL.into());
    start.child_thread_ids.push("child".into());
    let mut d = crate::test_driver::Driver::with_size(fixture(start), 1000., 720.);
    let label = format!("Child fixture · codex · {}", assets::t("drawer.openFull"));
    for answer in ["first", "other"] {
        let mut child = summary("child", "Child fixture");
        child.preview = Some(format!("**{answer}**"));
        d.app.0.upsert(vec![child]);
        d.frame();
        let card = d.node(Role::Button, &label);
        assert!(card.description().unwrap().ends_with(answer));
    }
}
#[test]
fn child_sessions_remain_visible_without_tool_expansion() {
    for running in [true, false] {
        let mut c = call();
        c.child_thread_ids.push("child".into());
        c.status = if running {
            ToolStatus::InProgress
        } else {
            ToolStatus::Completed
        };
        c.input =
            Some(json!({"durationMs":44000,"toolSummary":"绘制从推理请求到 EC 追加文件的数据流"}));
        let mut f = fixture(c);
        let mut child = summary("child", "图 1.3 · WQS 整体架构");
        child.parent = Some(arco_proto::ThreadParent {
            thread_id: "parent".into(),
            call_id: Some("call".into()),
            confidence: arco_proto::LinkConfidence::Exact,
            delegated: false,
        });
        f.0.upsert(vec![child]);
        f.0.product.thread.as_mut().unwrap().child_count = 1;
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        assert_eq!(pending(&d.app.0), 0);
        let caption = format!(
            "图 1.3 · WQS 整体架构 · codex{} · {}",
            if running { "" } else { " · 44.0s" },
            assets::t("drawer.openFull")
        );
        crate::render_tests::save(
            &d.r,
            if running {
                "child-running"
            } else {
                "child-result"
            },
        );
        if running {
            d.click(Role::Button, assets::t("item.inspect"));
            assert_eq!(d.app.0.selected, "parent");
            assert_eq!(d.app.0.child.id, "child");
            d.app.0.close_child();
            d.frame();
        }
        d.click(Role::Button, &caption);
        assert_eq!(d.app.0.selected, "child");
        assert!(d.app.0.child.id.is_empty());
        d.click(Role::Button, assets::t("thread.openParent"));
        assert_eq!(d.app.0.selected, "parent");
    }
}
#[test]
fn native_diff_editor_button_uses_the_existing_backend_contract() {
    let mut c = call();
    c.content = vec![ToolContent::Diff {
        path: "C:/fixture/中文.rs".into(),
        old_text: Some("old".into()),
        new_text: Some("new".into()),
        unified: None,
    }];
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
    d.click(Role::Button, "run fixture");
    for _ in 0..5 {
        d.frame();
    }
    d.click(Role::Button, assets::t("open.editor"));
    let actions: Vec<_> = d
        .app
        .0
        .product
        .pending
        .values()
        .filter_map(|pending| match pending {
            Pending::Action { method, params, .. } => Some((*method, params.clone())),
            _ => None,
        })
        .collect();
    assert!(
        actions
            .iter()
            .any(|(method, params)| *method == "workspace.openExternal"
                && params["cwd"] == "C:/fixture"
                && params["path"] == "C:/fixture/中文.rs"
                && params["target"] == "editor"),
        "{actions:?}; {:?}",
        d.node(Role::Button, assets::t("open.editor")).bounds()
    );
}
#[test]
fn expanded_powershell_step_keeps_one_command_and_switches_to_raw_on_demand() {
    let mut c = call();
    c.title = "PowerShell 7".into();
    c.input = Some(json!({"command":"cargo test --locked","fixture":"raw only"}));
    c.content=vec![ToolContent::Text {text:"PowerShell exit code: 0\nRunning 3 tests\ntest side_chat ... ok\ntest queue ... ok\ntest interrupt ... ok".into()}];
    for (width, theme) in [(1080., "light"), (580., "dark")] {
        let mut page = fixture(c.clone());
        page.0.product.prefs["theme"] = json!(theme);
        let mut d = crate::test_driver::Driver::with_size(page, width, 660.);
        d.click(Role::Button, "PowerShell 7");
        for _ in 0..4 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("expanded-shell-{theme}"));
        let contains = |d: &crate::test_driver::Driver<Fixture>, s: &str| {
            d.nodes().iter().any(|(_, n)| {
                n.value().is_some_and(|v| v.contains(s)) || n.label().is_some_and(|v| v.contains(s))
            })
        };
        assert!(
            d.node(Role::Button, "PowerShell 7")
                .description()
                .is_some_and(|s| s.contains("cargo test --locked"))
        );
        assert!(contains(&d, "Running 3 tests"));
        assert!(!contains(&d, "raw only"));
        d.click(Role::Button, "原始数据");
        d.frame();
        assert!(contains(&d, "raw only") && !contains(&d, "Running 3 tests"));
        d.click(Role::Button, "原始数据");
        d.frame();
        assert!(contains(&d, "Running 3 tests"));
    }
}
#[test]
fn shell_step_shows_the_tail_and_copies_the_entire_result() {
    let command =
        "Remove-Item -LiteralPath $temporary -Force\nctest --test-dir build --output-on-failure";
    let mut c = call();
    c.title = "PowerShell 7".into();
    c.input = Some(json!({"command":command}));
    let printed = (1..=18)
        .map(|i| format!("Test #{i:02}   session_case_{i:02}  ..........   Passed    0.03 sec"))
        .collect::<Vec<_>>()
        .join("\n");
    for native in [false, true] {
        c.content = if native {
            vec![ToolContent::Terminal {
                command: Some(command.into()),
                cwd: None,
                output: printed.clone(),
                exit_code: Some(0),
                output_deferred: None,
            }]
        } else {
            vec![ToolContent::Text {
                text: format!("PowerShell exit code: 0\r\n{printed}\n"),
            }]
        };
        let mut d = crate::test_driver::Driver::with_size(fixture(c.clone()), 1150., 990.);
        d.click(Role::Button, "PowerShell 7");
        for _ in 0..5 {
            d.frame();
        }
        let has = |d: &crate::test_driver::Driver<Fixture>, text: &str| {
            d.nodes()
                .iter()
                .any(|(_, node)| node.value().is_some_and(|v| v.contains(text)))
        };
        crate::render_tests::save(
            &d.r,
            if native {
                "kettu-terminal"
            } else {
                "kettu-powershell"
            },
        );
        assert!(!has(&d, "exit code: 0"));
        assert!(has(&d, "session_case_18"));
        assert!(!has(&d, "session_case_01"));
        let copy = d
            .nodes()
            .into_iter()
            .filter(|(_, n)| {
                n.role() == Role::Button && n.label() == Some(assets::t("common.copy"))
            })
            .map(|(_, n)| n)
            .last()
            .unwrap();
        let copied = d.click_at(crate::test_driver::center(&copy));
        assert_eq!(copied.clipboard.as_deref(), Some(printed.as_str()));
        d.click(Role::Button, "查看前 6 行");
        for _ in 0..3 {
            d.frame();
        }
        assert!(has(&d, "session_case_01"));
        d.click(Role::Button, assets::t("item.showLess"));
        d.frame();
        assert!(!has(&d, "session_case_01"));
    }
}

#[test]
fn shell_exit_status_is_visible_without_repeating_the_provider_preamble() {
    let mut c = call();
    c.title = "PowerShell 7".into();
    c.status = ToolStatus::Failed;
    c.content = vec![ToolContent::Text {
        text: "PowerShell exit code: 17\r\nBuild failed".into(),
    }];
    c.input = Some(json!({"command":"cargo test"}));
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 960., 650.);
    d.click(Role::Button, "PowerShell 7");
    for _ in 0..4 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "expanded-failed-command");
    let visible = |text: &str| {
        d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
    };
    assert!(visible("退出码 17") && visible("Build failed"));
    assert!(!visible("PowerShell exit code: 17"));
}

#[test]
fn large_tool_output_keeps_a_virtual_visible_text_window() {
    let mut c = call();
    c.content = vec![ToolContent::Terminal {
        command: None,
        cwd: None,
        output: (0..30000).map(|i| format!("line {i}\n")).collect(),
        output_deferred: None,
        exit_code: Some(0),
    }];
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
    d.click(Role::Button, "run fixture");
    assert!(d.nodes().len() < 240);
    d.app.0.timeline.delta("tool", "new tail\n");
    d.frame();
    assert!(d.nodes().len() < 240);
}
#[test]
fn inline_and_raw_dialog_can_share_a_tool_without_continuous_repaint() {
    let mut c = call();
    c.content = vec![ToolContent::Terminal {
        command: Some("echo fixture".into()),
        cwd: None,
        output: "long word ".repeat(80),
        output_deferred: None,
        exit_code: Some(0),
    }];
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 1200., 1000.);
    d.click(Role::Button, "run fixture");
    d.app.0.product.tools.raw_open = true;
    d.app.0.product.tools.raw.loading = true;
    d.frame();
    d.frame();
    let raw = d
        .nodes()
        .into_iter()
        .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some("run fixture"))
        .unwrap()
        .1;
    d.click_node(&raw);
    for _ in 0..8 {
        d.frame();
    }
    assert!(d.app.0.product.tools.disclosures["tool"].expanded);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some("echo fixture"))
    );
    let nodes = d.nodes();
    let header = nodes
        .iter()
        .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some("run fixture"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let command = nodes
        .iter()
        .rfind(|(_, n)| n.value() == Some("echo fixture"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        command.y0 >= header.y1,
        "raw body must follow its header: {header:?}, {command:?}"
    );
    // The hover highlight under the pointer fades in over 120 ms, and its tooltip then
    // fades in over 160 ms; let both settle.
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        d.frame();
    }
    for _ in 0..3 {
        assert!(!d.frame().repaint);
    }
}
#[test]
fn raw_entry_clock_copy_control_and_text_are_stacked_vertically() {
    let mut f = fixture(call());
    f.0.timeline = crate::timeline::Timeline::default();
    f.0.product
        .tools
        .raw
        .receive(arco_proto::rpc::ThreadRawResult {
            entries: vec![arco_proto::RawEntry {
                ts: 1000000,
                direction: arco_proto::RawDirection::Received,
                text: "first raw line\n中文尾行".into(),
            }],
            cursor: None,
            append: Some(false),
            prefix_len: None,
            retained: Some(2000),
        });
    f.0.product.tools.raw.loading = true;
    f.0.product.tools.raw_open = true;
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 900.);
    for _ in 0..5 {
        d.frame();
    }
    let nodes = d.nodes();
    let bounds = |text: &str| {
        nodes
            .iter()
            .find(|(_, n)| n.value().or_else(|| n.label()) == Some(text))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let clock = bounds(&crate::tool_log::clock(1000000));
    let copy = d
        .node(Role::Button, assets::t("common.copy"))
        .bounds()
        .unwrap();
    let first = bounds("first raw line");
    assert!(
        copy.y0 >= clock.y1 && first.y0 >= copy.y1,
        "{clock:?} {copy:?} {first:?}"
    );
}
#[test]
fn late_deferred_receipts_do_not_revert_new_status_or_live_output() {
    for update in [false, true] {
        let mut c = call();
        c.status = ToolStatus::InProgress;
        let old = c.clone();
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        d.click(Role::Button, "run fixture");
        let request = d.app.0.product.next;
        if update {
            let mut newer = old.clone();
            newer.status = ToolStatus::Completed;
            newer.title = "new title".into();
            d.app.0.timeline.set(Item {
                id: "tool".into(),
                ordinal: 1,
                ts: None,
                turn_id: None,
                kind: ItemKind::ToolCall(newer),
            });
        } else {
            d.app.0.timeline.delta("tool", "live tail");
        }
        d.app.0.receive_reply(request,json!({"items":[{"id":"tool","ordinal":1,"ts":null,"turnId":null,"type":"tool_call","callId":"call","kind":"execute","name":"shell","title":"old title","status":"pending","input":null,"output":null,"content":[],"locations":[],"childThreadIds":[]}],"hasMore":false}));
        let t = &d.app.0.timeline.tools["tool"].call;
        if update {
            assert_eq!(t.status, ToolStatus::Completed);
            assert_eq!(t.title, "new title");
        } else {
            assert!(
                matches!(&t.content[0],ToolContent::Terminal {output,..} if output=="live tail")
            );
        }
        assert!(matches!(
            d.app.0.product.tools.loads.get("tool"),
            Some(ToolLoad::Failed(_))
        ));
    }
}
#[test]
fn tool_caption_has_visible_foreground_in_both_default_appearances() {
    for appearance in ["light", "dark"] {
        let mut f = fixture(call());
        f.0.product.prefs["theme"] = json!(appearance);
        let d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        let rect = d.node(Role::Button, "run fixture").bounds().unwrap();
        let frame = d.r.snapshot();
        let mut ink = 0;
        for y in rect.y0.max(0.) as u32..(rect.y1 as u32).min(frame.height) {
            for x in (rect.x0 + 30.).max(0.) as u32..((rect.x0 + 130.) as u32).min(frame.width) {
                let p = frame.pixels[(y * frame.width + x) as usize];
                let l = ((p >> 16) & 255) + ((p >> 8) & 255) + (p & 255);
                if appearance == "light" && l < 450 || appearance == "dark" && l > 300 {
                    ink += 1;
                }
            }
        }
        assert!(ink > 70, "{appearance} caption not visible: {ink}");
    }
}
#[test]
fn completed_unobserved_turns_do_not_animate_stale_running_steps() {
    assert!(!is_running(ToolStatus::InProgress, 1, Some(2)));
    assert!(!is_running(ToolStatus::InProgress, 2, Some(2)));
    assert!(is_running(ToolStatus::InProgress, 3, Some(2)));
    assert!(is_running(ToolStatus::InProgress, 1, None));
    assert!(!is_running(ToolStatus::Completed, 3, None));
    let mut timeline = crate::timeline::Timeline::default();
    for ordinal in [100, 20] {
        timeline.set(Item {
            id: format!("end{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
        });
    }
    assert_eq!(timeline.last_end, Some(100));
}
#[test]
fn full_deferred_output_replaces_only_an_unchanged_tool() {
    let mut d = crate::test_driver::Driver::with_size(fixture(call()), 1000., 720.);
    d.click(Role::Button, "run fixture");
    let request = d.app.0.product.next;
    let mut c = call();
    c.content = vec![ToolContent::Terminal {
        command: None,
        cwd: None,
        output: "loaded fixture output".into(),
        output_deferred: None,
        exit_code: Some(0),
    }];
    let item = Item {
        id: "tool".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(c),
    };
    d.app
        .0
        .receive_reply(request, json!({"items":[item],"hasMore":false}));
    d.frame();
    assert!(!d.app.0.product.tools.loads.contains_key("tool"));
    assert_eq!(pending(&d.app.0), 0);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some("loaded fixture output"))
    );
}
#[test]
fn long_tool_headers_fit_narrow_columns_without_losing_their_accessible_name() {
    let mut c = call();
    c.title = "very long tool command with 中文🙂 ".repeat(100);
    let title = c.title.clone();
    let mut d = crate::test_driver::Driver::with_size(fixture(c), 640., 720.);
    for scale in [1., 1.5] {
        d.ctx.set_text_scale(cpui::TextScale::Fixed(scale));
        d.frame();
        let bounds = d.node(Role::Button, &title).bounds().unwrap();
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 640.,
            "caption overflow at {scale}: {bounds:?}"
        );
    }
}
#[path = "tests/activity.rs"]
mod activity;
