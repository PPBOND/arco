use super::*;
use crate::workflows::{Editor, Page};
use arco_proto::rpc::{WorkflowRun, WorkflowTemplate};

fn template() -> WorkflowTemplate {
    let step = |id: &str, title: &str, next: &[&str], back: &[&str], kind: &str| {
        json!({
            "id": id, "title": title, "kind": kind, "prompt": format!("Do {title}"),
            "agentId": if kind == "agent" { json!("codex") } else { json!(null) },
            "options": {"model": "gpt-6.3-astra", "reasoning_effort": "high"},
            "next": next, "sendBack": back, "sendBackLimit": 3, "carryFeedback": true, "x": 0, "y": 0
        })
    };
    serde_json::from_value(json!({
        "id": "flow", "name": "Flow", "start": [], "updatedAt": 1,
        "steps": [
            step("design", "Design", &["code", "proto"], &[], "agent"),
            step("code", "Code", &["review"], &[], "agent"),
            step("proto", "Proto", &["review"], &[], "agent"),
            step("review", "Review", &["accept"], &["code", "proto"], "agent"),
            step("accept", "Accept", &[], &[], "human"),
        ]
    }))
    .unwrap()
}

/// A run paused at the review's limit, with the human step not reached yet.
fn paused_run() -> WorkflowRun {
    let state = |id: &str, status: &str, used: u32| {
        json!({"stepId": id, "status": status, "threadId": null, "cwd": null, "rounds": 1,
               "sentBack": 0, "sendBackUsed": used, "feedback": [], "result": null})
    };
    serde_json::from_value(json!({
        "id": "run-1", "template": template(), "cwd": "C:\\repo", "task": "Add retries",
        "status": "needs_attention",
        "steps": [state("design", "done", 0), state("code", "done", 0), state("proto", "done", 0),
                  state("review", "needs_attention", 3), state("accept", "pending", 0)],
        "sendBacks": {"review>code": 3, "review>proto": 1},
        "attention": [{"stepId": "review", "reason": "Sent back 3/3 times and still not passed", "remedy": "raise_limit"}],
        "archived": false, "createdAt": 1, "updatedAt": 2
    }))
    .unwrap()
}

fn labels(state: &Context, role: cpui::accesskit::Role) -> Vec<String> {
    state
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

fn step_view_fixture() -> Fixture {
    let mut app = fixture();
    let mut run = paused_run();
    run.template.name = "草稿保存修复".into();
    run.template.steps[1].title = "协议与类型核验".into();
    run.template.steps[1].agent_id = Some("claude".into());
    run.template.steps[1]
        .options
        .insert("model".into(), "claude-opus-4.6".into());
    run.steps[1].thread_id = Some("claude:step".into());
    app.0.workflow_updated(run);
    app.0.open_workflows(Page::Run("run-1".into()));
    app.0.product.connected = true;
    app.0
        .drafts
        .insert(app.0.selected.clone(), "主会话的草稿".into());
    app
}

fn step_view_history(status: &str) -> serde_json::Value {
    json!({
        "thread":{"id":"claude:step","agentId":"claude","nativeId":"step","title":"协议与类型核验","cwd":"C:/repo","source":"cli","status":status,"updatedAt":0,"live":true,"resumable":true,"childCount":0,"archived":false},
        "items":[
            {"id":"task","ordinal":1,"turnId":"one","type":"user_message","content":[{"type":"text","text":"【工作流「草稿保存修复」· 步骤「协议与类型核验」】\n同步 Rust 与前端的草稿状态定义。"}]},
            {"id":"reply","ordinal":2,"turnId":"one","type":"agent_message","text":"类型核验通过。Rust 枚举和前端的 DraftState 均已包含 failed 状态，增量检查通过。","streaming":false}
        ],
        "seq":2,"hasMore":false,"options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()
    })
}

#[test]
fn quit_confirmation_stays_above_full_workflow_and_recovery_dialogs() {
    use crate::test_driver::Driver;
    use cpui::{Key, accesskit::Role};
    for width in [720., 1440.] {
        let mut d = Driver::with_size(step_view_fixture(), width, 930.);
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::Button, "协议与类型核验");
        d.app
            .0
            .receive_reply(d.app.0.product.next, step_view_history("running"));
        d.app.0.finish_history_for_test();
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::Button, assets::t("workflow.openFull"));
        d.app.0.product.recovery.insert(
            "pending".into(),
            ("threads.send", json!({"clientMessageId":"receipt"})),
        );
        d.app.0.product.dialogs.confirm = Some(("quit", json!({"work":[]}), "Quit Arco?".into()));
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(d.last(Role::Dialog).label(), Some("Quit Arco?"));
        d.key(Key::Escape);
        d.frame();
        assert!(d.app.0.product.dialogs.confirm.is_none());
        assert!(!d.app.0.shutting_down());
        assert!(d.app.0.product.workflows.step_view.is_some());
        assert_eq!(d.app.0.product.recovery.len(), 1);
        assert_eq!(
            d.last(Role::Dialog).label(),
            Some(assets::t("native.deliveryUnknownTitle"))
        );
        d.key(Key::Escape);
        for _ in 0..3 {
            d.frame();
        }
        assert!(d.app.0.product.workflows.step_view.is_some());
        d.key(Key::Escape);
        d.frame();
        assert!(d.app.0.product.workflows.step_view.is_none());
    }
}

#[test]
fn step_view_expands_in_place_and_a_completed_step_accepts_followups() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    let main = app.0.selected.clone();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1440., 930.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "协议与类型核验");
    let id = d.app.0.product.next;
    d.app.0.receive_reply(id, step_view_history("idle"));
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    let epoch = d.app.0.child.epoch;
    let editor = assets::t("composer.send");
    d.click(Role::MultilineTextInput, editor);
    d.type_text("还覆盖了哪些失败场景？");
    d.frame();
    save(&d.r, "workflow-session-peek");
    assert_eq!(d.app.0.drafts["claude:step"], "还覆盖了哪些失败场景？");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog)
    );
    d.click(Role::Button, assets::t("workflow.openFull"));
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "workflow-session-full");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog)
    );
    assert_eq!(
        d.node(Role::MultilineTextInput, editor).value(),
        Some("还覆盖了哪些失败场景？")
    );
    d.click(Role::Button, assets::t("item.showLess"));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(d.app.0.child.epoch, epoch);
    d.click(Role::Button, editor);
    let mut sent = vec![];
    let mut opens = 0;
    while let Ok(cmd) = commands.try_recv() {
        match cmd {
            Command::Rpc(_, "threads.open", _) => opens += 1,
            Command::Rpc(id, "threads.send", params) => sent.push((id, params)),
            Command::Rpc(_, "threads.interrupt", _) => {
                panic!("an idle follow-up must not interrupt")
            }
            _ => {}
        }
    }
    assert_eq!(opens, 1);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["threadId"], "claude:step");
    assert_eq!(sent[0].1["mode"], "queue");
    assert_eq!(sent[0].1["content"][0]["text"], "还覆盖了哪些失败场景？");
    assert!(sent[0].1["clientMessageId"].is_string());
    d.app.0.receive_reply(sent[0].0, json!({}));
    d.frame();
    d.click(Role::MultilineTextInput, editor);
    d.type_text("下一条草稿");
    d.key(cpui::Key::Escape);
    for _ in 0..3 {
        d.frame();
    }
    assert!(!d.app.0.child.visible());
    assert_eq!(d.app.0.selected, main);
    assert_eq!(d.app.0.drafts[&main], "主会话的草稿");
    assert_eq!(d.app.0.drafts["claude:step"], "下一条草稿");
    assert!(d.app.0.workflows_open());
    d.click(Role::Button, "协议与类型核验");
    let id = d.app.0.product.next;
    d.app.0.receive_reply(id, step_view_history("idle"));
    d.app.0.finish_history_for_test();
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(
        d.node(Role::MultilineTextInput, editor).value(),
        Some("下一条草稿")
    );
}

#[test]
fn narrow_step_view_steers_the_active_thread_and_returns_to_its_run() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"claude","name":"Claude Code","kind":"claude","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    let mut run = (*app.0.product.workflows.runs["run-1"]).clone();
    run.steps[1].status = arco_proto::rpc::WorkflowStepStatus::Running;
    run.updated_at += 1;
    app.0.workflow_updated(run);
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 720., 820.);
    for _ in 0..4 {
        d.frame();
    }
    // Sidebar and canvas open the same inline step.
    d.click(Role::Button, assets::t("sidebar.showChildren"));
    d.frame();
    save(&d.r, "workflow-tree");
    d.click(Role::Button, "协议与类型核验");
    let request = d.app.0.product.next;
    d.app.0.receive_reply(request, step_view_history("running"));
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::Dialog)
            .count(),
        0
    );
    d.click(
        Role::MultilineTextInput,
        assets::t("workflow.steerPlaceholder"),
    );
    d.type_text("先看错误处理");
    d.frame();
    save(&d.r, "workflow-session-steer");
    d.key(cpui::Key::Enter);
    let mut sent = None;
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Rpc(id, "threads.send", params) = cmd {
            sent = Some((id, params));
        }
    }
    let (id, params) = sent.unwrap();
    assert_eq!(params["mode"], "steer");
    d.app.0.reject_reply(id, "busy".into(), "Busy".into());
    assert_eq!(d.app.0.drafts["claude:step"], "先看错误处理");
    d.click(Role::Button, assets::t("workflow.openFull"));
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, assets::t("workflow.backToCanvas"));
    d.frame();
    assert!(d.app.0.workflows_open());
    assert!(!d.app.0.child.visible());
}

fn step_access() -> serde_json::Value {
    json!([
        {"id":"permissions","name":"Sandbox","category":"mode","currentValue":":danger-full-access","choices":[
            {"name":"Read only","value":":read-only"},{"name":"Full access","value":":danger-full-access","danger":true}]},
        {"id":"approvalPolicy","name":"Approval policy","category":"mode","currentValue":"never","choices":[
            {"name":"On request","value":"on-request"},{"name":"Never ask","value":"never","danger":true}]}
    ])
}

#[test]
fn dormant_step_requests_its_own_project_and_keeps_its_confirmed_sandbox() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    let mut run = paused_run();
    run.updated_at += 1;
    run.steps[3].thread_id = Some("codex:step".into());
    app.0.workflow_updated(run);
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1160., 860.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "Review");
    let mut history = step_view_history("idle");
    history["thread"]["id"] = json!("codex:step");
    history["thread"]["agentId"] = json!("codex");
    history["thread"]["live"] = json!(false);
    history["thread"]["cwd"] = json!("C:/worktrees/review");
    history["options"] = json!([{"id":"sandbox","name":"Sandbox","category":"mode",
        "currentValue":"read-only","choices":[{"name":"Read only","value":"read-only"}]}]);
    d.app.0.receive_reply(d.app.0.product.next, history);
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, assets::t("composer.loadOptions"));
    let mut reads = 0;
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Rpc(id, "agents.options", params) = cmd {
            assert_eq!(
                params,
                json!({"threadId":"codex:step","agentId":"codex",
                "cwd":"C:/worktrees/review","prepare":true})
            );
            d.app.0.receive_reply(id, json!({"options":step_access()}));
            reads += 1;
        }
    }
    assert_eq!(reads, 1);
    let options = &d.app.0.child.options;
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].current_value, "read-only");
    assert_eq!(options[1].id, "approvalPolicy");
    assert!(options[1].current_value.is_empty());
    for (old, fresh) in [("sandbox", "permissions"), ("permissions", "sandbox")] {
        d.app.0.child.options[0].id = old.into();
        d.app.0.child.options[0].choices.clear();
        d.app.0.child.options[0].current_value = if old == "sandbox" {
            "read-only"
        } else {
            ":read-only"
        }
        .into();
        let confirmed = d.app.0.child.options[0].clone();
        let mut offered = step_access();
        if fresh == "sandbox" {
            offered[0] = json!({"id":"sandbox","name":"Sandbox","category":"mode","currentValue":"danger-full-access",
                "choices":[{"name":"Full access","value":"danger-full-access","danger":true}]});
        }
        for _ in 0..3 {
            d.frame();
        }
        d.click(Role::Button, assets::t("composer.loadOptions"));
        d.app
            .0
            .receive_reply(d.app.0.product.next, json!({"options":offered}));
        let options = &mut d.app.0.child.options;
        assert_eq!(options[0], confirmed);
        let added = options.pop().unwrap();
        assert_eq!(added.id, fresh);
        assert!(added.current_value.is_empty() && !added.choices.is_empty());
    }
}

#[test]
fn step_access_changes_target_the_open_session_and_keep_newer_reports() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    let mut run = paused_run();
    run.updated_at += 1;
    run.steps[3].thread_id = Some("codex:step".into());
    run.steps[3].status = arco_proto::rpc::WorkflowStepStatus::AwaitingInput;
    run.attention.clear();
    app.0.workflow_updated(run);
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1160., 860.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "Review");
    let mut history = step_view_history("awaiting_input");
    history["thread"]["id"] = json!("codex:step");
    history["thread"]["agentId"] = json!("codex");
    history["pendingRequests"] = json!([{
        "id":"approval","ordinal":0,"turnId":"one","type":"request","requestId":"command",
        "title":"Approve command execution","detail":"Write spec.md?",
        "body":{"type":"permission","options":[{"id":"accept","label":"Allow once","kind":"allow_once"}]}
    }]);
    history["options"] = step_access();
    history["options"][0]["currentValue"] = json!(":read-only");
    history["options"][1]["currentValue"] = json!("on-request");
    d.app.0.receive_reply(d.app.0.product.next, history);
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    for accepted in [false, true] {
        d.click(Role::Button, "Read only");
        for _ in 0..3 {
            d.frame();
        }
        d.click(Role::ListBoxOption, "Full access");
        let id = d.app.0.product.next;
        assert!(d.app.0.child.access_pending);
        if accepted {
            d.app.0.child_event(
                3,
                arco_proto::ThreadEvent::Options {
                    options: serde_json::from_value(step_access()).unwrap(),
                },
            );
            d.app.0.receive_reply(id, json!({"options":[]}));
        } else {
            d.app
                .0
                .reject_reply(id, "busy".into(), "Change rejected".into());
        }
        assert!(!d.app.0.child.access_pending);
        for _ in 0..3 {
            d.frame();
        }
    }
    for _ in 0..8 {
        d.frame();
    }
    d.node(Role::Button, "Full access");
    d.node(Role::Button, "Never ask");
    save(&d.r, "workflow-step-access");
    d.click(Role::Button, "允许一次");
    let mut changes = 0;
    let mut approval = None;
    while let Ok(command) = commands.try_recv() {
        match command {
            Command::Rpc(_, "threads.setOption", params) => {
                assert_eq!(
                    params,
                    json!({"threadId":"codex:step","optionId":"permissions","value":":danger-full-access"})
                );
                changes += 1;
            }
            Command::Rpc(id, "threads.respond", params) => {
                assert_eq!(
                    params,
                    json!({"threadId":"codex:step","requestId":"command","resolution":{"type":"selected","optionId":"accept"}})
                );
                assert!(approval.replace(id).is_none());
            }
            _ => {}
        }
    }
    assert_eq!(changes, 2);
    d.app.0.reject_reply(
        approval.unwrap(),
        "not_found".into(),
        "Already answered".into(),
    );
    assert!(matches!(commands.try_recv(), Ok(Command::Subscriptions(_))));
    assert!(
        matches!(commands.try_recv(), Ok(Command::Rpc(_, "threads.open", params)) if params["threadId"] == "codex:step")
    );
}

#[test]
fn step_view_interrupt_requires_success_before_sending() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = Driver::with_size(app, 1160., 860.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "协议与类型核验");
    let request = d.app.0.product.next;
    let mut history = step_view_history("running");
    history["queue"] = json!([{"id":"q1","content":[{"type":"text","text":"下一条"}]}]);
    d.app.0.receive_reply(request, history);
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    let input = d.first(Role::MultilineTextInput);
    d.click_node(&input);
    d.type_text("先看异常分支");
    d.frame();
    // An interrupt discards queued input. Keep it disabled until the queue is empty.
    d.click(Role::Button, assets::t("composer.sendOptions"));
    for _ in 0..3 {
        d.frame();
    }
    assert!(
        d.node(Role::MenuItem, assets::t("workflow.interruptSend"))
            .is_disabled()
    );
    d.key(cpui::Key::Escape);
    d.frame();
    assert_eq!(d.app.0.drafts["claude:step"], "先看异常分支");
    assert!(!d.app.0.product.pending_sends.contains("claude:step"));
    d.app
        .0
        .child_event(3, arco_proto::ThreadEvent::Queue { messages: vec![] });
    d.frame();
    for ok in [false, true] {
        d.click(Role::Button, assets::t("composer.sendOptions"));
        for _ in 0..3 {
            d.frame();
        }
        d.click(Role::MenuItem, assets::t("workflow.interruptSend"));
        let id = d.app.0.product.next;
        assert!(
            matches!(d.app.0.product.pending.get(&id),Some(crate::application::Pending::Workflow(crate::workflows::Request::Interrupted{thread,..})) if thread=="claude:step")
        );
        if ok {
            d.app.0.receive_reply(id, json!({}));
        } else {
            d.app
                .0
                .reject_reply(id, "busy".into(), "Stop rejected".into());
            assert_eq!(d.app.0.drafts["claude:step"], "先看异常分支");
        }
        d.frame();
    }
    let mut sent = vec![];
    while let Ok(cmd) = commands.try_recv() {
        if let Command::Rpc(_, method @ ("threads.interrupt" | "threads.send"), params) = cmd {
            assert_eq!(params["threadId"], "claude:step");
            sent.push(method);
        }
    }
    assert_eq!(
        sent,
        ["threads.interrupt", "threads.interrupt", "threads.send"]
    );
}

#[test]
fn a_run_paused_on_its_limit_shows_where_and_how_to_continue() {
    let mut app = fixture();
    let run = paused_run();
    app.0.workflow_updated(run);
    app.0.product.workflows.page = Some(Page::Run("run-1".into()));
    let (state, target) = render(&mut app, 1440., 900.);
    save(&target, "workflow-run-paused");
    let buttons = labels(&state, cpui::accesskit::Role::Button);
    // Each card, the per-edge badges and the remedy are reachable.
    for title in ["Design", "Code", "Proto", "Review", "Accept"] {
        assert!(
            buttons.iter().any(|b| b == title),
            "missing card {title}: {buttons:?}"
        );
    }
    assert!(buttons.iter().any(|b| b == "3/3"), "{buttons:?}");
    assert!(buttons.iter().any(|b| b == "1/3"), "{buttons:?}");
    assert!(
        buttons.iter().any(|b| b == assets::t("workflow.oneMore")),
        "{buttons:?}"
    );
    assert!(
        buttons.iter().any(|b| b == assets::t("workflow.stopRun")),
        "{buttons:?}"
    );
    // The sidebar lists the run once, under what it needs.
    assert_eq!(
        buttons.iter().filter(|b| *b == "Flow").count(),
        1,
        "{buttons:?}"
    );
}

#[test]
fn live_badge_sends_the_chosen_limit_once_and_uses_the_confirmed_run() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = fixture();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.product.connected = true;
    let mut run = paused_run();
    run.template.steps[3].title = "交叉评审".into();
    app.0.workflow_updated(run.clone());
    app.0.product.workflows.page = Some(Page::Run(run.id.clone()));
    let mut d = Driver::with_size(app, 1440., 940.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "1/3");
    for _ in 0..3 {
        d.frame();
    }
    // A single edge used one return, but this reviewer has spent three shared rounds.
    let label = assets::t("workflow.sendBackLimit");
    let confirm = assets::t("common.confirm");
    assert_eq!(d.node(Role::TextInput, label).value(), Some("3"));
    d.type_text("2");
    d.frame();
    assert_eq!(d.node(Role::TextInput, label).value(), Some("2"));
    assert!(d.node(Role::Button, confirm).is_disabled());
    d.key(cpui::Key::Enter);
    d.key(cpui::Key::Escape);
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, "3/3");
    for _ in 0..3 {
        d.frame();
    }
    d.type_text("100");
    d.frame();
    assert_eq!(d.node(Role::TextInput, label).value(), Some("100"));
    save(&d.r, "limit-paused");
    assert!(
        !std::iter::from_fn(|| commands.try_recv().ok())
            .any(|c| matches!(c, Command::Rpc(_, "workflows.setLimit", _)))
    );
    d.key(cpui::Key::Enter);
    d.frame();
    let calls: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|c| match c {
            Command::Rpc(id, "workflows.setLimit", p) => Some((id, p)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"runId":"run-1","stepId":"review","limit":100})
    );
    assert_eq!(
        d.app.0.product.workflows.runs["run-1"].template.steps[3].send_back_limit,
        3
    );
    run.template.steps[3].send_back_limit = 100;
    run.updated_at += 1;
    run.status = arco_proto::rpc::WorkflowRunStatus::Running;
    run.attention.clear();
    run.steps[3].status = arco_proto::rpc::WorkflowStepStatus::Running;
    d.app.0.receive_reply(calls[0].0, json!({"run":run}));
    for _ in 0..4 {
        d.frame();
    }
    d.node(Role::Button, "3/100");
    d.click(Role::Button, "1/100");
    for _ in 0..3 {
        d.frame();
    }
    save(&d.r, "limit-running");
    d.type_text("4");
    d.frame();
    d.click(Role::Button, confirm);
    let (request, params) = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(id, "workflows.setLimit", p) => Some((id, p)),
            _ => None,
        })
        .unwrap();
    assert_eq!(params["limit"], 4);
    d.app
        .0
        .reject_reply(request, "bad_request".into(), "Rejected".into());
    d.frame();
    d.node(Role::Button, "1/100");
    run.status = arco_proto::rpc::WorkflowRunStatus::Done;
    run.updated_at += 1;
    d.app.0.workflow_updated(run);
    for _ in 0..3 {
        d.frame();
    }
    assert!(d.node(Role::Button, "3/100").is_disabled());
}

#[test]
fn the_editor_offers_only_upstream_steps_as_send_back_targets() {
    let mut app = fixture();
    app.0.product.workflows.templates = vec![template()];
    let mut editor = Editor::new(Some(template()));
    editor.select("review");
    app.0.product.workflows.editor = Some(editor);
    app.0.product.workflows.page = Some(Page::Template(Some("flow".into())));
    let (state, target) = render(&mut app, 1440., 900.);
    save(&target, "workflow-editor");
    let buttons = labels(&state, cpui::accesskit::Role::Button);
    for label in [
        assets::t("workflow.addAgentStep"),
        assets::t("workflow.addHumanStep"),
        assets::t("workflow.deleteStep"),
    ] {
        assert!(
            buttons.iter().any(|b| b == label),
            "missing {label}: {buttons:?}"
        );
    }
    assert!(labels(&state, cpui::accesskit::Role::CheckBox).is_empty());
    use cpui::accesskit::Role;
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 1000.);
    for _ in 0..4 {
        d.frame();
    }
    for key in ["workflow.onComplete", "workflow.sendBackTargets"] {
        d.click(Role::Button, assets::t(key));
        d.frame();
    }
    let mut checkboxes = labels(&d.ctx, Role::CheckBox);
    checkboxes.sort();
    // Review leads on to Accept and can send work back to anything before it, never to itself.
    assert_eq!(checkboxes, ["Accept", "Code", "Design", "Proto"]);
    save(&d.r, "workflow-panel-routes");
}

#[test]
fn parallel_editor_keeps_model_settings_and_branches_visible() {
    let mut c = Conversation::default();
    c.product.prefs = json!({
        "language": "zh",
        "theme": "light",
        "themeId": "default",
        "chatFontSize": 14.0,
        "projectExpanded": {"C:/demo/Atlas": true, "C:/demo/Beacon": true, "C:/demo/Orchid": true}
    });
    c.product.settings = serde_json::to_value(Settings::default()).unwrap();
    c.product.ready = true;
    super::files::gallery_settings(&mut c);
    let mut app = Fixture(c);
    let mut flow = template();
    flow.name = "完整研发流 · 设计、并行实现与交叉评审".into();
    for (step, (name, task)) in flow.steps.iter_mut().zip([
        (
            "架构设计与契约核查",
            "扫描仓库依赖边界，输出最小可改动方案。",
        ),
        (
            "核心代码与增量单测",
            "在独立工作区完成 Rust 实现并跑增量测试。",
        ),
        (
            "双端协议与类型校验",
            "同步前端类型定义并通过编译与契约检查。",
        ),
        ("独立交叉评审", "按设计核查两个并行分支的改动和测试。"),
        ("最终合并确认", "确认所有检查通过后再合并。"),
    ]) {
        step.title = name.into();
        step.prompt = task.into();
    }
    for index in [0, 2] {
        flow.steps[index].agent_id = Some("claude".into());
        flow.steps[index]
            .options
            .insert("model".into(), "claude-opus-4.6".into());
    }
    app.0.product.workflows.templates = vec![flow];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .select("code");
    let mut options = json!([
        {"id":"model","name":"模型","category":"model","currentValue":"gpt-6.3-astra","choices":[
            {"name":"GPT-6.3 Astra","value":"gpt-6.3-astra","danger":false},
            {"name":"GPT-6.2 Sol","value":"gpt-6.2-sol","danger":false}
        ]},
        {"id":"reasoning_effort","name":"推理强度","category":"thought_level","currentValue":"high","choices":[
            {"name":"High","value":"high","danger":false},{"name":"Medium","value":"medium","danger":false}
        ]}
    ]);
    options
        .as_array_mut()
        .unwrap()
        .append(step_access().as_array_mut().unwrap());
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .options_loaded("codex".into(), &json!({"options":options}));
    for (width, height, dark, name) in [
        (1536., 1130., false, "workflow-parallel"),
        (1280., 860., true, "workflow-dark"),
    ] {
        app.0.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let (state, target) = render(&mut app, width, height);
        save(&target, name);
        let buttons = labels(&state, cpui::accesskit::Role::Button);
        for label in [
            "核心代码与增量单测",
            "双端协议与类型校验",
            assets::t("workflow.expandPrompt"),
        ] {
            assert!(buttons.iter().any(|name| name == label), "{buttons:?}");
        }
        assert!(!buttons.iter().any(|name| name == "GPT-6.2 Sol"));
        assert!(
            state
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.value() == Some("GPT-6.3 Astra")
                    || n.label() == Some("GPT-6.3 Astra"))
        );
    }
}

#[test]
fn long_human_prompt_does_not_show_agent_controls() {
    let mut app = fixture();
    let mut flow = template();
    let step = flow.steps.last_mut().unwrap();
    step.title = "最终合并确认".into();
    step.send_back = vec!["review".into()];
    step.prompt="请确认核心代码和协议两条分支的改动范围、增量测试结果与评审结论。\n\n如果仍有问题，请退回独立交叉评审，说明需要复核的模块和边界情况。\n\n所有问题都解决后，再进入合并流程。".into();
    app.0.product.workflows.templates = vec![flow];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .select("accept");
    let (ctx, target) = render(&mut app, 1320., 930.);
    save(&target, "workflow-panel-human");
    use cpui::accesskit::Role;
    let nodes = ctx.accessibility().nodes;
    assert!(
        nodes
            .iter()
            .any(|(_, n)| n.role() == Role::MultilineTextInput
                && n.label() == Some(assets::t("workflow.question"))
                && n.value().is_some_and(|v| v.ends_with("合并流程。")))
    );
    assert!(!nodes.iter().any(|(_, n)| {
        n.label()
            .is_some_and(|s| s.starts_with(assets::t("workflow.agent")))
            || n.label() == Some(assets::t("workflow.carryFeedback"))
    }));
}

#[test]
fn graph_edits_work_without_the_inspector_and_reach_the_save_request() {
    use crate::{
        backend::{Backend, Command},
        test_driver::{Driver, center},
    };
    use cpui::accesskit::Role;
    let mut app = fixture();
    let (backend, mut commands) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.product.connected = true;
    app.0.product.workflows.templates = vec![template()];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    let mut d = Driver::with_size(app, 1440., 1040.);
    for _ in 0..4 {
        d.frame();
    }
    assert!(!labels(&d.ctx, Role::TextInput).contains(&assets::t("workflow.stepTitle").into()));
    let at = |d: &Driver<Fixture>, name: &str| center(&d.node(Role::Button, name));
    let drag = |d: &mut Driver<Fixture>, from, to| {
        d.ctx.input.pointer = Some(from);
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some(to);
        d.frame();
        d.ctx.input.down = false;
        d.ctx.input.released = true;
        d.frame();
        d.frame();
        d.frame();
    };
    let (x, y) = at(&d, "Design");
    drag(&mut d, (x, y), (x - 108., y + 11.));
    let moved = at(&d, "Design");
    assert!((moved.0 - x + 108.).abs() < 3., "{moved:?} vs {x},{y}");
    let port = |key: &'static str, title: &str| format!("{} · {title}", assets::t(key));
    let start = at(&d, &port("workflow.pickNext", "Design"));
    let end = at(&d, "Review");
    drag(&mut d, start, end);
    let start = at(&d, &port("workflow.pickBack", "Code"));
    drag(&mut d, start, moved);
    d.click(Role::Button, &port("workflow.pickNext", "Review"));
    d.click(Role::Button, "Design");
    d.frame();
    save(&d.r, "workflow-invalid-link");
    let (code_x, code_y) = at(&d, "Code");
    d.click_at((code_x, code_y - 13.));
    d.frame();
    d.frame();
    d.node(Role::TextInput, assets::t("workflow.stepTitle"));
    save(&d.r, "workflow-card-model");
    d.key(cpui::Key::Escape);
    d.frame();
    d.frame();
    d.click(Role::Button, assets::t("common.save"));
    let saved = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|c| match c {
            Command::Rpc(_, "workflows.saveTemplate", p) => {
                Some(serde_json::from_value::<WorkflowTemplate>(p["template"].clone()).unwrap())
            }
            _ => None,
        })
        .unwrap();
    assert!(saved.steps[0].y > 0.);
    assert!(saved.steps[0].next.iter().any(|s| s == "review"));
    assert_eq!(saved.steps[1].send_back, ["design"]);
    assert_eq!(saved.steps[3].next, ["accept"]);
    d.app.0.product.workflows.templates = vec![saved];
    d.app.0.open_workflows(Page::Template(Some("flow".into())));
    for _ in 0..4 {
        d.frame();
    }
    assert!((at(&d, "Design").0 - moved.0).abs() < 3.);
    save(&d.r, "workflow-graph");
    d.click(Role::Button, assets::t("workflow.deleteStep"));
    d.frame();
    assert!(!labels(&d.ctx, Role::Button).contains(&"Design".to_string()));
    d.click(Role::Button, assets::t("common.undo"));
    for _ in 0..4 {
        d.frame();
    }
    assert!((at(&d, "Design").0 - moved.0).abs() < 3.);
    d.click(Role::Button, assets::t("workflow.arrange"));
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "graph-arranged");
    assert!(
        (at(&d, "Design").0 - x).abs() < 3.,
        "before {x}, arranged {:?}",
        at(&d, "Design")
    );
    let (cx, cy) = at(&d, "Code");
    d.click_at((cx, cy + 23.));
    d.frame();
    d.frame();
    d.node(Role::MultilineTextInput, assets::t("workflow.task"));
    d.key(cpui::Key::Escape);
    d.frame();
    d.frame();
    d.click(Role::Button, "0/3");
    d.frame();
    d.frame();
    d.node(Role::TextInput, assets::t("workflow.sendBackLimit"));
    d.type_text("100");
    d.frame();
    d.key(cpui::Key::Enter);
    for _ in 0..3 {
        d.frame();
    }
    d.node(Role::Button, "0/100");
}

#[test]
fn graph_starter_shows_both_ports_and_the_limit_without_a_panel() {
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;
    let mut app = fixture();
    assets::set_current(&app.0.product.prefs, false);
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"claude","name":"Claude Code","kind":"claude","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    app.0.open_workflows(Page::Template(None));
    let mut d = Driver::with_size(app, 1300., 940.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, assets::t("workflow.fixFlow"));
    for _ in 0..4 {
        d.frame();
    }
    let handle = format!(
        "{} · {}",
        assets::t("workflow.pickBack"),
        assets::t("workflow.fix")
    );
    let action =
        |key: &'static str, step: &'static str| format!("{} · {}", assets::t(key), assets::t(step));
    let next = action("workflow.next", "workflow.diagnose");
    let beside = action("workflow.beside", "workflow.diagnose");
    let select = |d: &mut Driver<Fixture>, key: &'static str| {
        let title = assets::t(key);
        let rect = d.node(Role::Button, title).bounds().unwrap();
        d.click_at((((rect.x0 + rect.x1) / 2.) as f32, rect.y0 as f32 + 20.));
        for _ in 0..3 {
            d.frame();
        }
    };
    let visible =
        |d: &Driver<Fixture>, label: &str| labels(&d.ctx, Role::Button).iter().any(|v| v == label);
    assert!(!visible(&d, &next) && !visible(&d, &beside));
    save(&d.r, "actions-idle");
    select(&mut d, "workflow.diagnose");
    assert!(visible(&d, &next) && visible(&d, &beside));
    save(&d.r, "actions-selected");
    select(&mut d, "workflow.diagnose");
    assert!(!visible(&d, &next) && !visible(&d, &beside));
    select(&mut d, "workflow.diagnose");
    select(&mut d, "workflow.fix");
    let other = action("workflow.next", "workflow.fix");
    assert!(visible(&d, &other) && !visible(&d, &next));
    d.key(cpui::Key::Escape);
    d.frame();
    assert!(!visible(&d, &other));
    select(&mut d, "workflow.diagnose");
    d.click_at((352., 260.));
    d.frame();
    assert!(!visible(&d, &next));
    d.click(Role::Button, &handle);
    d.frame();
    assert!(!visible(&d, &other));
    save(&d.r, "workflow-pick");
    d.click(Role::Button, assets::t("workflow.diagnose"));
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(
        labels(&d.ctx, Role::Button)
            .iter()
            .filter(|s| s.as_str() == "0/3")
            .count(),
        2
    );
    save(&d.r, "workflow-starter");
    // The selected card now opens its inspector, which has a delete action too.
    d.click(Role::Button, assets::t("workflow.properties"));
    d.frame();
    assert_eq!(
        labels(&d.ctx, Role::Button)
            .iter()
            .filter(|s| s.as_str() == assets::t("workflow.deleteStep"))
            .count(),
        3
    );
    select(&mut d, "workflow.diagnose");
    d.click(Role::Button, &next);
    for _ in 0..3 {
        d.frame();
    }
    d.node(
        Role::Button,
        &format!("{} 4", assets::t("workflow.agentStep")),
    );
    assert!(!visible(&d, &next));
    select(&mut d, "workflow.diagnose");
    d.click(Role::Button, &beside);
    for _ in 0..3 {
        d.frame();
    }
    d.node(Role::Button, &format!("{} 5", assets::t("workflow.branch")));
    save(&d.r, "workflow-added");
}

#[test]
fn compact_agent_menu_preserves_the_step_and_switches_its_provider() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    for (id, name) in [("codex", "Codex"), ("claude", "Claude Code")] {
        app.0.product.agents.push(serde_json::from_value(json!({
            "id":id,"name":name,"kind":id,"installed":true,"auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        })).unwrap());
    }
    app.0.product.workflows.templates = vec![template()];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 920.);
    for _ in 0..4 {
        d.frame();
    }
    let label = assets::t("workflow.agent");
    d.click(Role::Button, assets::t("workflow.properties"));
    d.frame();
    d.click(Role::Button, &format!("{label} · Codex"));
    d.frame();
    d.click(Role::MenuItem, "Claude Code");
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(
        d.node(Role::TextInput, assets::t("workflow.stepTitle"))
            .value(),
        Some("Design")
    );
    d.node(Role::Button, &format!("{label} · Claude Code"));
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some("gpt-6.3-astra"))
    );
}

#[test]
fn expanded_prompt_edits_the_draft_in_place_until_saved() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.product.workflows.templates = vec![template()];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 980.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, assets::t("workflow.properties"));
    d.frame();
    d.click(Role::Button, assets::t("workflow.expandPrompt"));
    for _ in 0..3 {
        d.frame();
    }
    d.type_text("Draft update");
    d.frame();
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    save(&d.r, "workflow-prompt-expanded");
    d.click(Role::Button, assets::t("item.showLess"));
    for _ in 0..3 {
        d.frame();
    }
    assert!(
        d.node(Role::MultilineTextInput, assets::t("workflow.task"))
            .value()
            .unwrap_or("")
            .contains("Draft update")
    );
    assert_eq!(
        d.app.0.product.workflows.templates[0].steps[0].prompt,
        "Do Design"
    );
}

#[test]
fn leaving_a_workflow_opens_the_selected_session_even_when_already_loaded() {
    let mut app = fixture();
    app.0.selected = "active".into();
    app.0.snapshot_ready = true;
    app.0.open_workflows(Page::List);
    app.0.open("active".into());
    assert!(!app.0.workflows_open());
    app.0.open_workflows(Page::Run("test".into()));
    app.0.open("step".into());
    assert!(!app.0.workflows_open());
}

#[test]
fn delayed_workflow_replies_do_not_replace_new_state_or_start_another_editor() {
    use crate::workflows::Request;
    let mut app = fixture();
    let mut second = template();
    second.id = "second".into();
    app.0.product.workflows.templates = vec![template(), second.clone()];
    app.0
        .open_workflows(Page::Template(Some(second.id.clone())));
    let count = app.0.product.pending.len();
    app.0.workflow_reply(
        Request::Saved {
            revision: 0,
            draft: Box::new(template()),
            start: Some(json!({"cwd":"other"})),
        },
        json!({"template":template()}),
    );
    assert_eq!(app.0.product.pending.len(), count);
    app.0
        .workflow_reply(Request::Deleted("flow".into()), json!({}));
    assert_eq!(app.0.product.workflows.templates, vec![second]);
    let old = paused_run();
    let mut recent = old.clone();
    recent.updated_at += 1;
    recent.archived = true;
    app.0.workflow_updated(recent);
    app.0.workflow_reply(Request::Runs, json!({"runs":[old]}));
    assert!(app.0.product.workflows.runs["run-1"].archived);
}

#[test]
fn connecting_without_opening_workflows_issues_no_requests() {
    let mut app = fixture();
    app.0.product.connected = true;
    let count = app.0.product.pending.len();
    app.0.workflows_connected();
    assert_eq!(app.0.product.pending.len(), count);
}

#[test]
fn completed_run_counts_review_rounds_once_across_multiple_targets() {
    let mut app = fixture();
    let mut run = paused_run();
    run.attention.clear();
    run.status = arco_proto::rpc::WorkflowRunStatus::Done;
    for step in &mut run.steps {
        step.status = arco_proto::rpc::WorkflowStepStatus::Done;
    }
    app.0.workflow_updated(run);
    app.0.product.workflows.page = Some(Page::Run("run-1".into()));
    let (state, target) = render(&mut app, 1440., 900.);
    save(&target, "workflow-run-done");
    let label = assets::t("workflow.runDone").replace("{n}", "3");
    assert!(
        state
            .accessibility()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label.as_str())
                || node.value() == Some(label.as_str()))
    );
}

#[test]
fn workflow_entry_and_creation_work_with_both_sidebar_widths() {
    use cpui::accesskit::Role;
    for collapsed in [false, true] {
        let mut app = fixture();
        app.0.product.agents.push(serde_json::from_value(json!({
            "id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        })).unwrap());
        super::files::gallery_settings(&mut app.0);
        app.0.product.prefs["sidebarCollapsed"] = json!(collapsed);
        if collapsed {
            app.0.product.prefs["theme"] = json!("dark");
        }
        let mut d = crate::test_driver::Driver::with_size(app, 1300., 820.);
        d.frame();
        d.click(Role::Button, assets::t("team.hub"));
        d.frame();
        assert!(matches!(d.app.0.product.workflows.page, Some(Page::Teams)));
        d.click(Role::Button, assets::t("workflow.sidebar"));
        for _ in 0..3 {
            d.frame();
        }
        assert!(matches!(d.app.0.product.workflows.page, Some(Page::List)));
        save(&d.r, if collapsed { "flow-dark" } else { "flow-start" });
        let button = |d: &crate::test_driver::Driver<Fixture>, label: &str| {
            d.nodes()
                .into_iter()
                .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
                .expect("workflow button")
                .1
        };
        // The list offers a dynamic team and a fixed workflow side by side.
        let new = button(&d, assets::t("team.flowEntry"));
        d.click_node(&new);
        for _ in 0..3 {
            d.frame();
        }
        assert!(matches!(
            d.app.0.product.workflows.page,
            Some(Page::Template(None))
        ));
        save(
            &d.r,
            if collapsed {
                "flow-first-dark"
            } else {
                "flow-first"
            },
        );
        let step = button(
            &d,
            assets::t(if collapsed {
                "workflow.addHumanStep"
            } else {
                "workflow.addAgentStep"
            }),
        );
        d.click_node(&step);
        for _ in 0..4 {
            d.frame();
        }
        let label = assets::t(if collapsed {
            "workflow.question"
        } else {
            "workflow.task"
        });
        let prompt = d.node(Role::MultilineTextInput, label);
        assert!(prompt.value().unwrap_or("").is_empty());
        save(
            &d.r,
            if collapsed {
                "flow-question"
            } else {
                "flow-prompt"
            },
        );
        d.click(Role::Button, assets::t("workflow.run"));
        d.frame();
        // The second fixture consists solely of a human decision: no model
        // should be offered as a recipient.
        let field = labels(&d.ctx, Role::MultilineTextInput)
            .iter()
            .any(|label| label == assets::t("workflow.runTask"));
        assert_eq!(field, !collapsed);
        save(
            &d.r,
            if collapsed {
                "flow-run-dark"
            } else {
                "flow-run"
            },
        );
    }
}

#[test]
fn a_new_chat_can_launch_a_saved_workflow_without_changing_the_draft() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    super::files::gallery_settings(&mut app.0);
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    app.0.new_thread(Some("C:/demo/Beacon".into()));
    app.0.drafts.insert(String::new(), "Keep this draft".into());
    let mut d = crate::test_driver::Driver::with_size(app, 1060., 780.);
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "new-workflow-entry");
    let open = |d: &mut crate::test_driver::Driver<Fixture>| {
        let button = d
            .nodes()
            .into_iter()
            .rfind(|(_, node)| {
                node.role() == Role::Button && node.label() == Some(assets::t("workflow.templates"))
            })
            .unwrap()
            .1;
        d.click_node(&button);
    };
    open(&mut d);
    let request = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            crate::backend::Command::Rpc(id, "workflows.templates", _) => Some(id),
            _ => None,
        })
        .unwrap();
    d.app
        .0
        .receive_reply(request, json!({"templates":[template()]}));
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "new-workflow-menu");
    d.click(Role::MenuItem, "Flow");
    for _ in 0..5 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("workflow.runTask"));
    d.type_text("Inspect the diff");
    save(&d.r, "new-workflow-launch");
    assert_eq!(d.app.0.drafts[""], "Keep this draft");
    while let Ok(command) = commands.try_recv() {
        assert!(!matches!(
            command,
            crate::backend::Command::Rpc(
                _,
                "workflows.start" | "workflows.saveTemplate" | "threads.start",
                _
            )
        ));
    }
    d.click(Role::Button, assets::t("workflow.run"));
    let (request, params) = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            crate::backend::Command::Rpc(id, "workflows.start", params) => Some((id, params)),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        params,
        json!({"templateId":"flow","templateUpdatedAt":1,"task":{"shared":null,"steps":{"design":"Inspect the diff"}},"cwd":"C:/demo/Beacon","isolateParallel":false})
    );
    d.app.0.receive_reply(request, json!({"run":paused_run()}));
    assert!(matches!(d.app.0.product.workflows.page, Some(Page::Run(_))));
    assert_eq!(d.app.0.drafts[""], "Keep this draft");
}

#[test]
fn workflow_plus_opens_editable_parallel_review_without_running() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    super::files::gallery_settings(&mut app.0);
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    app.0.panel_picker = true;
    let mut d = crate::test_driver::Driver::with_size(app, 1440., 900.);
    d.frame();
    d.click(Role::Button, assets::t("workflow.newTemplate"));
    for _ in 0..3 {
        d.frame();
    }
    assert!(!d.app.0.panel_picker);
    assert!(
        !labels(&d.ctx, Role::Button)
            .iter()
            .any(|s| s == assets::t("workflow.newTemplate"))
    );
    d.click(Role::Button, assets::t("workflow.reviewFlow"));
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, assets::t("workflow.properties"));
    d.frame();
    let prompt = d.node(Role::MultilineTextInput, assets::t("workflow.task"));
    assert_eq!(prompt.value(), Some(assets::t("workflow.codePrompt")));
    assert!(d.app.0.product.workflows.runs.is_empty());
    assert!(d.app.0.product.workflows.templates.is_empty());
    save(&d.r, "flow-parallel");
}

#[test]
#[ignore = "documentation captures"]
fn readme_workflow_create_gallery() {
    for dark in [false, true] {
        let mut c = Conversation::default();
        c.product.prefs = json!({
            "language": "zh",
            "theme": if dark { "dark" } else { "light" },
            "themeId": "default",
            "chatFontSize": 14.0,
            "projectExpanded": {"C:/demo/Atlas": true, "C:/demo/Beacon": true, "C:/demo/Orchid": true}
        });
        c.product.settings = serde_json::to_value(Settings::default()).unwrap();
        c.product.ready = true;
        super::files::gallery_settings(&mut c);
        c.product.agents.push(serde_json::from_value(json!({
            "id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        })).unwrap());
        assets::set_current(&c.product.prefs, dark);
        c.open_workflows(Page::Template(None));
        let mut app = Fixture(c);
        let fonts = assets::fonts(&app.0.product.prefs);
        let mut target = Offscreen::with_fonts(1320., 860., 1.25, &fonts).unwrap();
        let mut ctx = Context::new(Theme {
            motion: 0.,
            ..assets::theme(&app.0.product.prefs, dark)
        });
        for _ in 0..8 {
            ctx.frame(&mut target, &mut app);
        }
        save(
            &target,
            if dark {
                "workflow-create-dark"
            } else {
                "workflow-create-light"
            },
        );
    }
}

#[test]
fn decision_in_the_run_can_return_one_branch_without_opening_an_agent() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = fixture();
    let mut run = paused_run();
    run.attention.clear();
    run.template.name = "并行评审".into();
    run.task = Some("检查最近一次提交，重点关注回归风险。".into());
    run.template.steps[1].title = "代码评审".into();
    run.template.steps[2].title = "测试评审".into();
    run.template.steps[3].next.clear();
    run.template.steps.remove(3);
    run.steps.remove(3);
    for index in [1, 2] {
        run.template.steps[index].next = vec!["accept".into()];
    }
    run.steps[1].result = Some("发现一次重复请求，建议在回调中检查会话标识。".into());
    run.steps[2].result = Some("现有测试已通过，建议补充切换会话后的回归用例。".into());
    run.template.steps[3].title = "人工验收".into();
    run.template.steps[3].prompt = "是否通过本次评审？".into();
    run.template.steps[3].send_back = vec!["code".into(), "proto".into()];
    run.steps[3].status = arco_proto::rpc::WorkflowStepStatus::AwaitingDecision;
    app.0.workflow_updated(run);
    app.0.product.connected = true;
    app.0.open_workflows(Page::Run("run-1".into()));
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1290., 840.);
    for _ in 0..5 {
        d.frame();
    }
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    d.click(Role::ComboBox, assets::t("workflow.sendBackTargets"));
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::ListBoxOption, "测试评审");
    d.click(Role::TextInput, assets::t("review.add"));
    d.type_text("补充切换场景");
    d.frame();
    save(&d.r, "workflow-inline-approval");
    d.click(Role::Button, assets::t("workflow.sendBack"));
    let calls = std::iter::from_fn(|| wire.try_recv().ok())
        .filter_map(|cmd| match cmd {
            Command::Rpc(_, method, p) => Some((method, p)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [("workflows.decide", params)] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    assert_eq!(
        params["decision"],
        json!({"send_back_to":{"target":"proto"}})
    );
    assert_eq!(params["note"], "补充切换场景");
}

#[test]
fn slash_selection_and_enter_keep_the_chat_and_workflow_drafts_separate() {
    use crate::backend::{Backend, Command};
    use cpui::{Key, accesskit::Role};
    let mut app = fixture();
    super::files::gallery_settings(&mut app.0);
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.new_thread(Some("C:/demo/Beacon".into()));
    app.0.workflow_reply(
        crate::workflows::Request::Templates,
        json!({"templates":[template()]}),
    );
    let mut d = crate::test_driver::Driver::with_size(app, 1080., 820.);
    for _ in 0..5 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.type_text("/Flow");
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "workflow-slash");
    d.key(Key::Enter);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("workflow.runTask"));
    d.type_text("本次要求");
    d.key(Key::Escape);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.type_text("普通草稿");
    assert!(d.app.0.choose_workflow("flow"));
    for _ in 0..3 {
        d.frame();
    }
    let task = d.node(Role::MultilineTextInput, assets::t("workflow.runTask"));
    assert_eq!(task.value(), Some("本次要求"));
    d.click_node(&task);
    d.key(Key::Enter);
    d.key(Key::Enter);
    assert_eq!(d.app.0.drafts[""], "普通草稿");
    let calls = std::iter::from_fn(|| wire.try_recv().ok())
        .filter_map(|cmd| match cmd {
            Command::Rpc(
                _,
                method @ ("workflows.start"
                | "threads.start"
                | "threads.send"
                | "workflows.saveTemplate"),
                p,
            ) => Some((method, p)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [("workflows.start", params)] = calls.as_slice() else {
        panic!("{calls:?}")
    };
    assert_eq!(params["task"]["steps"]["design"], "本次要求");
}

#[test]
fn selecting_a_different_step_ignores_the_previous_history_and_keeps_its_draft() {
    use cpui::accesskit::Role;
    let mut app = step_view_fixture();
    let mut run = (*app.0.product.workflows.runs["run-1"]).clone();
    run.steps[2].thread_id = Some("codex:second".into());
    run.updated_at += 1;
    app.0.workflow_updated(run);
    let (backend, _commands) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1360., 880.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "协议与类型核验");
    let old = d.app.0.product.next;
    d.app
        .0
        .drafts
        .insert("claude:step".into(), "保留此步草稿".into());
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, assets::t("common.close"));
    d.frame();
    assert!(!d.app.0.child.visible());
    d.click(Role::Button, "Proto");
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(d.app.0.child.id, "codex:second");
    d.app.0.receive_reply(old, step_view_history("idle"));
    d.app.0.finish_history_for_test();
    d.frame();
    assert_eq!(d.app.0.child.id, "codex:second");
    assert_eq!(d.app.0.drafts["claude:step"], "保留此步草稿");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.value().is_some_and(|v| v.contains("类型核验通过")))
    );
}

#[test]
fn compact_step_inspector_keeps_the_prompt_and_save_in_view() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.product.workflows.templates = vec![template()];
    app.0.open_workflows(Page::Template(Some("flow".into())));
    app.0
        .product
        .workflows
        .editor
        .as_mut()
        .unwrap()
        .select("design");
    let mut d = crate::test_driver::Driver::with_size(app, 720., 700.);
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "workflow-compact-editor");
    let field = d.node(Role::MultilineTextInput, assets::t("workflow.task"));
    let save_button = d.node(Role::Button, assets::t("common.save"));
    for control in [field, save_button] {
        let b = control.bounds().unwrap();
        assert!(
            b.x0 >= 0. && b.x1 <= 720. && b.y0 >= 0. && b.y1 <= 700.,
            "{b:?}"
        );
    }
    d.key(cpui::Key::Escape);
    for _ in 0..3 {
        d.frame();
    }
    d.node(Role::Button, "Design");
}

#[test]
fn run_follows_a_finished_step_unless_it_holds_a_draft() {
    use arco_proto::rpc::WorkflowStepStatus as Status;
    for has_draft in [false, true] {
        let mut app = fixture();
        let mut run = paused_run();
        run.status = arco_proto::rpc::WorkflowRunStatus::Running;
        run.attention.clear();
        run.steps[3].status = Status::Running;
        run.steps[3].thread_id = Some("codex:review".into());
        app.0.workflow_updated(run.clone());
        app.0.open_workflows(Page::Run(run.id.clone()));
        let mut d = crate::test_driver::Driver::with_size(app, 1250., 820.);
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(d.app.0.child.id, "codex:review");
        if has_draft {
            d.app
                .0
                .drafts
                .insert("codex:review".into(), "unfinished".into());
        }
        run.steps[3].status = Status::Done;
        run.steps[4].status = Status::AwaitingDecision;
        run.updated_at += 1;
        d.app.0.workflow_updated(run);
        d.frame();
        assert_eq!(d.app.0.child.visible(), has_draft);
        if has_draft {
            assert_eq!(d.app.0.drafts["codex:review"], "unfinished");
        } else {
            d.node(cpui::accesskit::Role::Button, assets::t("workflow.approve"));
        }
    }
}

pub(super) fn three_reviews() -> WorkflowRun {
    use arco_proto::rpc::{WorkflowRunStatus, WorkflowStepStatus};
    let mut run = paused_run();
    run.attention.clear();
    run.status = WorkflowRunStatus::Running;
    run.template.name = "并行评审".into();
    run.task = Some("评审当前未提交的改动".into());
    for (n, title) in ["代码评审", "架构评审", "测试评审", "汇总意见", "人工验收"]
        .into_iter()
        .enumerate()
    {
        let def = &mut run.template.steps[n];
        def.title = title.into();
        if n < 3 {
            def.next = vec!["review".into()];
            def.prompt = format!("完成{title}，列出风险与建议。");
            run.steps[n].thread_id = Some(format!("codex:review{n}"));
            run.steps[n].status = WorkflowStepStatus::Running;
        } else {
            run.steps[n].status = WorkflowStepStatus::Pending;
        }
    }
    run
}

#[test]
fn parallel_steps_send_to_one_thread_and_the_canvas_preview_stays_put() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = fixture();
    let run = three_reviews();
    app.0.product.agents.push(serde_json::from_value(json!({
        "id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap());
    app.0.workflow_updated(run.clone());
    app.0.product.connected = true;
    app.0.open_workflows(Page::Run("run-1".into()));
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1370., 920.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(
        Role::Button,
        &format!("{} · 代码评审", assets::t("workflow.onlyTo")),
    );
    for _ in 0..3 {
        d.frame();
    }
    d.click(
        Role::MenuItemCheckBox,
        &format!("测试评审 · {}", assets::t("workflow.status.running")),
    );
    for _ in 0..3 {
        d.frame();
    }
    let id = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|cmd| match cmd {
            Command::Rpc(id, "threads.open", p) if p["threadId"] == "codex:review2" => Some(id),
            _ => None,
        })
        .unwrap();
    let mut history = step_view_history("running");
    history["thread"]["id"] = json!("codex:review2");
    history["thread"]["agentId"] = json!("codex");
    history["thread"]["title"] = json!("测试评审");
    history["items"][0]["content"][0]["text"] =
        json!("【工作流「并行评审」· 步骤「测试评审」】\n检查本次改动的测试覆盖。");
    history["items"][1]["text"] = json!("已找到相关测试，正在核对失败分支和重试路径。");
    history["options"] = step_access();
    d.app.0.receive_reply(id, history);
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    d.click(
        Role::MultilineTextInput,
        assets::t("workflow.steerPlaceholder"),
    );
    d.type_text("重点看取消后的回调");
    d.frame();
    save(&d.r, "parallel-target");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.label() == Some(assets::t("item.thinking"))
                || n.value() == Some(assets::t("item.thinking")))
    );
    d.key(cpui::Key::Enter);
    let sent: Vec<_> = std::iter::from_fn(|| wire.try_recv().ok())
        .filter_map(|cmd| match cmd {
            Command::Rpc(_, "threads.send", p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["threadId"], "codex:review2");
    assert_eq!(sent[0]["mode"], "steer");
    d.click(Role::Button, assets::t("workflow.backToCanvas"));
    for _ in 0..5 {
        d.frame();
    }
    let original = d.node(Role::Button, "代码评审").bounds().unwrap();
    for label in ["代码评审", "架构评审"] {
        d.click(Role::Button, label);
        for _ in 0..4 {
            d.frame();
        }
        d.first(Role::Dialog);
        let mut answer = step_view_history("running");
        answer["thread"]["id"] = json!(d.app.0.child.id);
        answer["thread"]["agentId"] = json!("codex");
        answer["thread"]["title"] = json!(label);
        answer["items"][0]["content"][0]["text"] = json!(format!(
            "【工作流「并行评审」· 步骤「{label}」】\n检查这次变更对模块边界的影响。"
        ));
        answer["items"][1]["text"] = json!("已核对接口和依赖关系，正在检查回调的生命周期。");
        d.app.0.receive_reply(d.app.0.product.next, answer);
        d.app.0.finish_history_for_test();
        for _ in 0..4 {
            d.frame();
        }
        save(&d.r, "canvas-preview");
        d.click(Role::Button, assets::t("common.close"));
        for _ in 0..4 {
            d.frame();
        }
        assert!(!d.app.0.child.visible());
        assert_eq!(d.node(Role::Button, "代码评审").bounds().unwrap(), original);
    }
}

#[test]
fn starting_parallel_run_keeps_separate_notes_for_each_recipient() {
    use crate::backend::{Backend, Command};
    use cpui::accesskit::Role;
    let mut app = fixture();
    super::files::gallery_settings(&mut app.0);
    let (backend, mut wire) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.new_thread(Some("C:/demo/Beacon".into()));
    app.0.workflow_reply(
        crate::workflows::Request::Templates,
        json!({"templates":[three_reviews().template]}),
    );
    assert!(app.0.choose_workflow("flow"));
    let mut d = crate::test_driver::Driver::with_size(app, 1320., 860.);
    for _ in 0..4 {
        d.frame();
    }
    let field = assets::t("workflow.runTask");
    d.click(Role::MultilineTextInput, field);
    d.type_text("只检查锁顺序");
    d.click(Role::Button, "测试评审");
    d.frame();
    d.click(Role::MultilineTextInput, field);
    d.type_text("补充异常路径的测试建议");
    d.click(Role::Button, "代码评审");
    d.frame();
    assert_eq!(
        d.node(Role::MultilineTextInput, field).value(),
        Some("只检查锁顺序")
    );
    d.frame();
    save(&d.r, "parallel-supplements");
    d.click(Role::Button, assets::t("workflow.run"));
    let payload = std::iter::from_fn(|| wire.try_recv().ok())
        .find_map(|cmd| match cmd {
            Command::Rpc(_, "workflows.start", params) => Some(params),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        payload["task"],
        json!({"shared":null,"steps":{"design":"只检查锁顺序","proto":"补充异常路径的测试建议"}})
    );
}

#[test]
fn completed_human_step_uses_real_title_and_formatted_result() {
    use arco_proto::rpc::WorkflowStepStatus as S;
    let mut run = three_reviews();
    run.status = arco_proto::rpc::WorkflowRunStatus::Done;
    run.template.steps[4].title = "新步骤".into();
    run.template.steps[4].prompt.clear();
    for step in &mut run.steps {
        step.status = S::Done;
    }
    run.steps[3].result=Some("**已接受评审结果**\n\n通过 `ctest` 测试。\n\n```arco-review\n{\"pass\":true,\"comments\":[]}\n```".into());
    let mut app = fixture();
    app.0.workflow_updated(run);
    app.0.open_workflows(Page::Run("run-1".into()));
    let mut d = crate::test_driver::Driver::with_size(app, 1380., 820.);
    for _ in 0..8 {
        d.frame();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let label = assets::t("workflow.groupRecent").replace("{n}", "1");
    d.click(cpui::accesskit::Role::Button, &label);
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "approval-result");
    let values = d
        .nodes()
        .into_iter()
        .map(|(_, node)| node.value().or(node.label()).unwrap_or_default().to_owned())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        values.contains("已接受评审结果") && values.contains("人工验收"),
        "{values}"
    );
    assert!(
        !values.contains("新步骤") && !values.contains("arco-review") && !values.contains("**")
    );
}

#[test]
fn workflow_mention_in_an_existing_chat_keeps_the_original_conversation() {
    use cpui::{Key, accesskit::Role};
    let mut app = fixture();
    super::files::gallery_settings(&mut app.0);
    let owner = app.0.selected.clone();
    assert!(!owner.is_empty());
    app.0.product.connected = true;
    app.0.snapshot_ready = true;
    app.0.workflow_reply(
        crate::workflows::Request::Templates,
        json!({"templates":[three_reviews().template]}),
    );
    let (backend, mut wire) = crate::backend::Backend::recording();
    app.0.backend = Some(backend);
    let mut d = crate::test_driver::Driver::with_size(app, 1330., 910.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.type_text("保留草稿 @工作流");
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "existing-mention");
    d.key(Key::Enter);
    for _ in 0..4 {
        d.frame();
    }
    save(&d.r, "existing-launch");
    assert!(
        !d.ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(assets::t("workflow.project")))
    );
    d.node(Role::MultilineTextInput, assets::t("workflow.runTask"));
    assert_eq!(d.app.0.drafts[&owner], "保留草稿 ");
    assert_eq!(d.app.0.selected, owner);
    assert!(
        !std::iter::from_fn(|| wire.try_recv().ok()).any(|c| matches!(
            c,
            crate::backend::Command::Rpc(_, "workflows.start" | "threads.send", _)
        ))
    );
}
