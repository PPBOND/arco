use super::*;

#[test]
fn same_thread_model_send_retains_the_timeline() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let id = app.selected.clone();
    let generation = app.generation;
    let thread = app.product.thread.clone().unwrap();
    let target = serde_json::from_value(json!({"agentId":thread.agent_id,"optionId":"model","model":"other","label":"Other","version":"fixture"})).unwrap();
    let mut route = crate::completions::Selection::new(target, 0, String::new());
    route.notice_shown = true;
    app.product.continuity.routes.insert(id.clone(), route);
    app.drafts.insert(id.clone(), "model-switch-marker".into());
    app.send_draft();
    let preview = app.product.next;
    assert!(app.outgoing_shown());
    assert!(!app.product.pending_sends.contains(&id));
    app.receive_reply(
        preview,
        json!({
            "source":"codex","destination":"codex","digest":"checked","text":"","tokens":0,
            "available":1000,"spent":0,"warning":false,"truncated":false,"resume":true,
            "requiresAccess":false,"access":[],"omissions":[],"sections":[]
        }),
    );
    let (send, receipt) = app
        .product
        .pending
        .iter()
        .find_map(|(key, p)| match p {
            crate::application::Pending::Sent {
                method: "conversations.submit",
                params,
                ..
            } => Some((*key, params["clientMessageId"].clone())),
            _ => None,
        })
        .unwrap();
    let immediate = app.outgoing_shown();
    app.receive_reply(send,json!({"thread":thread,"op":{"operationId":receipt,"conversationId":"conv","revision":1,"phase":"confirmed","reasons":[]}}));
    let opened = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|c| matches!(c, Command::Open(..)))
        .count();
    println!(
        "model switch: immediate={immediate}, open requests={opened}, generation delta={}",
        app.generation - generation
    );
    assert!(immediate);
    assert!(!app.outgoing_shown());
    assert_eq!((opened, app.generation), (0, generation));
}

#[test]
fn bash_permission_card_keeps_actions_visible() {
    for (width, dark) in [(1152., false), (392., true)] {
        let (host, mut rx) = existing_picker(true);
        let mut app = host.app.0;
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let detail = format!(
            "检查项目中的文档和脚本，确认当前修改范围。\n\n{}git status --short",
            "git diff --stat -- docs/ scripts/\n".repeat(120)
        );
        app.set_item(serde_json::from_value(json!({
            "id":"permission", "ordinal":999, "requestId":"bash-1","type":"request",
            "title":"Allow Bash?", "detail":detail, "body":{"type":"permission","options":[
                {"id":"allow","label":"Allow once","kind":"allow_once"},
                {"id":"always","label":"Always allow (Claude's suggested rules)","kind":"allow_always"},
                {"id":"deny","label":"Deny","kind":"reject_once"}
            ]}
        })).unwrap());
        let mut d = driver(app, width, 720.);
        let mut answered = d.app.0.timeline.requests["permission"].clone();
        answered.resolution = Some(arco_proto::RequestResolution::Selected {
            option_id: "allow".into(),
        });
        let note = crate::document::resolved_request(&answered);
        assert!(
            note.contains("允许执行 Bash 命令") && note.contains("允许一次"),
            "{note}"
        );
        save(&mut d, &format!("approval-{width}"));
        let label = "允许一次";
        for name in [label, "拒绝", "按建议规则始终允许", "查看全文"] {
            let b = d.node(Role::Button, name).bounds().unwrap();
            assert!(
                b.x0 >= 0. && b.x1 <= width as f64 + 1. && b.y1 < 720.,
                "{name}: {b:?}"
            );
        }
        d.click(Role::Button, "查看全文");
        settle(&mut d);
        assert!(has(&d, Role::Button, "收起"));
        assert!(d.nodes().iter().any(|(_, node)| {
            node.value()
                .is_some_and(|v| v.contains("git status --short"))
        }));
        d.click(Role::Button, "收起");
        settle(&mut d);
        let bounds = d.node(Role::Button, label).bounds().unwrap();
        println!("approval {width}: {bounds:?}");
        d.click(Role::Button, label);
        settle(&mut d);
        let replies = rpcs(&mut rx);
        let answers: Vec<_> = replies
            .iter()
            .filter(|(_, m, _)| *m == "threads.respond")
            .collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].2["requestId"], "bash-1");
        assert_eq!(answers[0].2["resolution"]["optionId"], "allow");
        assert_eq!(d.app.0.drafts[&d.app.0.selected], "  继续上一步  ");
    }
}
