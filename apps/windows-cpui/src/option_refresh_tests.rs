use super::*;
use crate::Timeline;
use arco_proto::{ConfigCategory, ConfigChoice, Item, ItemKind, ThreadEvent};

fn fixture() -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.selected = "codex:option-owner".into();
    app.product.thread.as_mut().unwrap().id = app.selected.clone();
    app.product.connected = true;
    app.opening = false;
    app.generation = 17;
    app.seq = 41;
    app.snapshot_seq = 37;
    app.history_before = Some(9);
    app.has_more = true;
    app.timeline = Timeline::default();
    app.timeline.set(Item {
        id: "retained-message".into(),
        ordinal: 9,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![ContentBlock::Text {
            text: "Retain this exact history and draft".into(),
        }]),
    });
    app.drafts
        .insert(app.selected.clone(), "Unsent 中文 draft".into());
    app.bookmarks.insert(
        app.selected.clone(),
        crate::reading::Place::item(9, 0, 12.5),
    );
    app.restore = Some(crate::reading::Place::item(9, 0, 12.5));
    app.product.options = vec![ConfigOption {
        id: "serviceTier".into(),
        name: "Speed".into(),
        description: None,
        category: ConfigCategory::Other,
        current_value: "default".into(),
        choices: ["default", "ultrafast"]
            .into_iter()
            .map(|value| ConfigChoice {
                value: value.into(),
                name: value.into(),
                description: None,
                group: None,
                danger: false,
            })
            .collect(),
    }];
    app
}

#[test]
fn accepting_or_rejecting_an_option_keeps_prepared_messages_sequence_cursor_and_draft() {
    for accepted in [false, true] {
        let mut app = fixture();
        let original = app.product.options.clone();
        let row = app.timeline.rows.front().unwrap().clone();
        app.change_option("serviceTier", "ultrafast");
        assert_eq!(
            app.product.options[0].current_value, "ultrafast",
            "the choice shows while the agent is asked"
        );
        let request = app.product.next;
        if accepted {
            let mut options = original.clone();
            options[0].current_value = "ultrafast".into();
            app.receive_reply(request, json!({"options":options}));
            assert_eq!(app.product.options[0].current_value, "ultrafast");
        } else {
            app.reject_reply(
                request,
                "invalid_params".into(),
                "Unsupported Codex option serviceTier=ultrafast".into(),
            );
            assert_eq!(app.product.options, original);
            assert!(app.status.contains("serviceTier=ultrafast"));
        }
        assert!(!app.opening && !app.loading);
        assert_eq!(app.generation, 17);
        assert_eq!(
            (app.seq, app.snapshot_seq, app.history_before, app.has_more),
            (41, 37, Some(9), true)
        );
        assert_eq!(app.timeline.rows.len(), 1);
        assert_eq!(
            (app.timeline.rows[0].ordinal, app.timeline.rows[0].part),
            (row.ordinal, row.part)
        );
        assert!(
            matches!(&app.timeline.rows[0].block, crate::document::Block::User(text) if text == "Retain this exact history and draft")
        );
        assert_eq!(app.drafts[&app.selected], "Unsent 中文 draft");
        assert_eq!(app.restore, Some(crate::reading::Place::item(9, 0, 12.5)));
        assert!(
            !app.product
                .option_edits
                .contains_key(&(app.selected.clone(), "serviceTier".into()))
        );
    }
}

#[test]
fn late_and_superseded_option_failures_do_not_replace_another_generation_or_newer_pending_choice() {
    for scenario in 0..3 {
        let mut app = fixture();
        app.change_option("serviceTier", "ultrafast");
        let old = app.product.next;
        if scenario == 0 {
            app.selected = "codex:other".into();
        }
        if scenario == 1 {
            app.generation += 1;
        }
        if scenario == 2 {
            app.change_option("serviceTier", "default");
        }
        let generation = app.generation;
        app.status = "Current view status".into();
        app.reject_reply(
            old,
            "invalid_params".into(),
            "Late old option failure".into(),
        );
        assert_eq!(app.status, "Current view status");
        assert_eq!(app.generation, generation);
        assert!(!app.opening);
        assert_eq!(app.timeline.rows.len(), 1);
        if scenario == 2 {
            assert_eq!(
                app.product
                    .option_edits
                    .get(&(app.selected.clone(), "serviceTier".into())),
                Some(&app.product.next)
            );
        }
    }
}

#[test]
fn malformed_option_receipts_report_errors_only_to_the_current_thread_generation() {
    for scenario in 0..3 {
        let mut app = fixture();
        app.change_option("serviceTier", "ultrafast");
        let request = app.product.next;
        if scenario == 0 {
            app.selected = "codex:other".into();
        } else if scenario == 1 {
            app.generation += 1;
        }
        app.status = "Current view status".into();
        let generation = app.generation;
        app.receive_reply(request, json!({"options":"Malformed native options"}));
        if scenario < 2 {
            assert_eq!(app.status, "Current view status");
        } else {
            assert!(app.status.contains("invalid type"));
        }
        assert_eq!(app.generation, generation);
        assert_eq!(app.timeline.rows.len(), 1);
        assert!(!app.opening && !app.loading);
        assert!(app.product.option_edits.is_empty());
    }
}

fn with_effort(effort: &str, tier: &str) -> Vec<ConfigOption> {
    let choices = |values: &[&str]| {
        let values = values.iter();
        values
            .map(|value| json!({"value":value,"name":value}))
            .collect::<Vec<_>>()
    };
    serde_json::from_value(json!([
        {"id":"effort","name":"Reasoning effort","category":"thought_level","currentValue":effort,
            "choices":choices(&["medium", "high", "ultra"])},
        {"id":"serviceTier","name":"Speed","category":"other","currentValue":tier,
            "choices":choices(&["default", "priority"])}
    ]))
    .unwrap()
}

fn shown(app: &Conversation, id: &str) -> String {
    let mut options = app.product.options.iter();
    let option = options.find(|option| option.id == id).unwrap();
    option.current_value.clone()
}

#[test]
fn rejected_clicks_restore_the_last_confirmed_effort_in_either_reply_order() {
    for newest_first in [true, false] {
        let mut app = fixture();
        app.product
            .replace_options(with_effort("medium", "default"));
        app.change_option("effort", "high");
        let high = app.product.next;
        app.change_option("effort", "ultra");
        let ultra = app.product.next;
        let order = if newest_first {
            [ultra, high]
        } else {
            [high, ultra]
        };
        for id in order {
            app.reject_reply(id, "busy".into(), "Refused".into());
        }
        assert_eq!(shown(&app, "effort"), "medium");
    }
}

#[test]
fn reopening_a_thread_does_not_reapply_an_unconfirmed_option() {
    let mut app = fixture();
    let confirmed = app.product.options.clone();
    app.change_option("serviceTier", "ultrafast");
    let request = app.product.next;
    app.reopen();
    app.report_options(confirmed);
    app.reject_reply(request, "busy".into(), "Refused".into());
    assert_eq!(shown(&app, "serviceTier"), "default");
}

#[test]
fn a_click_outlives_reports_that_are_older_and_yields_to_newer_ones() {
    // What the conversation reports before it answers the click, whether it takes the choice, and
    // what the message box shows in the end.
    for (reports, taken, end) in [
        (vec!["high"], true, "ultra"),
        (vec!["high"], false, "high"),
        (vec!["high", "ultra", "medium"], true, "medium"),
    ] {
        let mut app = fixture();
        app.product
            .replace_options(with_effort("medium", "default"));
        app.change_option("effort", "ultra");
        let request = app.product.next;
        for report in &reports {
            let options = with_effort(report, "priority");
            app.event(app.seq + 1, ThreadEvent::Options { options });
            // The other options follow the report at once.
            assert_eq!(shown(&app, "serviceTier"), "priority");
            let kept = if *report == "medium" {
                "medium"
            } else {
                "ultra"
            };
            assert_eq!(shown(&app, "effort"), kept, "after the report of {report}");
        }
        if taken {
            let options = with_effort("ultra", "priority");
            app.receive_reply(request, json!({"options":options}));
        } else {
            app.reject_reply(request, "busy".into(), "Refused".into());
            assert_eq!(app.status, "Refused");
        }
        assert_eq!(shown(&app, "effort"), end, "{reports:?}");
        assert_eq!(shown(&app, "serviceTier"), "priority");
        assert!(app.product.option_edits.is_empty());
    }
}

#[test]
fn a_catalogue_does_not_replace_what_the_conversation_reported() {
    let mut app = fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product
        .replace_options(with_effort("ultra", "priority"));
    app.load_options(true);
    let asked = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|command| match command {
            crate::backend::Command::Rpc(_, "agents.options", params) => Some(params),
            _ => None,
        })
        .unwrap();
    assert_eq!(asked["threadId"], "codex:option-owner");
    // An older host names what a new conversation would start with.
    let answer = |options| json!({"options":options,"commands":[],"needsSession":false});
    app.receive_reply(app.product.next, answer(with_effort("medium", "default")));
    assert_eq!(shown(&app, "effort"), "ultra");
    assert_eq!(shown(&app, "serviceTier"), "priority");

    // Without a report of its own, the answer for this conversation shows.
    app.product.replace_options(Vec::new());
    app.load_options(false);
    app.receive_reply(app.product.next, answer(with_effort("high", "default")));
    assert_eq!(shown(&app, "effort"), "high");
}
