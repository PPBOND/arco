use super::*;
use crate::application::SuggestionsRequest;
#[cfg(windows)]
#[test]
fn exceptional_switch_requires_confirmation_and_preserves_the_body() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["language"] = json!("en");
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let id = app.selected.clone();
    let body = "  Continue here.  ";
    let handoff = request_preview(&mut app, id, body);
    let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 840.);
    for _ in 0..4 {
        driver.frame();
    }
    crate::render_tests::save(&driver.r, "switch-inline");
    assert!(!driver.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    assert!(!driver.nodes().iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|v| v.contains("ACP · Work") || v.contains("Target permissions"))
    }));
    driver.click(Role::Button, "Details");
    driver.frame();
    verify_preview(&driver);
    driver.click(Role::Button, "Less");
    driver.frame();
    assert!(
        !driver
            .nodes()
            .iter()
            .any(|(_, n)| n.label() == Some("Approve and send"))
    );
    driver.click(Role::Button, assets::t("composer.send"));
    assert!(
        !driver
            .app
            .0
            .product
            .pending
            .values()
            .any(|p| matches!(p, crate::application::Pending::Sent { .. }))
    );
    driver.click(Role::Button, "Confirm and send");
    verify_submission(&driver.app.0, body, &handoff);
}

#[cfg(windows)]
#[test]
fn antigravity_default_switch_sends_once_and_preserves_rejected_draft() {
    use crate::application::Pending;
    for case in [
        "new", "resume", "changed", "elevated", "extra", "warning", "unknown", "other",
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let id = app.selected.clone();
        let agent = if case == "other" {
            "claude"
        } else {
            "antigravity"
        };
        let target = serde_json::from_value(json!({
            "agentId":agent, "account":null, "optionId":"model",
            "model":"gemini-4-neon", "label":"Gemini 4 Neon", "version":"fixture"
        }))
        .unwrap();
        let mut route = Selection::new(target, 0, String::new());
        route.notice_shown = true;
        app.product.continuity.routes.insert(id.clone(), route);
        app.drafts.insert(id.clone(), "Continue".into());
        app.send_draft();
        let request = app.product.next;
        let access = match case {
            "resume" => vec!["Source · mode=default", "Target · mode=default"],
            "elevated" => vec!["Target default · mode=bypass (elevated)"],
            "extra" => vec!["Target default · mode=default", "Earlier source · Other"],
            "unknown" => vec!["Target permissions unknown"],
            _ => vec![
                "Source · approval=on-request",
                "Source · sandbox=workspace-write",
                "Target default · mode=default",
            ],
        };
        let destination = if case == "changed" { "Work" } else { "?" };
        let preview = json!({
            "source":"codex · User", "destination":format!("{agent} · {destination}"),
            "digest":"checked", "text":"context", "tokens":4,"available":2000,"spent":0,
            "warning":case == "warning", "truncated":false, "resume":case == "resume",
            "requiresAccess":true, "enrolls":true, "access":access,"omissions":[],"sections":[]
        });
        app.receive_reply(request, preview.clone());
        app.receive_reply(request, preview);
        if matches!(
            case,
            "changed" | "elevated" | "extra" | "warning" | "unknown" | "other"
        ) {
            app.send_draft();
        }
        let sent: Vec<_> = app
            .product
            .pending
            .iter()
            .filter_map(|(key, p)| match p {
                Pending::Sent {
                    method: "conversations.submit",
                    params,
                    ..
                } => {
                    assert_eq!(params["target"]["model"], "gemini-4-neon");
                    assert_eq!(params["content"][0]["text"], "Continue");
                    assert_eq!(params["approval"], "checked");
                    assert_eq!(params["allowAccessChange"], true);
                    assert_eq!(params["handoff"], "context");
                    Some(*key)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            sent.len(),
            usize::from(matches!(case, "new" | "resume")),
            "{case}"
        );
        if let Some(key) = sent.first() {
            app.reject_reply(*key, "rejected".into(), "Fixture rejected".into());
            assert_eq!(
                app.product.continuity.routes[&id].send_error.as_deref(),
                Some("Fixture rejected")
            );
        }
        assert_eq!(app.drafts[&id], "Continue");
    }
}

#[cfg(windows)]
#[test]
fn dario_switch_requires_the_exact_reviewed_permission() {
    let target = serde_json::from_value(json!({
        "agentId":"dario","account":null,"optionId":"model","model":"opus","label":"Opus","version":"fixture"
    })).unwrap();
    let mut route = Selection::new(target, 0, String::new());
    let mut preview: arco_proto::conversation::Preview = serde_json::from_value(json!({
        "source":"codex · User","destination":"dario · ?","digest":"checked",
        "text":"context","tokens":4,"available":2000,"spent":0,"warning":false,
        "truncated":false,"resume":false,"requiresAccess":true,"enrolls":true,
        "access":["Source · approvalPolicy=","Source · mode=default","Source · permissions=","Target inherited · mode=default"],
        "omissions":[],"sections":[]
    })).unwrap();
    assert!(route.can_send_without_review(&preview));
    preview.access[3] = "Target updated · mode=default".into();
    assert!(!route.can_send_without_review(&preview));
    assert!(route.can_confirm_review(&preview));
    preview.access[3] = "Target updated · mode=auto".into();
    assert!(!route.can_confirm_review(&preview));
    for mode in [
        "default",
        "plan",
        "acceptEdits",
        "auto",
        "bypassPermissions",
    ] {
        route.target.permission_mode = Some(mode.into());
        preview.access[3] = format!(
            "Target selected · mode={mode}{}",
            if mode == "bypassPermissions" {
                " (elevated)"
            } else {
                ""
            }
        );
        assert_eq!(
            route.can_send_without_review(&preview),
            matches!(mode, "default" | "plan")
        );
        assert!(route.can_confirm_review(&preview));
        preview.access.push("Target selected · access=other".into());
        assert!(!route.can_confirm_review(&preview));
        preview.access.pop();
        route.target.permission_mode = None;
        assert!(!route.can_confirm_review(&preview));
    }
}

#[cfg(windows)]
#[test]
fn goose_switch_accepts_only_the_reviewed_mode_and_preserves_the_draft() {
    use crate::application::Pending;
    for (label, direct, confirm) in [
        ("Target inherited · mode=approve", true, true),
        ("Target default · mode=approve", true, true),
        ("Target · mode=approve", true, true),
        ("Target updated · mode=approve", false, true),
        ("Target inherited · mode=auto (elevated)", true, true),
        ("Target default · mode=auto (elevated)", false, false),
        ("Target inherited · mode=auto", false, false),
        ("Target default · mode=smart_approve", false, false),
        ("Target permissions unknown", false, false),
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let id = app.selected.clone();
        let target = serde_json::from_value(json!({
            "agentId":"goose", "account":null, "optionId":"model",
            "model":"opus","label":"Claude Opus 5.6","version":"fixture"
        }))
        .unwrap();
        let mut route = Selection::new(target, 0, String::new());
        route.notice_shown = true;
        let preview: arco_proto::conversation::Preview = serde_json::from_value(json!({
            "source":"codex · User","destination":"goose · ?","digest":"checked",
            "text":"context","tokens":4,"available":2000,"spent":0,"warning":false,
            "truncated":false,"resume":false,"requiresAccess":true,"enrolls":true,
            "access":["Source · approvalPolicy=","Source · mode=default","Source · permissions=",label],
            "omissions":[],"sections":[]
        })).unwrap();
        assert_eq!(route.can_send_without_review(&preview), direct, "{label}");
        assert_eq!(route.can_confirm_review(&preview), confirm, "{label}");
        for extra in ["Target updated · access=other", "Earlier source · Other"] {
            let mut changed = preview.clone();
            changed.access.push(extra.into());
            assert!(!route.can_send_without_review(&changed));
            assert!(!route.can_confirm_review(&changed));
        }
        app.product.continuity.routes.insert(id.clone(), route);
        app.drafts.insert(id.clone(), "继续优化".into());
        app.send_draft();
        let request = app.product.next;
        app.receive_reply(request, json!(preview));
        let sends: Vec<_> = app
            .product
            .pending
            .values()
            .filter_map(|item| match item {
                Pending::Sent {
                    method: "conversations.submit",
                    params,
                    ..
                } => Some(params),
                _ => None,
            })
            .collect();
        assert_eq!(sends.len(), usize::from(direct), "{label}");
        if let Some(params) = sends.first() {
            assert_eq!(params["target"]["agentId"], "goose");
            assert_eq!(params["target"]["model"], "opus");
            assert_eq!(params["content"][0]["text"], "继续优化");
        }
    }
}

#[cfg(windows)]
#[test]
fn ordinary_switch_sends_once_only_for_the_original_visible_draft() {
    use crate::application::Pending;
    for case in [
        "normal",
        "inherited",
        "changed-access",
        "edited",
        "reopened",
        "elevated",
        "extra-account",
        "unknown",
        "stale",
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let id = app.selected.clone();
        let target = serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
        let mut route = Selection::new(target, 0, String::new());
        route.notice_shown = case != "stale";
        app.product.continuity.routes.insert(id.clone(), route);
        app.drafts.insert(id.clone(), "Continue".into());
        app.send_draft();
        let request = app.product.next;
        if case == "edited" {
            app.drafts.insert(id.clone(), "Follow up".into());
        }
        if case == "reopened" {
            app.generation += 1;
        }
        let access = match case {
            "elevated" => vec!["Target · permission=bypass (elevated)"],
            "inherited" => vec!["Target inherited · approvalPolicy=never (elevated)"],
            "changed-access" => vec!["Target updated · approvalPolicy=on-request"],
            "unknown" => vec!["Target permissions unknown"],
            "extra-account" => vec![
                "Target inherited · approvalPolicy=never (elevated)",
                "Earlier source · Other",
            ],
            _ => vec!["Target default · mode=default"],
        };
        app.receive_reply(
            request,
            json!({
                "source":"codex · User","destination":"claude · Work","digest":"checked",
                "text":"context", "tokens":4,"available":2000,"spent":0,"warning":false,
                "truncated":false,"resume":false,"requiresAccess":true,"enrolls":true,
                "access":access,"omissions":[],"sections":[]
            }),
        );
        if matches!(
            case,
            "changed-access" | "elevated" | "extra-account" | "unknown"
        ) {
            assert!(
                app.product.continuity.routes[&id].send_error.is_some(),
                "{case}"
            );
            app.send_draft();
            app.send_draft();
        }
        let sent = app
            .product
            .pending
            .values()
            .filter_map(|p| match p {
                Pending::Sent {
                    method: "conversations.submit",
                    params,
                    ..
                } => Some(params),
                _ => None,
            })
            .collect::<Vec<_>>();
        let direct = matches!(case, "normal" | "inherited");
        assert_eq!(sent.len(), usize::from(direct), "{case}");
        if let Some(params) = sent.first() {
            assert_eq!(params["approval"], "checked");
            assert_eq!(params["handoff"], "context");
            assert_eq!(params["approvedSources"], json!([]));
            assert_eq!(params["currentSourceOnly"], true);
        }
        if !direct {
            assert!(!app.outgoing_shown(), "stale preview for {case}");
            assert!(!app.drafts[&id].is_empty());
        }
    }
}

#[cfg(windows)]
fn request_preview(app: &mut Conversation, id: String, body: &str) -> String {
    use crate::application::Pending;
    let target = arco_proto::conversation::Target {
        inference: Default::default(),
        permission_mode: None,
        agent_id: "claude".into(),
        account: Some("Fixture".into()),
        option_id: "model".into(),
        model: "example".into(),
        label: "Example".into(),
        version: "fixture".into(),
    };
    app.drafts.insert(id.clone(), body.into());
    app.product
        .continuity
        .routes
        .insert(id.clone(), Selection::new(target, 0, "@example".into()));
    app.send_draft();
    let preview = app.product.next;
    assert!(matches!(
        app.product.pending.get(&preview),
        Some(Pending::RoutePreview(..))
    ));
    let handoff = format!(
        "{}{}\n\n",
        arco_proto::conversation::HANDOFF_HEADER,
        json!(["Codex", "User", "Reviewed context"])
    );
    assert_eq!(
        arco_proto::conversation::split_handoff(&handoff).unwrap().1,
        ""
    );
    app.receive_reply(
            preview,
            json!({
                "source":"Codex", "destination":"claude · Fixture", "digest":"fixture",
                "text":handoff, "tokens":24, "available":6000, "spent":128,
                "warning":true, "warningAt":12, "windowRemaining":114000, "workReserve":50000, "truncated":false, "resume":true,
                "requiresAccess":true, "enrolls":true, "access":["Target inherited · mode=default"],
                "omissions":[], "sections":[{"source":"Codex","kind":"User","text":"Reviewed context","ordinal":1,"evidence":"fixture"}]
            }),
        );
    handoff
}
#[cfg(windows)]
fn verify_preview<A: cpui::App>(driver: &crate::test_driver::Driver<A>) {
    crate::render_tests::save(&driver.r, "takeover-preview");
    for expected in [
        "24 context tokens",
        "114,000 free",
        "50,000 reserved",
        "warning threshold",
    ] {
        assert!(
            driver.nodes().iter().any(|(_, n)| n
                .label()
                .or(n.value())
                .is_some_and(|v| v.contains(expected))),
            "missing {expected}"
        );
    }
    assert!(!driver.nodes().iter().any(|(_, node)| matches!(
        node.label(),
        Some("Handoff settings" | "Warn at tokens" | "Pause at tokens")
    )));
}
#[cfg(windows)]
fn verify_submission(app: &Conversation, body: &str, handoff: &str) {
    use crate::application::Pending;
    let sent = app
        .product
        .pending
        .values()
        .find_map(|p| match p {
            Pending::Sent {
                method: "conversations.submit",
                params,
                ..
            } => Some(params),
            _ => None,
        })
        .expect("one reviewed submission");
    assert_eq!(sent["content"], json!([{"type":"text","text":body}]));
    assert_eq!(sent["handoff"], handoff);
    for key in ["allowance", "budget", "warning", "modelBudget"] {
        assert!(sent.get(key).is_none());
    }
    assert_eq!(sent["allowAccessChange"], true);
    assert_eq!(sent["allowTransfer"], true);
    assert_eq!(sent["approvedSources"], json!([]));
    assert_eq!(sent["currentSourceOnly"], true);
}
#[test]
#[ignore = "repeated keyboard and layout checks for an unchanged long draft"]
fn perf_mention_context() {
    use std::hint::black_box;
    let prefix = "正文 `src/lib.rs` and more text ".repeat(1024);
    for cached in [false, true, true, false] {
        let mut state = MentionContext::default();
        assert!(state.outside_code(&prefix));
        let start = Instant::now();
        let mut outside = 0;
        for _ in 0..256 {
            let input = black_box(prefix.as_str());
            let allowed = if cached {
                state.outside_code(input)
            } else {
                input.matches('`').count().is_multiple_of(2)
            };
            outside += usize::from(black_box(allowed));
        }
        let ns = start.elapsed().as_nanos();
        assert_eq!(outside, 256);
        println!(
            "MENTION cached={cached} bytes={} checks=256 ns={ns}",
            prefix.len()
        );
    }
}

#[test]
fn mention_context_rechecks_same_length_edits_and_bounds_retained_text() {
    let mut context = MentionContext::default();
    let mut draft = "a".repeat(8192);
    assert!(context.outside_code(&draft));
    assert!(context.outside_code(&draft));
    draft.replace_range(0..1, "`");
    assert!(!context.outside_code(&draft));
    draft.replace_range(1..2, "`");
    assert!(context.outside_code(&draft));
    assert!(!context.outside_code(&format!("`{}", "字".repeat(65536))));
    assert_eq!(context.prefix, draft);
    assert!(matches(r"SRC\文档\Name.RS", "src/文/n.rs"));
    assert!(matches(r"src\Path\A.RS", "p/a.rs"));
}

#[test]
fn triggers_use_utf8_byte_carets_and_match_the_original_command_boundaries() {
    let input = "中文 @src/文件.rs rest";
    let caret = input.find(" rest").unwrap();
    let found = trigger(input, caret).unwrap();
    assert!(!found.command);
    assert_eq!(&input[found.start..found.end], "@src/文件.rs");
    assert!(trigger("mail@host", 9).is_none());
    assert!(trigger("x /help", 7).is_none());
    assert!(trigger("/help args", 10).is_none());
    assert!(trigger("@@", 2).is_none());
    let command = trigger("/rev", 4).unwrap();
    assert!(command.command);
    assert_eq!(command.query, "rev");
    assert!(trigger("中文", 1).is_none());
}
#[test]
fn model_query_removes_only_explicit_utf8_span() {
    let mut text = "  目标 @同名\r\n正文  ".to_owned();
    let caret = text.find('\r').unwrap();
    let t = trigger(&text, caret).unwrap();
    text.replace_range(t.start..t.end, "");
    assert_eq!(text, "  目标 \r\n正文  ");
    for input in ["address@example", "@@same", r"\@same"] {
        assert!(trigger(input, input.len()).is_none());
    }
}

#[test]
fn failed_model_catalogue_releases_literal_mentions() {
    let mut app = Conversation::default();
    app.product.completions.epoch = 4;
    app.product.completions.epoch_models = Some(4);
    app.product.pending.insert(
        12,
        crate::application::Pending::Suggestions(SuggestionsRequest::Models(4)),
    );
    app.reject_reply(12, "internal".into(), "offline".into());
    assert!(
        app.product
            .completions
            .models
            .as_ref()
            .is_some_and(Vec::is_empty)
    );
}
#[test]
fn stale_model_catalogue_cannot_change_new_owner() {
    let mut app = Conversation::default();
    app.product.completions.epoch = 12;
    app.product.pending.insert(
        7,
        crate::application::Pending::Suggestions(SuggestionsRequest::Models(11)),
    );
    app.receive_reply(7, json!([]));
    assert!(app.product.completions.models.is_none());
}

#[test]
fn old_file_queries_and_new_conversation_targets_reject_late_receipts() {
    let mut app = Conversation::default();
    app.generation = 7;
    app.product.agent = "a".into();
    app.product.cwd = "C:/work".into();
    app.product.completions.owner = Some(app.completion_owner());
    app.product.completions.epoch = 2;
    app.product.completions.request = 4;
    app.completion_reply(2, 3, true, Ok(json!({"paths":["old.rs"]})));
    assert!(app.product.completions.files.is_empty());
    app.completion_reply(2, 4, true, Ok(json!({"paths":["current.rs"]})));
    assert_eq!(app.product.completions.files, ["current.rs"]);
    app.product.cwd = "C:/other".into();
    app.completion_reply(2, 4, true, Ok(json!({"paths":["wrong.rs"]})));
    assert_eq!(app.product.completions.files, ["current.rs"]);
    assert!(matches("src/文件.rs", "s文件"));
    assert!(!matches("src/old.rs", "new"));
}
