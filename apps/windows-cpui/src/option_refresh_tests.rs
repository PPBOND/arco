use super::*;
use crate::Timeline;
use arco_proto::{ConfigCategory, ConfigChoice, Item, ItemKind};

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
        kind: ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: "Retain this exact history and draft".into(),
            }],
        },
    });
    app.drafts
        .insert(app.selected.clone(), "Unsent 中文 draft".into());
    app.bookmarks.insert(app.selected.clone(), (9, 0, 12.5));
    app.restore = Some((9, 0, 12.5));
    app.pinned = Some(((9, 0, 12.5), 2));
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
        assert_eq!(app.restore, Some((9, 0, 12.5)));
        assert_eq!(app.pinned, Some(((9, 0, 12.5), 2)));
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
