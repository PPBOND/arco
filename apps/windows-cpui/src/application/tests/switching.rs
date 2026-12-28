//! Whoever picks another model presses Send once. The message goes out once, or stays with a reason.
use super::*;
use crate::completions::Selection;
use arco_proto::ConfigOption;

const AGENT: &str = "codex-0123456789abcdef";

fn target() -> Value {
    json!({"agentId": AGENT, "account": "Work", "optionId": "model", "model": "astra",
        "label": "Astra", "version": "fixture"})
}

/// A conversation with a message in the editor and another account selected.
fn ready_to_switch() -> (Conversation, String) {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["language"] = json!("en");
    let (backend, _commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let id = app.selected.clone();
    let selection = Selection::new(serde_json::from_value(target()).unwrap());
    app.product.continuity.routes.insert(id.clone(), selection);
    app.drafts.insert(id.clone(), "  Go on  ".into());
    (app, id)
}

fn sent_once() -> (Conversation, String) {
    let (mut app, id) = ready_to_switch();
    app.send_draft();
    (app, id)
}

fn prepared(access: &[&str]) -> Value {
    json!({"source": "codex · Home", "destination": format!("{AGENT} · Work"), "digest": "checked",
        "text": "history", "tokens": 4, "available": 2000, "spent": 0, "warning": false,
        "truncated": false, "resume": false, "requiresAccess": true, "enrolls": true,
        "accessChecked": true, "access": access, "omissions": [], "sections": []})
}

/// What waits for an answer: previews and requests to send.
fn waits(app: &Conversation, method: &str) -> Vec<(u64, Value)> {
    let pending = app.product.pending.iter();
    let waits = pending.filter_map(|(id, pending)| match pending {
        Pending::Sent {
            method: "conversations.submit",
            params,
            ..
        } if method == "submit" => Some((*id, (**params).clone())),
        Pending::RoutePreview(thread, receipt, PreviewStep::Preview) if method == "preview" => {
            let params = app.product.continuity.routes[thread]
                .sending
                .as_ref()?
                .preview
                .as_ref()?;
            assert_eq!(params["clientMessageId"], *receipt);
            Some((*id, (**params).clone()))
        }
        _ => None,
    });
    waits.collect()
}

fn only(app: &Conversation, method: &str) -> (u64, Value) {
    let mut waits = waits(app, method);
    assert_eq!(waits.len(), 1, "{method}");
    waits.remove(0)
}

/// These used to ask first, or refused altogether.
#[test]
fn one_press_of_send_is_enough_for_every_switch() {
    let elevated = "Target inherited · permissions=:danger-full-access (elevated)";
    for (case, labels) in [
        ("inherited", vec!["Target inherited · mode=default"]),
        ("elevated", vec![elevated]),
        (
            "changed access",
            vec!["Target updated · approvalPolicy=on-request"],
        ),
        ("unknown", vec!["Target permissions unknown"]),
        (
            "other account",
            vec![elevated, "Earlier source · claude · Work"],
        ),
        ("warning", vec!["Target inherited · mode=default"]),
        ("dario", vec!["Target inherited · mode=acceptEdits"]),
        (
            "dario bypass",
            vec!["Target inherited · mode=bypassPermissions (elevated)"],
        ),
        ("goose", vec!["Target inherited · mode=chat"]),
        (
            "goose auto",
            vec!["Target inherited · mode=auto (elevated)"],
        ),
    ] {
        let (mut app, id) = sent_once();
        let (request, asked) = only(&app, "preview");
        assert_eq!(asked["carryAccess"], true);
        assert!(
            asked.get("currentSourceOnly").is_none(),
            "earlier agents count too"
        );
        assert!(app.outgoing_shown(), "{case}");
        let mut reply = prepared(&labels);
        reply["warning"] = json!(case == "warning");
        app.receive_reply(request, reply.clone());
        // Neither a second answer nor a second press sends it again.
        app.receive_reply(request, reply);
        app.send_draft();
        let (_, params) = only(&app, "submit");
        assert!(waits(&app, "preview").is_empty(), "{case}");
        assert_eq!(
            params["content"],
            json!([{"type": "text", "text": "  Go on  "}])
        );
        assert_eq!(params["target"]["agentId"], AGENT);
        assert_eq!(params["approval"], "checked");
        assert_eq!(params["allowAccessChange"], true);
        assert_eq!(params["allowTransfer"], true);
        assert_eq!(params["handoff"], "history");
        let earlier: Vec<_> = labels
            .iter()
            .filter(|label| label.starts_with("Earlier"))
            .collect();
        assert_eq!(params["approvedSources"], json!(earlier), "{case}");
        assert!(!app.drafts.contains_key(&id), "{case}");
        for policy in ["budget", "warning", "modelBudget", "allowance"] {
            assert!(params.get(policy).is_none());
        }
    }
}

#[test]
fn a_switch_shares_its_picture_through_preview_submit_and_retry() {
    use crate::backend::{Backend, Command};
    let (mut app, thread) = ready_to_switch();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product
        .agents
        .push(crate::application::tests::agent(AGENT));
    let image = |data: &str| arco_proto::ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(data.into()),
        uri: None,
    };
    app.product
        .composer
        .attachments
        .insert(thread.clone(), vec![image("AA==")]);
    app.send_draft();
    let Command::Submission(id, "conversations.preview", body) = commands.try_recv().unwrap()
    else {
        panic!()
    };
    let sending = app.product.continuity.routes[&thread]
        .sending
        .as_ref()
        .unwrap();
    assert!(Arc::ptr_eq(&body, sending.preview.as_ref().unwrap()));
    assert!(Arc::ptr_eq(
        &body,
        &app.product.composer.outgoing[&thread].params
    ));
    let data = |params: &Value| params["content"][1]["data"].as_str().unwrap().as_ptr();
    let original = data(&body);
    let preview_id = body["clientMessageId"].clone();
    drop(body);
    app.receive_reply(id, prepared(&[]));
    let Command::Submission(id, "conversations.submit", body) = commands.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(original, data(&body));
    assert_ne!(preview_id, body["clientMessageId"]);
    drop(body);
    app.reject_reply(
        id,
        "busy".into(),
        "Review refreshed context before sending".into(),
    );
    let Command::Submission(id, "conversations.preview", retry) = commands.try_recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(original, data(&retry));
    assert_ne!(preview_id, retry["clientMessageId"]);
    assert!(retry.get("handoff").is_none() && retry.get("approval").is_none());
    app.product
        .composer
        .attachments
        .insert(thread.clone(), vec![image("AQ==")]);
    app.receive_reply(id, prepared(&[]));
    assert!(commands.try_recv().is_err());
    assert_eq!(app.drafts[&thread], "  Go on  ");
    assert_eq!(app.product.composer.attachments[&thread], [image("AQ==")]);
}

#[test]
fn a_switch_shares_its_history_with_the_backend() {
    let (mut app, _) = sent_once();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    let Pending::Sent { params, .. } = &app.product.pending[&app.product.next] else {
        panic!("missing submission");
    };
    let mut sent = std::iter::from_fn(|| commands.try_recv().ok());
    assert!(sent.any(|command| matches!(command,
        crate::backend::Command::Submission(_, "conversations.submit", body)
            if Arc::ptr_eq(params, &body) && body["handoff"] == "history"
    )));
}

/// An older core starts the other agent with whatever its preview says.
#[test]
fn an_older_core_is_not_trusted_with_wider_access() {
    let full = "Source · permissions=:danger-full-access (elevated)";
    let never = "Source · approvalPolicy=never (elevated)";
    for (labels, refused) in [
        (
            vec![
                "Source · mode=default",
                "Target updated · mode=bypass (elevated)",
            ],
            Some("mode=bypass"),
        ),
        // The questions were off, but not the sandbox.
        (
            vec![
                never,
                "Source · permissions=dev",
                "Target updated · permissions=:danger-full-access (elevated)",
            ],
            Some("permissions=:danger-full-access"),
        ),
        (
            vec![
                full,
                never,
                "Target inherited · permissions=:danger-full-access (elevated)",
            ],
            None,
        ),
        (
            vec![
                "Source · mode=turbo (elevated)",
                "Target inherited · approvalPolicy=never (elevated)",
            ],
            None,
        ),
        (vec!["Target updated · approvalPolicy=on-request"], None),
        (vec!["Target permissions unknown"], None),
    ] {
        let (mut app, id) = sent_once();
        let mut reply = prepared(&labels);
        reply.as_object_mut().unwrap().remove("accessChecked");
        app.receive_reply(only(&app, "preview").0, reply);
        assert_eq!(
            waits(&app, "submit").len(),
            usize::from(refused.is_none()),
            "{labels:?}"
        );
        if let Some(refused) = refused {
            let error = app.product.continuity.routes[&id]
                .send_error
                .clone()
                .unwrap();
            assert!(error.contains(refused), "{error}");
            assert_eq!(app.drafts[&id], "  Go on  ");
            assert!(app.product.pending.is_empty());
        }
    }
}

#[test]
fn reasons_of_the_core_itself_are_tried_again_three_times() {
    let changed = "Review refreshed context before sending";
    for reason in [
        changed,
        "Conversation changed or still has pending work. Review before sending.",
        "Target permissions changed. Review them again.",
    ] {
        let (mut app, id) = sent_once();
        let mut receipts = std::collections::HashSet::new();
        for turn in 0..4 {
            let (request, asked) = only(&app, "preview");
            assert_eq!(asked["content"][0]["text"], "  Go on  ");
            assert!(asked.get("approval").is_none() && asked.get("handoff").is_none());
            app.receive_reply(request, prepared(&[]));
            let (request, params) = only(&app, "submit");
            assert!(
                receipts.insert(params["clientMessageId"].to_string()),
                "{turn}"
            );
            app.reject_reply(request, "busy".into(), reason.into());
        }
        assert!(app.product.pending.is_empty());
        let selection = &app.product.continuity.routes[&id];
        assert_eq!(selection.send_error.as_deref(), Some(reason));
        assert_eq!(app.drafts[&id], "  Go on  ");
        // The next press begins anew.
        app.send_draft();
        only(&app, "preview");
    }
    // A preview can fail for the same reasons.
    let (mut app, _) = sent_once();
    app.reject_reply(only(&app, "preview").0, "busy".into(), changed.into());
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    only(&app, "submit");
}

#[test]
fn what_may_have_arrived_or_is_not_allowed_is_not_tried_again() {
    let wider = format!("{TARGET_ACCESS_WIDER}Sandbox profile: Full access");
    for (code, reason) in [
        (
            "delivery_unknown",
            "Review refreshed context before sending",
        ),
        ("busy", "Token budget paused this send"),
        ("busy", "Model budget paused this send"),
        ("bad_request", "Target unavailable"),
        ("bad_request", &wider),
    ] {
        let (mut app, id) = sent_once();
        app.receive_reply(only(&app, "preview").0, prepared(&[]));
        app.reject_reply(only(&app, "submit").0, code.into(), reason.into());
        assert!(app.product.pending.is_empty(), "{reason}");
        let unknown = code == "delivery_unknown";
        assert_eq!(app.product.recovery.contains_key(&id), unknown);
        let selection = &app.product.continuity.routes[&id];
        assert_eq!(selection.send_error.as_deref(), Some(reason));
        assert_eq!(app.drafts[&id], "  Go on  ");
        if !unknown {
            assert!(reason_zh(reason).is_some(), "{reason}");
        }
    }
}

/// An update of the agent makes the list of models outdated.
#[test]
fn an_outdated_list_of_models_is_read_again() {
    let effort = json!({"id": "effort", "name": "Effort", "category": "thought_level",
        "currentValue": "low", "choices": [{"value": "low", "name": "Low"}]});
    for (account, found) in [("Work", true), ("Someone else", false)] {
        let (mut app, id) = ready_to_switch();
        let selection = app.product.continuity.routes.get_mut(&id).unwrap();
        selection
            .target
            .inference
            .insert("effort".into(), "ultra".into());
        app.send_draft();
        let request = only(&app, "preview").0;
        app.reject_reply(
            request,
            "bad_request".into(),
            "Refresh the model catalogue".into(),
        );
        app.receive_reply(app.product.next, json!({"options": []}));
        let mut row = target();
        row["version"] = json!("new");
        row["account"] = json!(account);
        row["settings"] = json!([effort]);
        app.receive_reply(app.product.next, json!([row]));
        if found {
            let (_, asked) = only(&app, "preview");
            assert_eq!(asked["target"]["version"], "new");
            assert!(
                asked["target"].get("inference").is_none(),
                "it has no such effort now"
            );
            assert_eq!(asked["content"][0]["text"], "  Go on  ");
        } else {
            assert!(app.product.pending.is_empty());
            assert!(app.product.continuity.routes[&id].send_error.is_some());
            assert_eq!(app.drafts[&id], "  Go on  ");
        }
    }
}

#[test]
fn only_the_message_that_was_sent_goes_out() {
    let (mut app, id) = sent_once();
    app.drafts.insert(id.clone(), "Something else".into());
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    assert!(app.product.pending.is_empty());
    assert_eq!(app.drafts[&id], "Something else");
    assert!(!app.outgoing_shown());
    // The user can look at another conversation while the last turn of this one ends.
    let (mut app, id) = sent_once();
    app.selected = "codex:elsewhere".into();
    app.generation += 1;
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    assert_eq!(only(&app, "submit").1["threadId"], json!(id));
    assert_eq!(app.selected, "codex:elsewhere");
}

#[test]
fn without_room_for_the_history_the_message_goes_alone() {
    let (mut app, _) = sent_once();
    let mut reply = prepared(&[]);
    reply["available"] = json!(1);
    app.receive_reply(only(&app, "preview").0, reply);
    let (_, params) = only(&app, "submit");
    assert_eq!(params["handoff"], "");
    assert_eq!(params["allowTransfer"], false);
}

#[test]
fn a_cancelled_switch_leaves_the_message_and_the_old_model() {
    for reason in [
        "Takeover cancelled",
        "Conversation changed or still has pending work.",
    ] {
        let (mut app, id) = sent_once();
        let selection = app.product.continuity.routes.get_mut(&id).unwrap();
        selection.sending.as_mut().unwrap().cancelled = true;
        app.reject_reply(only(&app, "preview").0, "busy".into(), reason.into());
        assert!(!app.product.continuity.routes.contains_key(&id));
        assert_eq!(app.drafts[&id], "  Go on  ");
        assert!(app.product.pending.is_empty());
    }
    // The answer can cross with it.
    let (mut app, id) = sent_once();
    let selection = app.product.continuity.routes.get_mut(&id).unwrap();
    selection.sending.as_mut().unwrap().cancelled = true;
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    assert!(waits(&app, "submit").is_empty());
    assert_eq!(app.drafts[&id], "  Go on  ");
    assert!(!app.product.continuity.routes.contains_key(&id));
    app.send_draft();
    assert!(matches!(
        app.product.pending[&app.product.next],
        Pending::Sent {
            method: "threads.send",
            ..
        }
    ));

    // Once submitted, cancellation alone cannot rule out delivery.
    let (mut app, id) = sent_once();
    app.receive_reply(only(&app, "preview").0, prepared(&[]));
    let selection = app.product.continuity.routes.get_mut(&id).unwrap();
    selection.sending.as_mut().unwrap().cancelled = true;
    app.reject_reply(
        only(&app, "submit").0,
        "delivery_unknown".into(),
        "Offline".into(),
    );
    assert!(app.product.recovery.contains_key(&id));
    assert!(app.product.continuity.routes.contains_key(&id));
    assert_eq!(app.drafts[&id], "  Go on  ");
}

/// What the model control shows is what the message is sent with.
#[test]
fn effort_and_speed_go_along_where_the_other_model_has_them() {
    let option = |id: &str, category: &str, current: &str, choices: &[&str]| {
        let choices: Vec<_> = choices
            .iter()
            .map(|v| json!({"value": v, "name": v}))
            .collect();
        json!({"id": id, "name": id, "category": category, "currentValue": current, "choices": choices})
    };
    let own = |effort: &str| -> Vec<ConfigOption> {
        serde_json::from_value(json!([
            option("effort", "thought_level", effort, &[effort]),
            option("serviceTier", "other", "fast", &["default", "fast"]),
        ]))
        .unwrap()
    };
    let mut row = target();
    row["settings"] = json!([
        option(
            "effort",
            "thought_level",
            "medium",
            &["low", "medium", "high"]
        ),
        option("serviceTier", "other", "default", &["default", "fast"]),
        option("ultracode", "other", "false", &["false", "true"]),
    ]);
    let rows: Vec<ModelTarget> = serde_json::from_value(json!([row])).unwrap();
    for (from, chosen, expected) in [
        ("high", None, "high"),
        ("ultra", None, "medium"),
        ("high", Some("low"), "low"),
    ] {
        let mut target = rows[0].target.clone();
        let chosen = chosen.map(|value: &str| ("effort".to_owned(), value.to_owned()));
        target.inference.extend(chosen);
        crate::chat::carry_settings(&mut target, &rows, &own(from));
        assert_eq!(target.inference["effort"], expected);
        assert_eq!(target.inference["serviceTier"], "fast");
        assert_eq!(target.inference["ultracode"], "false");
    }
}
