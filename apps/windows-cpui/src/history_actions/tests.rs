use super::*;
fn item(n: u64, turn: &str, kind: ItemKind) -> Item {
    Item {
        id: format!("item-{n}"),
        ordinal: n,
        ts: Some(1000),
        turn_id: Some(turn.into()),
        kind,
    }
}
fn user(n: u64, turn: &str) -> Item {
    item(
        n,
        turn,
        ItemKind::user(vec![ContentBlock::Text {
            text: format!("prompt {n}"),
        }]),
    )
}
fn answer(n: u64, turn: &str) -> Item {
    item(
        n,
        turn,
        ItemKind::AgentMessage {
            text: format!("answer {n}"),
            streaming: false,
        },
    )
}
fn unread(n: u64, turn: &str) -> Item {
    item(
        n,
        turn,
        ItemKind::Notice {
            level: arco_proto::NoticeLevel::Warning,
            text: "Returned to the queue".into(),
            detail: None,
        },
    )
}

#[test]
fn a_steer_returned_to_the_queue_leaves_no_user_actions_or_echo() {
    let mut timeline = crate::timeline::Timeline::default();
    for item in [user(1, "a"), answer(2, "a"), user(3, "a")] {
        timeline.set(item);
    }
    assert_eq!(timeline.echo_of(Some(1), |_| true), Some(3));
    timeline.set_live(unread(3, "a"));
    assert_eq!(timeline.echo_of(Some(1), |_| true), None);
    let index = &timeline.actions;
    assert_eq!(index.users.last_key_value().unwrap().1.id, "item-1");
    assert_eq!(index.turns["a"].len(), 1);
    assert!(index.closing(2));
    assert_eq!(index.answer(2, &timeline.projection), "answer 2");

    timeline.set_live(unread(1, "a"));
    assert!(timeline.actions.turns.is_empty());
    assert!(timeline.actions.openers.is_empty());
}

#[test]
fn native_child_work_without_an_end_does_not_offer_to_continue() {
    let mut app = crate::render_tests::conversation_fixture();
    app.snapshot_ready = true;
    app.opening = false;
    let thread = app.product.thread.as_mut().unwrap();
    thread.live = false;
    thread.status = arco_proto::ThreadStatus::Idle;
    thread.parent = None;
    app.selected = thread.id.clone();
    app.timeline = Default::default();
    app.timeline.set(answer(1, "turn"));
    let tool = serde_json::from_value(json!({"callId":"cmd","kind":"execute","title":"fixture",
        "status":"completed","content":[],"locations":[],"childThreadIds":[]}))
    .unwrap();
    app.timeline.set(item(2, "turn", ItemKind::ToolCall(tool)));
    assert_eq!(app.incomplete_reason(), Some(Incomplete::Unknown));
    app.product.thread.as_mut().unwrap().parent = Some(arco_proto::ThreadParent {
        thread_id: "parent".into(),
        call_id: None,
        confidence: arco_proto::LinkConfidence::Exact,
        delegated: false,
    });
    assert_eq!(app.incomplete_reason(), None);
    app.product
        .thread
        .as_mut()
        .unwrap()
        .parent
        .as_mut()
        .unwrap()
        .thread_id = "workflow:step".into();
    assert_eq!(app.incomplete_reason(), Some(Incomplete::Unknown));
    app.product
        .thread
        .as_mut()
        .unwrap()
        .parent
        .as_mut()
        .unwrap()
        .thread_id = "parent".into();
    app.timeline.set(item(
        3,
        "turn",
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::Error,
            duration_ms: None,
            usage: None,
        },
    ));
    assert_eq!(app.incomplete_reason(), Some(Incomplete::Failed));
}

#[test]
fn only_the_latest_turn_without_a_final_answer_can_be_continued() {
    use arco_proto::StopReason;
    let mut index = Index::default();
    index.set(&user(1, "a"));
    index.set(&answer(2, "a"));
    let end = |n, stop_reason| {
        item(
            n,
            "a",
            ItemKind::TurnEnd {
                stop_reason,
                duration_ms: None,
                usage: None,
            },
        )
    };
    index.set(&end(4, StopReason::EndTurn));
    assert_eq!(index.incomplete(Some(3), true), Some(Incomplete::NoAnswer));
    assert_eq!(index.incomplete(None, true), None);
    index.set(&end(4, StopReason::Cancelled));
    assert_eq!(index.incomplete(None, true), Some(Incomplete::Interrupted));
    index.set(&end(4, StopReason::Error));
    assert_eq!(index.incomplete(None, true), Some(Incomplete::Failed));
    index.set(&user(5, "b"));
    assert_eq!(index.incomplete(None, false), None);
    assert_eq!(index.incomplete(Some(6), false), Some(Incomplete::Unknown));
    assert_eq!(index.incomplete(Some(6), true), None);
    let mut closed = item(
        7,
        "b",
        ItemKind::Notice {
            level: arco_proto::NoticeLevel::Error,
            text: "closed".into(),
            detail: None,
        },
    );
    closed.id = "arco:disconnect:42".into();
    index.set(&closed);
    assert_eq!(
        index.incomplete(Some(6), false),
        Some(Incomplete::Disconnected)
    );
    index.set(&answer(8, "b"));
    assert_eq!(index.incomplete(Some(6), false), None);
}

#[test]
fn a_final_being_revealed_or_prepared_does_not_offer_to_continue() {
    let mut app = crate::render_tests::conversation_fixture();
    app.snapshot_ready = true;
    app.product.thread.as_mut().unwrap().live = true;
    app.timeline = Default::default();
    app.timeline.paced = true;
    app.timeline.set(user(1, "a"));
    app.timeline.set_live(item(
        2,
        "a",
        ItemKind::AgentMessage {
            text: String::new(),
            streaming: true,
        },
    ));
    let text = "answer ".repeat(600);
    app.timeline.receive("item-2", &text);
    let reply = item(
        2,
        "a",
        ItemKind::AgentMessage {
            text,
            streaming: false,
        },
    );
    app.timeline.set_live(reply.clone());
    app.timeline.set_live(item(
        3,
        "a",
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            duration_ms: None,
            usage: None,
        },
    ));
    assert!(!app.timeline.has_pending_final());
    assert_eq!(app.incomplete_reason(), None);
    app.timeline.settle();
    assert!(app.timeline.has_pending_final());
    app.product.thread.as_mut().unwrap().live = false;
    assert_eq!(app.incomplete_reason(), None);
    let prepared = crate::timeline::prepare_history(&reply);
    app.timeline.set_history(reply, prepared);
    assert_eq!(app.incomplete_reason(), None);
    app.timeline.set(unread(2, "a"));
    assert_eq!(app.incomplete_reason(), Some(Incomplete::NoAnswer));
}

#[test]
fn only_turn_openers_are_editable_and_partial_oldest_turn_is_excluded() {
    let mut index = Index::default();
    let first = user(2, "a");
    let steer = user(4, "a");
    index.set(&answer(1, "a"));
    index.set(&steer);
    index.set(&first);
    index.set(&user(7, "b"));
    assert!(index.editable(&first, false));
    assert!(!index.editable(&steer, false));
    assert!(!index.editable(&first, true));
    assert!(index.editable(&user(7, "b"), true));
    index.set(&user(0, "earlier"));
    assert!(index.editable(&first, true));
    assert_eq!(index.openers.iter().copied().collect::<Vec<_>>(), [0, 2, 7]);

    index.retain_from(4, Some("a".into()));
    assert!(!index.turns.contains_key("earlier"));
    assert_eq!(index.openers.iter().copied().collect::<Vec<_>>(), [4, 7]);
    assert!(!index.editable(&steer, true));
    index.set(&first);
    assert_eq!(index.openers.iter().copied().collect::<Vec<_>>(), [2, 7]);
}
#[test]
fn answer_copy_spans_steering_and_stops_at_the_next_opener() {
    let mut index = Index::default();
    for item in [
        user(1, "a"),
        answer(2, "a"),
        user(3, "a"),
        answer(4, "a"),
        user(6, "b"),
        answer(7, "b"),
    ] {
        index.set(&item);
    }
    assert!(!index.fallback(2, false));
    assert!(index.fallback(4, false));
    assert!(!index.fallback(7, true));
    assert_eq!(index.answer(4, &Default::default()), "answer 2\n\nanswer 4");
    assert_eq!(index.answer(7, &Default::default()), "answer 7");
    index.set(&item(
        5,
        "a",
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            usage: None,
            duration_ms: Some(100),
        },
    ));
    assert!(!index.fallback(4, false));
    assert_eq!(index.answer(5, &Default::default()), "answer 2\n\nanswer 4");
}
#[test]
fn restored_history_precedes_newer_draft_and_missing_images_are_reported() {
    let mut app = Conversation::default();
    app.drafts.insert("chat".into(), "newer".into());
    let complete = app.restore_history_draft(
        "chat",
        vec![
            ContentBlock::Text {
                text: "old prompt".into(),
            },
            ContentBlock::Text {
                text: "second line".into(),
            },
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: None,
                uri: Some("data:image/png;base64,AA==".into()),
            },
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: None,
                uri: None,
            },
            ContentBlock::Image {
                mime_type: "image/png".into(),
                data: None,
                uri: Some("data:image/png;base64,".into()),
            },
        ],
    );
    assert!(!complete);
    assert_eq!(app.drafts["chat"], "old prompt\nsecond line\n\nnewer");
    assert_eq!(app.product.composer.attachments["chat"].len(), 1);
    assert!(
        matches!(&app.product.composer.attachments["chat"][0],ContentBlock::Image{data:Some(data),..} if data=="AA==")
    );
}
#[test]
fn quoting_preserves_unicode_and_collapses_blank_runs_like_the_web_client() {
    assert_eq!(quote("  中文\r\n\r\n\r\nreply  "), "> 中文\n>\n> reply");
    assert_eq!(quote("a\rb\r\r\nc\n \n\rd"), "> a\n> b\n>\n> c\n>\n> d");
    assert!(quote(" \r\n\t").is_empty());
}
fn rewind_target(cwd: &str) -> Target {
    Target {
        epoch: 1,
        shown: false,
        thread: "owner".into(),
        cwd: Some(cwd.into()),
        item: user(1, "turn"),
        last: "item-1".into(),
        rewind: true,
        preview: true,
        pending: true,
        loading: false,
        leftover: false,
        result: None,
        error: String::new(),
    }
}
fn rewound() -> Value {
    json!({"canRewind":true,"dryRun":false,"error":null,"filesChanged":[],"insertions":0,"deletions":0,"skippedLinks":0})
}

#[test]
fn a_failed_file_rewind_requires_a_fresh_preview() {
    use crate::backend::{Backend, Command};
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.snapshot_ready = true;
    app.timeline.set(user(1, "turn"));
    let mut target = rewind_target("C:/owner");
    target.thread = app.selected.clone();
    app.product.history_edit.target = Some(target);
    let mut preview = rewound();
    preview["dryRun"] = json!(true);
    app.history_receipt(1, true, Ok(preview));
    app.history_submit(false);
    let Command::Rpc(id, "threads.rewindFiles", params) = commands.try_recv().unwrap() else {
        panic!("expected file rewind")
    };
    assert_eq!(params["dryRun"], false);
    app.reject_reply(id, "delivery_unknown".into(), "timed out".into());
    app.history_submit(false);
    assert!(commands.try_recv().is_err());
    app.history_submit(true);
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::Rpc(_, "threads.rewindFiles", params)) if params["dryRun"] == true
    ));
}

#[test]
fn a_stale_preview_or_force_warning_cannot_change_a_newer_turn() {
    for rewind in [true, false] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.timeline.set(user(1, "turn"));
        let mut target = rewind_target("C:/owner");
        target.thread = app.selected.clone();
        target.rewind = rewind;
        app.product.history_edit.target = Some(target);
        if rewind {
            let mut preview = rewound();
            preview["dryRun"] = json!(true);
            app.history_receipt(1, true, Ok(preview));
        } else {
            app.history_receipt(1, false, Err(("background_work".into(), "busy".into())));
        }
        app.snapshot_ready = false;
        app.history_submit(false);
        assert!(commands.try_recv().is_err());
        assert!(app.product.history_edit.target.is_some());
        app.snapshot_ready = true;
        app.timeline.set_live(user(4, "new"));
        app.history_submit(false);
        assert!(commands.try_recv().is_err());
        assert!(app.product.history_edit.target.is_none());
    }
}

#[test]
fn a_replaced_message_cannot_overwrite_the_draft_source_during_image_loading() {
    let mut app = Conversation::default();
    let mut target = rewind_target("C:/owner");
    target.rewind = false;
    target.pending = false;
    target.loading = true;
    app.product.history_edit.target = Some(target);
    let page = json!({"items":[unread(1, "turn")],"hasMore":false});
    app.edited_message(1, Some(page.into()));
    let target = app.product.history_edit.target.as_ref().unwrap();
    assert!(!target.loading && !target.error.is_empty());
    assert_eq!(target.item, user(1, "turn"));
}

#[test]
fn latest_edit_submits_once_and_waits_for_explicit_background_consent() {
    use crate::backend::{Backend, Command};
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut calls) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.snapshot_ready = true;
    app.opening = false;
    let t = app.product.thread.as_mut().unwrap();
    t.resumable = true;
    t.status = arco_proto::ThreadStatus::Idle;
    app.product.agents=vec![serde_json::from_value(json!({
        "id": t.agent_id,"name":"Agent","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    })).unwrap()];
    app.product.agents[0]
        .capabilities
        .history_edit
        .rollback_conversation = true;
    app.timeline.set(user(2, "last"));
    app.history_action(Action::Edit(user(1, "first")));
    assert!(calls.try_recv().is_err());
    app.history_action(Action::Edit(user(2, "last")));
    let Command::Rpc(id, "threads.rollback", args) = calls.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(args["force"], false);
    assert!(app.product.history_edit.rolling_back(&app.selected));
    app.history_action(Action::Edit(user(2, "last")));
    assert!(calls.try_recv().is_err());
    app.reject_reply(id, "background_work".into(), "busy".into());
    assert!(!app.product.history_edit.rolling_back(&app.selected));
    assert!(app.product.history_edit.target.as_ref().unwrap().leftover);
    assert!(calls.try_recv().is_err());
}

#[test]
fn an_unconfirmed_rollback_recovers_the_draft_and_rereads_only_its_owner() {
    for (selected, receipt) in [
        (false, Ok(Value::Null)),
        (true, Err(("delivery_unknown".into(), "timeout".into()))),
        (
            true,
            Err(("response_too_large".into(), "large snapshot".into())),
        ),
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        app.snapshot_ready = true;
        app.product.connected = true;
        let mut target = rewind_target("C:/owner");
        target.rewind = false;
        if selected {
            target.thread = app.selected.clone();
        }
        let owner = target.thread.clone();
        app.product.history_edit.target = Some(target);
        app.history_receipt(1, false, receipt);
        assert!(app.product.history_edit.target.is_none());
        assert_eq!(app.drafts[&owner], "prompt 1");
        assert_eq!(app.opening, selected);
        assert!(!app.status.is_empty());
    }
}

#[test]
fn a_late_rollback_receipt_preserves_the_newer_snapshot() {
    let mut app = crate::render_tests::conversation_fixture();
    let mut target = rewind_target("C:/owner");
    target.rewind = false;
    target.thread = app.selected.clone();
    app.product.history_edit.target = Some(target);
    let reply = json!({
        "thread":app.product.thread, "items":[], "seq":10, "hasMore":false,
        "options":[], "commands":[], "usage":arco_proto::ThreadUsage::default()
    });
    app.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Running;
    app.product.connected = true;
    app.snapshot_ready = true;
    app.seq = 11;
    app.snapshot_seq = 11;
    app.history_receipt(1, false, Ok(reply));
    assert_eq!(app.drafts[&app.selected], "prompt 1");
    assert!(crate::work_projection::running(app.product.thread.as_ref()));
    assert!(app.snapshot_ready && !app.opening && !app.product.composer.request_focus);
}

#[test]
fn a_rewind_reports_skipped_links_even_after_switching_threads() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.history_edit.target = Some(rewind_target("C:/owner"));
    let mut result = rewound();
    result["skippedLinks"] = json!(3);
    app.history_receipt(1, false, Ok(result));
    assert!(app.product.history_edit.target.is_none());
    assert_eq!(
        app.status,
        assets::t("history.rewoundSkipped").replace("{n}", "3")
    );
}

#[test]
fn a_history_receipt_refreshes_only_its_captured_workspace_and_reloads_live_previews() {
    for (same, result) in [
        (false, Ok(rewound())),
        (true, Ok(rewound())),
        (true, Err(("delivery_unknown".into(), "timeout".into()))),
    ] {
        let mut app = Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.workspace.cwd = if same { "C:/owner" } else { "C:/other" }.into();
        app.workspace.status = json!({"sentinel":"current"});
        app.workspace.revision = 8;
        app.workspace.detail_revision = 12;
        app.workspace.detail = crate::workspace::Detail::WorktreeReview;
        app.workspace.path = "file.rs".into();
        app.product.history_edit.target = Some(rewind_target("C:/owner"));
        app.history_receipt(1, false, result);
        let mut requests = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::Rpc(_, method, params) = command {
                requests.push((method, params));
            }
        }
        assert_eq!(app.workspace.revision, 8);
        if same {
            assert!(
                requests
                    .iter()
                    .any(|(method, params)| *method == "workspace.gitStatus"
                        && params["cwd"] == "C:/owner")
            );
            assert!(
                requests
                    .iter()
                    .any(|(method, params)| *method == "workspace.gitReview"
                        && params["path"] == "file.rs")
            );
            assert!(app.workspace.detail_revision > 12);
        } else {
            assert!(requests.is_empty());
            assert_eq!(app.workspace.status["sentinel"], "current");
            assert_eq!(app.workspace.detail_revision, 12);
        }
    }
}
#[test]
fn empty_and_streaming_turns_do_not_offer_an_empty_answer_copy() {
    let mut index = Index::default();
    index.set(&user(1, "a"));
    index.set(&item(
        2,
        "a",
        ItemKind::AgentMessage {
            text: "stream".into(),
            streaming: true,
        },
    ));
    index.set(&item(
        3,
        "a",
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::Error,
            usage: None,
            duration_ms: None,
        },
    ));
    assert!(!index.has_answer(3, &Default::default()));
    index.set(&answer(2, "a"));
    assert!(index.has_answer(3, &Default::default()));
    index.set(&item(
        2,
        "a",
        ItemKind::AgentMessage {
            text: "   ".into(),
            streaming: false,
        },
    ));
    assert!(!index.has_answer(3, &Default::default()));
}

#[test]
fn an_empty_final_without_a_turn_end_keeps_the_last_readable_copy() {
    let mut index = Index::default();
    index.set(&answer(1, "a"));
    for streaming in [true, false] {
        index.set(&item(
            2,
            "a",
            ItemKind::AgentMessage {
                text: "  ".into(),
                streaming,
            },
        ));
        assert_eq!(index.fallback(1, false), !streaming);
        assert!(!index.fallback(1, true));
        assert!(!index.fallback(2, false));
    }
    index.set(&answer(2, "a"));
    assert!(!index.fallback(1, false));
    assert!(index.fallback(2, false));
}

#[test]
fn interrupted_empty_stream_cannot_hide_the_last_readable_answer() {
    let mut timeline = crate::timeline::Timeline::default();
    for item in [
        user(1, "a"),
        answer(2, "a"),
        item(
            3,
            "a",
            ItemKind::Reasoning {
                text: "work".into(),
                streaming: false,
            },
        ),
        item(
            4,
            "a",
            ItemKind::AgentMessage {
                text: String::new(),
                streaming: true,
            },
        ),
        item(
            5,
            "a",
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::Error,
                usage: None,
                duration_ms: Some(0),
            },
        ),
    ] {
        timeline.set(item);
    }
    assert!(!timeline.projection.is_preamble(2));
    assert!(timeline.actions.has_answer(5, &timeline.projection));
    assert_eq!(timeline.actions.answer(5, &timeline.projection), "answer 2");
}
#[test]
fn the_last_settled_message_before_work_remains_a_copyable_answer_at_turn_end() {
    let mut timeline = crate::timeline::Timeline::default();
    for item in [
        user(1, "a"),
        answer(2, "a"),
        item(
            3,
            "a",
            ItemKind::Reasoning {
                text: "work".into(),
                streaming: false,
            },
        ),
        item(
            4,
            "a",
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::Error,
                usage: None,
                duration_ms: Some(0),
            },
        ),
    ] {
        timeline.set(item);
    }
    assert!(!timeline.projection.is_preamble(2));
    assert!(timeline.actions.has_answer(4, &timeline.projection));
    assert_eq!(timeline.actions.answer(4, &timeline.projection), "answer 2");
}
#[test]
fn footer_duration_and_tokens_follow_the_shipping_rounding_boundaries() {
    assert_eq!(format_duration(499), "0s");
    assert_eq!(format_duration(500), "1s");
    assert_eq!(format_duration(59_500), "1m 0s");
    assert_eq!(format_duration(3_599_500), "1h 0m");
    for (value, expected) in [
        (None, "–"),
        (Some(999), "999"),
        (Some(1_000), "1k"),
        (Some(1_050), "1.1k"),
        (Some(9_999), "10k"),
        (Some(999_999), "1000k"),
        (Some(1_000_000), "1M"),
        (Some(u64::MAX), "18446744073709.6M"),
    ] {
        assert_eq!(format_tokens(value), expected);
    }
}
#[test]
fn large_plain_answers_share_the_rendered_body_but_markup_preserves_source() {
    use crate::document::{Block, ParagraphRuns};
    let mut timeline = crate::timeline::Timeline::default();
    let plain = "长回复".repeat(2048);
    for text in [plain.clone(), format!("**{plain}**")] {
        timeline.set(item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: text.clone(),
                streaming: false,
            },
        ));
        let Block::Paragraph(ParagraphRuns::Shared(run, _), _) = timeline.rows[0].block.content()
        else {
            panic!("expected shared paragraph")
        };
        let stored = timeline.actions.answers[&2].text.as_str();
        assert_eq!(stored, text);
        assert_eq!(std::ptr::eq(stored, run.text.as_str()), text == plain);
    }
}

#[test]
fn a_direct_index_snapshot_keeps_its_initial_text_and_only_live_appends() {
    let mut index = Index::default();
    index.set(&item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "initial 中文".into(),
            streaming: true,
        },
    ));
    assert_eq!(index.answers[&2].text.as_str(), "initial 中文");
    let revision = index.answer_revision(2);
    index.delta("item-2", " plus");
    assert_eq!(index.answers[&2].text.as_str(), "initial 中文 plus");
    assert_eq!(index.answer_revision(2), revision);
    index.set(&item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "initial 中文 plus".into(),
            streaming: false,
        },
    ));
    assert_eq!(index.answer_revision(2), revision);
    assert!(index.answer_ids.is_empty());
    index.delta("item-2", " ignored");
    assert_eq!(index.answer(2, &Default::default()), "initial 中文 plus");
    index.set(&item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "replacement".into(),
            streaming: false,
        },
    ));
    assert_ne!(index.answer_revision(2), revision);
    assert_eq!(index.answer(2, &Default::default()), "replacement");
}
#[test]
fn timeline_index_matches_rendered_initial_stream_appends_and_ignored_late_deltas() {
    let mut app = Conversation::default();
    let timeline = &mut app.timeline;
    timeline.set(user(1, "turn"));
    timeline.set(item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "initial 中文".into(),
            streaming: true,
        },
    ));
    assert_eq!(timeline.actions.answers[&2].text.as_str(), "initial 中文");
    let revision = timeline.actions.answer_revision(2);
    timeline.delta("item-2", " plus");
    timeline.delta("unknown", " ignored");
    timeline.delta("item-1", " ignored user delta");
    assert_eq!(
        timeline.actions.answers[&2].text.as_str(),
        "initial 中文 plus"
    );
    assert_eq!(timeline.actions.answer_revision(2), revision);
    assert_eq!(timeline.last_text(), "initial 中文 plus");
    timeline.set(item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "initial 中文 plus".into(),
            streaming: false,
        },
    ));
    assert_eq!(timeline.actions.answer_revision(2), revision);
    timeline.delta("item-2", " ignored after final");
    assert_eq!(
        timeline.actions.answer(2, &timeline.projection),
        "initial 中文 plus"
    );
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [2, 0, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [2, 0, 0],
            byte: usize::MAX,
        },
    };
    assert_eq!(timeline.selection_text(range), "initial 中文 plus");

    // The core sends a late correction as a complete ItemUpdated, even after the final.
    let updated = item(
        2,
        "turn",
        ItemKind::AgentMessage {
            text: "initial 中文 plus correction".into(),
            streaming: false,
        },
    );
    app.event(1, arco_proto::ThreadEvent::ItemUpdated { item: updated });
    let timeline = &app.timeline;
    assert_ne!(timeline.actions.answer_revision(2), revision);
    assert_eq!(
        timeline.selection_text(range),
        "initial 中文 plus correction"
    );
    assert_eq!(
        timeline.actions.answer(2, &timeline.projection),
        "initial 中文 plus correction"
    );
}
#[test]
fn a_turn_end_marker_renders_copy_and_limits_forking_in_read_only_lists() {
    assets::set_current(&json!({"language":"en"}), false);
    for idle in [false, true] {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(user(1, "turn"));
        timeline.set(answer(2, "turn"));
        timeline.set(item(
            3,
            "turn",
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::Cancelled,
                usage: None,
                duration_ms: Some(1500),
            },
        ));
        check_incomplete_turn(timeline, idle);
    }
}

fn check_incomplete_turn(timeline: crate::timeline::Timeline, idle: bool) {
    let mut app = TestFooter {
        timeline,
        caps: Caps {
            idle,
            fork: arco_proto::ForkCapabilities {
                whole: true,
                at_turn: true,
            },
            ..Default::default()
        },
    };
    let mut target =
        cpui::Offscreen::with_fonts(640., 120., 1., &assets::fonts(&json!({}))).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    context.frame(&mut target, &mut app);
    let tree = context.accessibility();
    let copy = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(assets::t("item.copyAnswer")))
        .map(|(id, _)| *id)
        .expect("TurnEnd copy footer is visible");
    assert_eq!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some(assets::t("item.forkFromHere"))),
        idle
    );
    assert!(tree.nodes.iter().any(|(_, node)| node.label()
        == Some(assets::t("item.stop.cancelled"))
        || node.value() == Some(assets::t("item.stop.cancelled"))));
    assert!(
        context.accessibility_action(cpui::accesskit::ActionRequest {
            action: cpui::accesskit::Action::Click,
            target_tree: cpui::accesskit::TreeId::ROOT,
            target_node: copy,
            data: None,
        })
    );
    assert_eq!(
        context.frame(&mut target, &mut app).clipboard.as_deref(),
        Some("answer 2")
    );
}

struct TestFooter {
    timeline: crate::timeline::Timeline,
    caps: Caps,
}
impl cpui::App for TestFooter {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        for marker in self.timeline.rows.iter() {
            if matches!(&marker.block, crate::document::Block::TurnEnd)
                && self.timeline.projection.visible(marker.ordinal)
            {
                row(
                    ui,
                    &self.timeline.actions,
                    &self.timeline.projection,
                    marker.ordinal,
                    &self.caps,
                    0.,
                );
            }
        }
    }
}

#[test]
fn prepared_markdown_transfers_the_source_but_live_answers_keep_it() {
    for streaming in [false, true] {
        let mut index = Index::default();
        let source = "正文 **bold**\n\n".repeat(200);
        let mut message = item(
            1,
            "turn",
            ItemKind::AgentMessage {
                text: source.clone(),
                streaming,
            },
        );
        let ItemKind::AgentMessage { text, .. } = &message.kind else {
            unreachable!()
        };
        let ptr = text.as_ptr();
        let blocks = crate::document::history_markdown(text);
        index.set_prepared(&mut message, Some(&blocks));
        let saved = index.answers[&1].text.as_str();
        assert_eq!(saved, source);
        let ItemKind::AgentMessage { text, .. } = &message.kind else {
            unreachable!()
        };
        if streaming {
            assert_eq!(text, &source);
            index.delta("item-1", "tail");
            assert!(index.streaming_text(1, "item-1").unwrap().ends_with("tail"));
        } else {
            assert!(text.is_empty());
            assert_eq!(saved.as_ptr(), ptr);
        }
    }
}

#[cfg(windows)]
#[test]
fn an_edit_reads_its_images_first_and_asks_before_ending_what_the_agent_left_running() {
    use crate::backend::{Command, Update};
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.opening = false;
    app.snapshot_ready = true;
    app.snapshot_seq = 42;
    let thread = app.product.thread.as_mut().unwrap();
    thread.resumable = true;
    thread.status = arco_proto::ThreadStatus::Idle;
    let mut agent: arco_proto::AgentInfo = serde_json::from_value(json!({
        "id": thread.agent_id, "name": "Agent", "kind": "codex", "installed": true,
        "auth": {"state": "ok", "methods": []},
        "capabilities": {"imageInput": true, "midTurnInput": true, "resume": true,
            "listSessions": true},
    }))
    .unwrap();
    agent.capabilities.history_edit.rollback_conversation = true;
    app.product.agents = vec![agent];
    let message = |data: &str| {
        let mut item = user(900, "turn");
        let ItemKind::UserMessage { content, .. } = &mut item.kind else {
            unreachable!()
        };
        content.push(ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(data.into()),
            uri: None,
        });
        item
    };
    app.history_action(Action::Edit(message("")));
    let mut sent = |method: &str| loop {
        let Ok(command) = commands.try_recv() else {
            return None;
        };
        if let Command::Rpc(id, name, params) = command
            && name == method
        {
            return Some((id, params));
        }
    };
    let (read, params) = sent("threads.items").expect("the whole message is read");
    assert_eq!(params["snapshotSeq"], 42);
    assert_eq!(
        (&params["before"], &params["limit"]),
        (&json!(901), &json!(1))
    );
    // The agent forgets the images with the message, so nothing is removed before they are here.
    app.history_submit(false);
    assert!(sent("threads.rollback").is_none());
    let page = arco_proto::rpc::ThreadItemsResult {
        seq: None,
        items: vec![message("AA==")],
        has_more: true,
    };
    app.receive_reply(read, serde_json::to_value(page).unwrap());

    let mut d = crate::test_driver::Driver::with_size(Page(app), 1100., 760.);
    d.click(Role::Button, assets::t("history.rollbackConfirm"));
    let (edit, params) = sent("threads.rollback").expect("the message is removed");
    assert_eq!(params["force"], false);
    let refused = "1 background process(es) are still running";
    d.app.0.update_model(Update::Rejected(
        edit,
        "background_work".into(),
        refused.into(),
    ));
    d.frame();
    d.frame();
    let shows = |d: &crate::test_driver::Driver<Page>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, node)| node.value() == Some(text) || node.label() == Some(text))
    };
    assert!(shows(&d, assets::t("history.leftoverBody")));
    assert!(!shows(&d, refused), "the reader gets it in their language");
    crate::render_tests::save(&d.r, "edit-leftover");
    d.click(Role::Button, assets::t("history.leftoverConfirm"));
    let (_, params) = sent("threads.rollback").expect("the reader goes on");
    assert_eq!(params["force"], true);
    let target = d.app.0.product.history_edit.target.as_ref().unwrap();
    assert!(!super::actions::left_out_images(&target.item));
}
