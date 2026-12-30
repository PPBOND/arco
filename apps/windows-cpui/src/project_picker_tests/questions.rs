use super::*;

#[test]
fn running_progress_stays_visible_while_opening_streaming_and_queued() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    thread.live = true;
    thread.agent_id = "antigravity".into();
    app.product.agents[0].id = "antigravity".into();
    app.product.agents[0].name = "Antigravity".into();
    app.product.agents[0].capabilities.mid_turn_input = true;
    app.product.queue = vec![arco_proto::QueuedMessage {
        id: "q-1".into(),
        content: vec![arco_proto::ContentBlock::Text {
            text: "Follow-up".into(),
        }]
        .into(),
    }];
    app.drafts.remove(&app.selected);
    let visible = |d: &Driver<Page>, text: &str| {
        d.nodes().iter().any(|(_, n)| {
            n.value().or(n.label()) == Some(text)
                && n.bounds().is_some_and(|r| r.y0 >= 0. && r.y1 <= 760.)
        })
    };
    d.app.0.opening = true;
    settle(&mut d);
    assert!(visible(&d, "处理中"));
    d.app.0.opening = false;
    for (id, kind, text) in [
        ("thinking", "reasoning", "思考中"),
        ("answer", "agent_message", "正在回复"),
    ] {
        d.app.0.set_item(
            serde_json::from_value(json!({"type":kind,"id":format!("running-probe-{id}"),
            "ordinal":if id=="thinking" {998} else {999},"text":"Still working","streaming":true}))
            .unwrap(),
        );
        settle(&mut d);
        assert!(visible(&d, text), "{kind}");
    }
    save(&mut d, "running-stream-queue");
    d.click(Role::Button, t("composer.steer"));
    assert!(
        rpcs(&mut rx)
            .iter()
            .any(|(_, m, p)| *m == "threads.steerQueued" && p["queueId"] == "q-1")
    );
    for status in [
        arco_proto::ThreadStatus::AwaitingInput,
        arco_proto::ThreadStatus::Idle,
        arco_proto::ThreadStatus::Error,
    ] {
        d.app.0.product.thread.as_mut().unwrap().status = status;
        settle(&mut d);
        assert!(!visible(&d, "正在回复") && !visible(&d, "处理中"));
    }
}

#[test]
fn new_child_uses_only_confirmed_access_from_its_live_parent() {
    for pending in [false, true] {
        let (mut d, _rx) = existing_picker(true);
        let app = &mut d.app.0;
        let parent = app.selected.clone();
        let thread = app.product.thread.as_mut().unwrap();
        thread.agent_id = "codex".into();
        thread.cwd = Some("C:/fixture".into());
        thread.live = true;
        app.product.agent = "claude".into();
        let options = |value: &str| {
            json!({"commands":[], "options":[{
                "id":"permissions","category":"mode","name":"Permissions","currentValue":value,
                "choices":[{"value":"read-only","name":"Read only"},{"value":"write","name":"Write"}]
            }]})
        };
        app.product.options =
            serde_json::from_value(options("read-only")["options"].clone()).unwrap();
        if pending {
            app.product
                .option_edits
                .insert((parent.clone(), "permissions".into()), 123);
        }
        app.new_child(&parent, "C:/fixture".into());
        assert_eq!(app.product.agent, "codex");
        app.install_options(serde_json::from_value(options("write")).unwrap());
        assert_eq!(
            app.product.options[0].current_value,
            if pending { "write" } else { "read-only" }
        );
    }
}

#[test]
fn unsupported_agent_stops_only_after_confirmation() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    thread.live = true;
    thread.agent_id.clone_from(&app.product.agents[0].id);
    app.product.agents[0].capabilities.mid_turn_input = false;
    app.product.queue = vec![arco_proto::QueuedMessage {
        id: "next".into(),
        content: vec![arco_proto::ContentBlock::Text {
            text: "follow up".into(),
        }]
        .into(),
    }];
    for (choice, stale) in [
        ("common.cancel", false),
        ("common.confirm", true),
        ("common.confirm", false),
    ] {
        settle(&mut d);
        d.click(Role::Button, "停止并发送");
        settle(&mut d);
        assert!(
            !rpcs(&mut rx)
                .iter()
                .any(|(_, m, _)| *m == "threads.steerQueued")
        );
        if stale {
            d.app.0.generation += 1;
        }
        d.click(Role::Button, t(choice));
        settle(&mut d);
        let actions = rpcs(&mut rx)
            .into_iter()
            .filter(|(_, m, _)| *m == "threads.steerQueued")
            .collect::<Vec<_>>();
        if choice == "common.cancel" || stale {
            assert!(actions.is_empty());
        } else {
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].2["stopAndSend"], true);
            assert_eq!(actions[0].2["queueId"], "next");
            assert!(actions[0].2.get("confirmationContext").is_none());
        }
    }
}

#[test]
fn active_followups_use_capability_and_respect_explicit_queue() {
    for agent in ["codex", "claude", "antigravity", "kiro", "devin", "custom"] {
        let (mut d, mut rx) = existing_picker(true);
        let app = &mut d.app.0;
        let thread = app.product.thread.as_mut().unwrap();
        thread.status = arco_proto::ThreadStatus::Running;
        thread.live = true;
        thread.agent_id = agent.into();
        app.product.agents.truncate(1);
        app.product.agents[0].id = agent.into();
        app.product.agents[0].capabilities.mid_turn_input = false;
        assert_eq!(app.default_send_mode(), "queue");
        app.product.agents[0].capabilities.mid_turn_input = true;
        app.product.prefs["runningSendMode"] = json!("queue");
        assert_eq!(app.default_send_mode(), "queue");
        app.product.prefs["runningSendMode"] = Value::Null;
        assert_eq!(app.default_send_mode(), "steer");
        app.send_draft();
        let sends = rpcs(&mut rx)
            .into_iter()
            .filter(|(_, m, _)| *m == "threads.send")
            .collect::<Vec<_>>();
        assert_eq!(sends.len(), 1, "{agent}");
        assert_eq!(sends[0].2["mode"], "steer", "{agent}");
    }
}

#[test]
fn stop_dispatches_on_release_and_blocks_repeat_until_failure_or_turn_end() {
    let (mut d, mut rx) = existing_picker(true);
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Running;
    settle(&mut d);
    let pos = crate::test_driver::center(&d.node(Role::Button, t("composer.stop")));
    d.ctx.input.pointer = Some(pos);
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    let start = std::time::Instant::now();
    d.frame();
    let (id, _, params) = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "threads.interrupt")
        .unwrap();
    println!(
        "stop RPC observed in release frame, frame including render {:?}",
        start.elapsed()
    );
    assert_eq!(params["threadId"], d.app.0.selected);
    d.frame();
    assert!(d.node(Role::Button, "正在停止…").is_disabled());
    d.click_at(pos);
    assert!(
        rpcs(&mut rx)
            .iter()
            .all(|(_, m, _)| *m != "threads.interrupt")
    );
    d.app.0.reject_reply(id, "busy".into(), "busy".into());
    settle(&mut d);
    d.click(Role::Button, t("composer.stop"));
    let retry = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "threads.interrupt")
        .unwrap()
        .0;
    d.app.0.receive_reply(retry, json!({}));
    assert!(d.app.0.stopping());
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Idle;
    d.frame();
    assert!(!d.app.0.stopping());
    assert_eq!(d.app.0.drafts[&d.app.0.selected], "  继续上一步  ");
}

#[test]
fn suggested_reply_needs_explicit_send_and_preserves_the_main_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let thread = d.app.0.selected.clone();
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Idle;
    let choice = "2. 保留分期开发";
    let mut item:arco_proto::Item=serde_json::from_value(json!({
        "id":"arco:suggested-reply:test","ordinal":998,"type":"request","requestId":"arco:suggested-reply:test",
        "title":"你希望采用哪种方式？","body":{"type":"questions",
        "questions":[{"id":"reply","text":"你希望采用哪种方式？","multiSelect":false,"allowFreeText":true,
        "choices":[{"label":"1. 一次完成（推荐）"},{"label":choice}]}]}
    })).unwrap();
    d.app.0.set_item(item.clone());
    settle(&mut d);
    assert!(!d.app.0.main_turn_running());
    let left = d
        .node(Role::RadioButton, "1. 一次完成（推荐）")
        .bounds()
        .unwrap();
    let right = d.node(Role::RadioButton, choice).bounds().unwrap();
    assert!(left.y1 < right.y0 && (left.x0 - right.x0).abs() < 2.);
    assert!(d.node(Role::Button, t("request.sendReply")).is_disabled());
    d.click(Role::RadioButton, choice);
    settle(&mut d);
    assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
        *m,
        "threads.respond" | "threads.send" | "conversations.submit"
    )));
    save(&mut d, "suggested-reply");
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Running;
    settle(&mut d);
    assert!(d.app.0.main_turn_running());
    assert!(has(&d, Role::Button, t("composer.stop")));
    assert!(d.node(Role::Button, t("request.sendReply")).is_disabled());
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Idle;
    settle(&mut d);
    assert!(!d.node(Role::Button, t("request.sendReply")).is_disabled());
    let own = d.node(Role::RadioButton, "自己填写").bounds().unwrap();
    assert!((own.x0 - left.x0).abs() < 2. && own.y0 > right.y1);
    let send = d
        .node(Role::Button, t("request.sendReply"))
        .bounds()
        .unwrap();
    d.click_at((
        ((own.x1 + send.x0) * 0.5) as f32,
        ((own.y0 + own.y1) * 0.5) as f32,
    ));
    settle(&mut d);
    assert!(!has(&d, Role::MultilineTextInput, "或自行回答"));
    let key = (thread.clone(), "sandbox".to_owned());
    d.app.0.product.option_edits.insert(key.clone(), 100);
    settle(&mut d);
    assert!(d.node(Role::Button, t("request.sendReply")).is_disabled());
    d.app.0.product.option_edits.remove(&key);
    let target=serde_json::from_value(json!({"agentId":"antigravity","optionId":"model","model":"neon","label":"Neon","version":"fixture"})).unwrap();
    d.app
        .0
        .product
        .continuity
        .routes
        .insert(thread.clone(), crate::completions::Selection::new(target));
    settle(&mut d);
    assert!(d.node(Role::Button, t("request.sendReply")).is_disabled());
    d.app.0.product.continuity.routes.remove(&thread);
    settle(&mut d);
    assert!(!d.node(Role::Button, t("request.sendReply")).is_disabled());
    d.click(Role::Button, t("request.sendReply"));
    let replies: Vec<_> = rpcs(&mut rx)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.respond")
        .collect();
    assert_eq!(replies.len(), 1);
    let params = &replies[0].2;
    assert_eq!(params["threadId"], thread);
    assert_eq!(params["resolution"]["answers"], json!({"reply":[choice]}));
    d.app.0.generation += 1;
    d.app.0.status = "new view".into();
    d.app
        .0
        .reject_reply(replies[0].0, "busy".into(), "old view".into());
    assert_eq!(d.app.0.status, "new view");
    assert_eq!(
        d.app.0.product.composer.question_drafts[&(thread.clone(), item.id.clone())]
            .error
            .as_deref(),
        Some("old view")
    );
    if let arco_proto::ItemKind::Request(req) = &mut item.kind {
        req.resolution = Some(serde_json::from_value(params["resolution"].clone()).unwrap());
    }
    d.app.0.set_item(item);
    settle(&mut d);
    assert!(!has(&d, Role::RadioButton, choice));
    assert_eq!(d.app.0.drafts[&thread], "  继续上一步  ");
}

#[test]
fn codex_async_question_stays_actionable_while_tools_continue() {
    let (mut d, mut rx) = existing_picker(true);
    let thread = d.app.0.selected.clone();
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::AwaitingInput;
    let mut item: arco_proto::Item = serde_json::from_value(json!({
        "id":"call_build","ordinal":999,"type":"request","requestId":"codex:async:call_build",
        "callId":"call_build","title":"Codex has a question","body":{"type":"questions",
        "questions":[{"id":"0","text":"是否备份并替换当前运行的 Windows 桌面端？",
        "multiSelect":false,"allowFreeText":true,
        "choices":[{"label":"只准备可用的 Windows 程序，保留当前进程"},
                   {"label":"备份、替换并重启 Windows 桌面端"}]}]}
    }))
    .unwrap();
    d.app.0.set_item(item.clone());
    d.app.0.set_item(
        serde_json::from_value(json!({
            "type":"reasoning","id":"next","ordinal":1000,"text":"Checking build","streaming":true
        }))
        .unwrap(),
    );
    settle(&mut d);
    let choice = "备份、替换并重启 Windows 桌面端";
    d.click(Role::RadioButton, choice);
    settle(&mut d);
    assert!(
        d.app.0.main_turn_running(),
        "an async question does not pause tools"
    );
    save(&mut d, "codex-async-question");
    d.click(Role::Button, t("request.submit"));
    let replies: Vec<_> = rpcs(&mut rx)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.respond")
        .collect();
    assert_eq!(replies.len(), 1);
    let params = &replies[0].2;
    assert_eq!(params["threadId"], thread);
    assert_eq!(params["requestId"], "codex:async:call_build");
    assert_eq!(params["resolution"]["answers"]["0"], json!([choice]));
    if let arco_proto::ItemKind::Request(req) = &mut item.kind {
        req.resolution = Some(serde_json::from_value(params["resolution"].clone()).unwrap());
    }
    d.app.0.set_item(item);
    settle(&mut d);
    assert!(!has(&d, Role::RadioButton, choice));
    assert_eq!(d.app.0.drafts[&thread], "  继续上一步  ");
}

fn question(id: &str, multiple: bool, free: bool) -> Value {
    json!({"id":id,"header":"检查方式","text":"你希望怎么执行强制检查？","multiSelect":multiple,"allowFreeText":free,
        "choices":[{"label":"提交前检查","description":"每次提交前自动运行检查。"},
            {"label":"合并时检查","description":"在合并请求中显示检查结果。"}]})
}

fn form(questions: Value, narrow: bool) -> (Driver<Page>, UnboundedReceiver<Command>) {
    let (host, rx) = existing_picker(true);
    let mut app = host.app.0;
    if narrow {
        app.product.prefs["theme"] = json!("dark");
    }
    app.set_item(serde_json::from_value(json!({
        "id":"ask","ordinal":999,"type":"request","requestId":"ask-1","title":"Claude needs an answer",
        "body":{"type":"questions","questions":questions}
    })).unwrap());
    (driver(app, if narrow { 392. } else { 1152. }, 720.), rx)
}

#[test]
#[ignore = "offscreen question and composer timings"]
fn question_frame_performance() {
    for narrow in [false, true] {
        let (mut d, _rx) = form(json!([question("q", false, true)]), narrow);
        d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::AwaitingInput;
        let key = (d.app.0.selected.clone(), "ask".to_owned());
        d.click(Role::RadioButton, "提交前检查");
        let mut alternative = vec!["合并时检查".to_owned()];
        let mut samples = [0; 120];
        for frame in 0..samples.len() + 16 {
            let draft = d
                .app
                .0
                .product
                .composer
                .question_drafts
                .get_mut(&key)
                .unwrap();
            let selected = draft.selected.get_mut("q").unwrap();
            std::mem::swap(selected, &mut alternative);
            let start = std::time::Instant::now();
            d.frame();
            if frame >= 16 {
                samples[frame - 16] = start.elapsed().as_micros();
            }
        }
        samples.sort_unstable();
        eprintln!(
            "question narrow={narrow} p50={}us p95={}us",
            samples[60], samples[113]
        );
        save(
            &mut d,
            if narrow {
                "running-narrow"
            } else {
                "running-wide"
            },
        );
    }
}

fn response(rx: &mut UnboundedReceiver<Command>) -> (u64, Value) {
    let mut replies = rpcs(rx)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.respond");
    let (id, _, params) = replies.next().unwrap();
    assert!(replies.next().is_none());
    assert_eq!(params["requestId"], "ask-1");
    (id, params["resolution"].clone())
}

#[test]
fn long_options_keep_full_width_even_in_a_wide_window() {
    let long = "第一种方式会同时调整这两个项目中的配置，并在完成之后运行完整的本地验证。";
    let (mut d, _rx) = form(
        json!([{"id":"wide","text":"请选择处理方式","multiSelect":false,"allowFreeText":false,
        "choices":[{"label":long},{"label":"先查看差异"}]}]),
        false,
    );
    let first = d.node(Role::RadioButton, long).bounds().unwrap();
    let second = d.node(Role::RadioButton, "先查看差异").bounds().unwrap();
    assert!(first.y1 < second.y0);
    d.click(Role::RadioButton, "先查看差异");
    settle(&mut d);
    assert!(!d.node(Role::Button, t("request.submit")).is_disabled());
    save(&mut d, "questions-long");
}

#[test]
fn single_choice_and_custom_answer_are_exclusive_and_retryable() {
    for narrow in [false, true] {
        let (mut d, mut rx) = form(json!([question("q", false, true)]), narrow);
        let submit = t("request.submit");
        let left = d.node(Role::RadioButton, "提交前检查").bounds().unwrap();
        let right = d.node(Role::RadioButton, "合并时检查").bounds().unwrap();
        assert!(left.y1 < right.y0 && (left.x0 - right.x0).abs() < 2.);
        assert!(d.node(Role::Button, submit).is_disabled());
        d.click(Role::RadioButton, "提交前检查");
        settle(&mut d);
        let choice = d
            .nodes()
            .iter()
            .find(|(_, n)| n.value() == Some("合并时检查"))
            .unwrap()
            .1
            .clone();
        d.click_node(&choice);
        settle(&mut d);
        let key = (d.app.0.selected.clone(), "ask".to_string());
        assert_eq!(
            d.app.0.product.composer.question_drafts[&key].selected["q"],
            ["合并时检查"]
        );
        save(
            &mut d,
            if narrow {
                "questions-narrow"
            } else {
                "questions-single"
            },
        );
        assert!(!has(&d, Role::MultilineTextInput, "或自行回答"));
        d.click(Role::RadioButton, "自己填写");
        settle(&mut d);
        d.click(Role::MultilineTextInput, "或自行回答");
        d.type_text("参考团队已有的检查规则");
        settle(&mut d);
        d.click(Role::RadioButton, "提交前检查");
        settle(&mut d);
        d.click(Role::Button, submit);
        settle(&mut d);
        assert!(d.node(Role::Button, submit).is_disabled());
        let (id, value) = response(&mut rx);
        assert_eq!(
            value,
            json!({"type":"answered","answers":{"q":["提交前检查"]}})
        );
        d.app.0.reject_reply(id, "busy".into(), "busy".into());
        settle(&mut d);
        d.click(Role::RadioButton, "自己填写");
        settle(&mut d);
        d.click(Role::Button, submit);
        let (_, value) = response(&mut rx);
        assert_eq!(value["answers"]["q"], json!(["参考团队已有的检查规则"]));
        assert_eq!(d.app.0.drafts[&key.0], "  继续上一步  ");
    }
}

#[test]
fn enter_in_the_focused_reply_advances_then_submits() {
    let (mut d, mut rx) = form(
        json!([
            {"id":"one","text":"First","multiSelect":false,"allowFreeText":true,"choices":[]},
            {"id":"two","text":"Second","multiSelect":false,"allowFreeText":true,"choices":[]}
        ]),
        false,
    );
    d.click(Role::MultilineTextInput, t("request.otherPlaceholder"));
    d.key(cpui::Key::Enter);
    assert!(d.node(Role::Button, "下一题").is_disabled());
    d.type_text("中文");
    d.key(cpui::Key::Enter);
    settle(&mut d);
    d.type_text("second");
    d.key(cpui::Key::Enter);
    let (_, value) = response(&mut rx);
    assert_eq!(value["answers"], json!({"one":["中文"],"two":["second"]}));
}

#[test]
fn multi_choice_supplement_and_text_only_keep_order_and_content() {
    let (mut d, mut rx) = form(
        json!([question("z",true,true),
        {"id":"a","text":"补充说明","multiSelect":false,"allowFreeText":true,"choices":[]}]),
        false,
    );
    assert!(d.node(Role::Button, "下一题").is_disabled());
    for label in ["提交前检查", "合并时检查", "提交前检查", "提交前检查"] {
        d.click(Role::CheckBox, label);
        settle(&mut d);
    }
    d.click(Role::MultilineTextInput, "补充或自行回答");
    d.type_text("保留报告");
    settle(&mut d);
    save(&mut d, "questions-multiple");
    d.click(Role::Button, "下一题");
    settle(&mut d);
    assert!(d.node(Role::Button, t("request.submit")).is_disabled());
    d.click(Role::MultilineTextInput, t("request.otherPlaceholder"));
    d.type_text("  ");
    settle(&mut d);
    assert!(d.node(Role::Button, t("request.submit")).is_disabled());
    d.type_text("逐项验证");
    settle(&mut d);
    d.click(Role::Button, "上一题");
    settle(&mut d);
    d.click(Role::Button, "下一题");
    settle(&mut d);
    d.click(Role::Button, t("request.submit"));
    let (_, value) = response(&mut rx);
    assert_eq!(
        value["answers"],
        json!({"z":["合并时检查","提交前检查","保留报告"],"a":["逐项验证"]})
    );
    let mut req = d.app.0.timeline.requests["ask"].clone();
    req.resolution = Some(serde_json::from_value(value).unwrap());
    d.app.0.set_item(arco_proto::Item {
        id: "ask".into(),
        ordinal: 999,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::Request(req),
    });
    settle(&mut d);
    save(&mut d, "questions-answered");
    let labels: Vec<_> = d
        .nodes()
        .iter()
        .filter_map(|(_, n)| n.value().map(str::to_owned))
        .collect();
    assert!(
        labels.windows(4).any(|v| v
            == [
                "你希望怎么执行强制检查？",
                "合并时检查、提交前检查、保留报告",
                "补充说明",
                "逐项验证"
            ]),
        "{labels:?}"
    );
}

#[test]
fn closed_choice_hides_text_and_cancel_does_not_send() {
    let (mut d, mut rx) = form(json!([question("one", false, false)]), true);
    assert!(!has(&d, Role::MultilineTextInput, "或自行回答"));
    d.click(Role::Button, t("common.cancel"));
    assert_eq!(response(&mut rx).1, json!({"type":"cancelled"}));
    assert!(!d.app.0.product.pending_sends.contains(&d.app.0.selected));
}

#[test]
fn optional_radio_can_be_cleared_without_sending_it() {
    let mut optional = question("mode", false, false);
    optional["optional"] = json!(true);
    let (mut d, mut rx) = form(json!([optional]), true);
    d.click(Role::RadioButton, "提交前检查");
    settle(&mut d);
    d.click(Role::Button, "清除选择");
    settle(&mut d);
    d.click(Role::Button, t("request.submit"));
    assert_eq!(response(&mut rx).1["answers"], json!({}));
}

#[test]
fn optional_questions_can_be_skipped_before_or_after_a_required_choice() {
    for optional_first in [true, false] {
        let optional = json!({"id":"notes", "text":"Optional notes", "optional":true,
            "choices":[], "multiSelect":false, "allowFreeText":true});
        let required = question("required", false, false);
        let questions = if optional_first {
            json!([optional, required])
        } else {
            json!([required, optional])
        };
        let (mut d, mut rx) = form(questions, false);
        if optional_first {
            assert!(!d.node(Role::Button, "下一题").is_disabled());
            d.click(Role::Button, "下一题");
            settle(&mut d);
            assert!(d.node(Role::Button, t("request.submit")).is_disabled());
        }
        d.click(Role::RadioButton, "提交前检查");
        settle(&mut d);
        if !optional_first {
            d.click(Role::Button, "下一题");
            settle(&mut d);
        }
        assert!(!d.node(Role::Button, t("request.submit")).is_disabled());
        d.click(Role::Button, t("request.submit"));
        assert_eq!(
            response(&mut rx).1["answers"],
            json!({"required":["提交前检查"]})
        );
    }
}

#[test]
fn custom_answer_shift_enter_wraps_and_enter_sends_only_the_reply() {
    let (mut d, mut rx) = form(json!([question("q", false, true)]), false);
    d.click(Role::RadioButton, "提交前检查");
    settle(&mut d);
    assert!(!has(&d, Role::MultilineTextInput, "或自行回答"));
    d.click(Role::RadioButton, "自己填写");
    settle(&mut d);
    d.type_text("先检查");
    d.ctx.input.shift = true;
    d.key(Key::Enter);
    d.ctx.input.shift = false;
    d.type_text("再提交");
    settle(&mut d);
    save(&mut d, "questions-custom");
    assert!(!rpcs(&mut rx).iter().any(|(_, method, _)| matches!(
        *method,
        "threads.respond" | "threads.send" | "conversations.submit"
    )));
    assert_eq!(d.app.0.drafts[&d.app.0.selected], "  继续上一步  ");
    d.key(Key::Enter);
    assert_eq!(
        response(&mut rx).1["answers"]["q"],
        json!(["先检查\n再提交"])
    );
    assert_eq!(d.app.0.drafts[&d.app.0.selected], "  继续上一步  ");
}

#[test]
fn disconnected_controls_never_dispatch_a_stop_or_answer() {
    let (mut d, mut rx) = form(json!([question("q", false, true)]), true);
    d.click(Role::RadioButton, "提交前检查");
    d.app.0.product.connected = false;
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::AwaitingInput;
    settle(&mut d);
    for label in [t("request.submit"), t("common.cancel"), t("composer.stop")] {
        let button = d.node(Role::Button, label);
        assert!(button.is_disabled(), "{label}");
        d.click_node(&button);
    }
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "threads.interrupt" | "threads.respond"))
    );
    d.app.0.product.connected = true;
    settle(&mut d);
    d.click(Role::Button, t("request.submit"));
    assert_eq!(response(&mut rx).1["answers"]["q"], json!(["提交前检查"]));
}

#[test]
fn child_steering_requires_a_live_writable_running_codex_turn() {
    let (mut d, _) = existing_picker(true);
    let app = &mut d.app.0;
    for (live, resumable, direct, expected) in [
        (false, false, Some(false), false),
        (false, true, None, false),
        (true, true, None, true),
        (false, true, Some(true), true),
        (true, true, Some(false), false),
    ] {
        let thread = app.product.thread.as_mut().unwrap();
        thread.can_accept_direct_input = direct;
        thread.status = arco_proto::ThreadStatus::Running;
        thread.live = live;
        thread.resumable = resumable;
        thread.agent_id.clone_from(&app.product.agents[0].id);
        app.product.agents[0].capabilities.mid_turn_input = true;
        assert_eq!(app.can_steer(), expected);
    }
}
