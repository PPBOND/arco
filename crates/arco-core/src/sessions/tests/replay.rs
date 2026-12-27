use super::*;

#[test]
fn merge_never_promotes_a_display_link_to_a_native_receipt() {
    for agent in ["antigravity", "deepseek"] {
        let mut state = Timeline::new(new_summary(agent, "parent", "Parent".into(), None));
        state
            .children
            .insert("run".into(), vec!["codex:child".into()]);
        let mut tool = ItemDraft {
            id: "run".into(),
            ts: Some(10),
            turn_id: None,
            kind: ItemKind::ToolCall(
                serde_json::from_value(serde_json::json!({
                    "callId":"run","kind":"execute","title":"pwsh -File worker.ps1 -OutImage a.png",
                    "status":"in_progress","content":[],"locations":[],"childThreadIds":[]
                }))
                .unwrap(),
            ),
        };
        state.load_items(vec![tool.clone()]);
        let ItemKind::ToolCall(c) = &mut tool.kind else {
            unreachable!()
        };
        c.status = ToolStatus::Completed;
        assert_eq!(state.merge_history(vec![tool]).len(), 1);
        assert!(state.native_children.is_empty(), "{agent}");
        let ItemKind::ToolCall(c) = &state.items[0].kind else {
            unreachable!()
        };
        assert_eq!(c.child_thread_ids, ["codex:child"]);
    }
}

#[test]
fn deepseek_history_merge_keeps_live_tool_details_and_image_data() {
    let mut state = Timeline::new(new_summary("deepseek", "dsh", "DSH".into(), None));
    let image = |data| ContentBlock::Image {
        mime_type: "image/png".into(),
        data,
        uri: None,
    };
    let request = |id: &str, turn: &str, data| ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: Some(turn.into()),
        kind: ItemKind::user(vec![image(data)]),
    };
    state.item(request("local-image", "live", Some("live-image".into())));
    let call = arco_proto::ToolCall {
        call_id: "example".into(),
        kind: arco_proto::ToolKind::Edit,
        name: Some("edit".into()),
        title: "Edit the test file".into(),
        status: arco_proto::ToolStatus::Completed,
        input: None,
        output: None,
        content: vec![arco_proto::ToolContent::Text {
            text: "Live detail".into(),
        }],
        locations: vec![arco_proto::ToolLocation {
            path: "test.txt".into(),
            line: Some(1),
        }],
        child_thread_ids: Vec::new(),
    };
    let mut tool = ItemDraft {
        id: "tool:example".into(),
        ts: None,
        turn_id: Some("live".into()),
        kind: ItemKind::ToolCall(call.clone()),
    };
    state.item(tool.clone());
    let ItemKind::ToolCall(stored) = &mut tool.kind else {
        unreachable!()
    };
    stored.kind = arco_proto::ToolKind::Other;
    stored.title = "edit".into();
    stored.status = arco_proto::ToolStatus::Failed;
    stored.locations.clear();
    stored.content.clear();
    tool.turn_id = Some("replay:dsh:1:1".into());
    state.merge_history(vec![
        request("message:user:1", "replay:dsh:1:1", None),
        tool,
    ]);
    assert_eq!(state.items.len(), 2);
    assert_eq!(
        state.items[0].kind,
        request("local-image", "live", Some("live-image".into())).kind
    );
    assert_eq!(state.items[1].kind, ItemKind::ToolCall(call));
}

#[test]
fn store_history_with_its_own_ids_replaces_session_items_once_complete() {
    let mut state = Timeline::new(new_summary("antigravity", "c1", "c1".into(), None));
    let session = |turn: usize, prompt: &str| {
        let turn_id = format!("acp:1:turn:{turn}");
        [
            user(&format!("acp:1:user:{turn}"), Some(&turn_id), prompt),
            assistant(&format!("acp:1:message:{turn}"), Some(&turn_id), "answer"),
            ItemDraft::turn_end(&turn_id, StopReason::EndTurn, None, Some(5), None),
        ]
    };
    let store = |turns: &[&str]| Transcript {
        items: turns
            .iter()
            .enumerate()
            .flat_map(|(index, prompt)| {
                let turn_id = format!("turn-{index}");
                [
                    user(&format!("step-{index}"), Some(&turn_id), prompt),
                    assistant(&format!("step-{index}-text"), Some(&turn_id), "answer"),
                    ItemDraft::turn_end(&turn_id, StopReason::EndTurn, None, None, None),
                ]
            })
            .collect(),
        store_ids: true,
        ..Transcript::default()
    };
    for item in session(1, "first").into_iter().chain(session(2, "second")) {
        state.item(item);
    }
    state.session_items = true;
    let seq = state.seq;

    assert!(state.store_behind(&store(&["first"])));
    assert!(!state.store_behind(&Transcript {
        store_ids: false,
        ..store(&["first"])
    }));
    let mut unanswered = store(&["first", "second"]);
    unanswered.items.truncate(4);
    assert!(
        state.store_behind(&unanswered),
        "the last answer is not stored yet"
    );
    let complete = store(&["first", "second"]);
    assert!(!state.store_behind(&complete));
    state.rebuild(complete.clone());
    assert_history_version(&mut state, seq);
    assert_eq!(state.items[3].turn_id.as_deref(), Some("turn-1"));
    assert!(!state.store_behind(&store(&["first"])));
    assert!(state.merge_history(complete.items).is_empty());
}

fn assert_history_version(state: &mut crate::sessions::Timeline, seq: u64) {
    assert_eq!(
        state.seq,
        seq + 1,
        "the skipped number makes clients reopen"
    );
    assert!(!state.session_items);
    let ids: Vec<_> = state.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "step-0",
            "step-0-text",
            "turn-0:end",
            "step-1",
            "step-1-text",
            "turn-1:end"
        ]
    );
    assert_eq!(user_count(state), 2);
}

#[test]
fn history_user_message_reuses_live_local_id() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local-user:1", None, "question"));
    state.item(user("local-user:2", None, "second"));
    let events = state.merge_history(vec![
        user("native-1", Some("turn-1"), "question"),
        user("native-2", Some("turn-2"), "second"),
    ]);
    assert_eq!(user_count(&state), 2);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|event| matches!(event, ThreadEvent::ItemUpdated { .. }))
    );
    assert_eq!(state.items[0].id, "local-user:1");
    assert_eq!(state.items[0].turn_id.as_deref(), Some("turn-1"));
}

#[test]
fn identical_history_user_messages_are_each_matched_once() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local-user:1", None, "again"));
    state.merge_history(vec![
        user("native-1", Some("turn-1"), "again"),
        user("native-2", Some("turn-2"), "again"),
    ]);
    assert_eq!(user_count(&state), 2);
}

#[test]
fn repeated_native_user_id_updates_one_live_message() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local-1", None, "again"));
    state.item(user("local-2", None, "again"));
    let first = user("native-1", Some("turn-1"), "again");
    let mut updated = first.clone();
    updated.ts = Some(42);
    let history = vec![first, updated, user("native-2", Some("turn-2"), "again")];

    state.unconfirmed = true;
    let changes = state
        .confirm(Transcript {
            items: history.clone(),
            ..Transcript::default()
        })
        .unwrap();
    assert!(
        changes
            .iter()
            .all(|event| matches!(event, ThreadEvent::ItemUpdated { .. }))
    );
    assert_eq!(state.items.len(), 2);
    assert_eq!(state.items[0].ts, Some(42));
    assert_eq!(state.items[1].turn_id.as_deref(), Some("turn-2"));
    assert!(state.merge_history(history).is_empty());
}

#[test]
fn edited_native_message_matches_on_the_second_rescan() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local", None, "draft"));
    state.item(user("other", None, "draft"));
    let mut first = user("native", Some("t"), "draft");
    first.ts = Some(42);
    let history = vec![
        first,
        assistant("reply", Some("t"), "ok"),
        user("native", Some("t"), "final"),
        user("native-2", Some("t"), "draft"),
    ];
    state.merge_history(history.clone());
    assert!(state.merge_history(history).is_empty());
    assert_eq!(state.items.len(), 3);
    assert_eq!(state.items[0].id, "local");
    assert_eq!(state.items[0].ts, Some(42));
    assert_eq!(state.items[0].kind, user("native", Some("t"), "final").kind);
    assert_eq!(state.items[1].id, "other");
    assert_eq!(
        state.items[1].kind,
        user("native-2", Some("t"), "draft").kind
    );
    assert_eq!(state.items[2].id, "reply");
}

#[test]
fn acp_replay_aligns_repeated_turns_by_order_and_keeps_live_completion() {
    let mut state = Timeline::new(new_summary("kiro", "session", "Test".into(), None));
    let items = |prefix: &str, duration_ms| {
        (0..2)
            .flat_map(|index| {
                let turn = format!("{prefix}:{index}");
                [
                    user(&format!("{turn}:user"), Some(&turn), "Repeat"),
                    ItemDraft {
                        id: format!("{turn}:answer"),
                        turn_id: Some(turn.clone()),
                        ts: None,
                        kind: ItemKind::AgentMessage {
                            text: "Done".into(),
                            streaming: false,
                        },
                    },
                    ItemDraft::turn_end(&turn, StopReason::EndTurn, None, duration_ms, None),
                ]
            })
            .collect::<Vec<_>>()
    };
    for item in items("acp:live", Some(42)) {
        state.item(item);
    }
    let mut replay = items("replay:stored", None);
    replay.push(user("external", Some("replay:external"), "New"));
    assert_eq!(state.merge_history(replay.clone()).len(), 1);
    assert!(state.merge_history(replay).is_empty());
    assert_eq!(state.items.len(), 7);
    assert!(matches!(
        state.items[2].kind,
        ItemKind::TurnEnd {
            duration_ms: Some(42),
            ..
        }
    ));
    assert!(matches!(
        state.items[5].kind,
        ItemKind::TurnEnd {
            duration_ms: Some(42),
            ..
        }
    ));
}

#[test]
fn consecutive_identical_user_messages_stay_deduped_across_rescans() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local-user:1", None, "ping"));
    state.item(user("local-user:2", None, "ping"));

    let first_rescan = vec![
        user("native-1", Some("turn-1"), "ping"),
        user("native-2", Some("turn-2"), "ping"),
    ];
    assert_eq!(state.merge_history(first_rescan.clone()).len(), 2);
    assert_eq!(user_count(&state), 2);
    assert!(state.merge_history(first_rescan).is_empty());

    let full_rescan = vec![
        user("native-1", Some("turn-1"), "ping"),
        user("native-2", Some("turn-2"), "ping"),
        user("native-3", Some("turn-3"), "ping"),
    ];
    assert_eq!(state.merge_history(full_rescan.clone()).len(), 1);
    assert_eq!(user_count(&state), 3);
    assert!(state.merge_history(full_rescan).is_empty());
}

#[test]
fn steer_consecutive_user_messages_and_synthetic_turn_ids_reconcile() {
    let mut state = Timeline::new(new_summary("codex", "t1", "t1".into(), None));
    state.item(user("local-1", Some("live-turn-1"), "start"));
    state.item(user("local-2", Some("live-turn-1"), "steer"));

    let history = vec![
        user("native-u1", Some("turn-1"), "start"),
        user("native-u2", Some("turn-1"), "steer"),
        assistant("native-a1", Some("turn-1"), "handled both"),
    ];
    let events = state.merge_history(history.clone());
    assert_eq!(events.len(), 3);
    assert_eq!(user_count(&state), 2);
    assert_eq!(state.items.len(), 3);
    assert_eq!(state.items[0].id, "local-1");
    assert_eq!(state.items[1].id, "local-2");
    assert_eq!(state.items[0].turn_id.as_deref(), Some("turn-1"));
    assert_eq!(state.items[1].turn_id.as_deref(), Some("turn-1"));
    assert!(state.merge_history(history).is_empty());
}

#[test]
fn detach_rescan_preserves_live_turn_end_metadata_when_history_omits_it() {
    let mut state = Timeline::new(new_summary("claude", "c1", "c1".into(), None));
    let usage = TokenUsage {
        input: Some(100),
        cached_input: None,
        output: Some(25),
        reasoning: None,
        context_used: Some(125),
        context_window: Some(200_000),
    };
    state.item(ItemDraft {
        id: "u1".into(),
        ts: Some(1000),
        turn_id: Some("t1".into()),
        kind: ItemKind::user(vec![ContentBlock::Text { text: "hi".into() }]),
    });
    state.item(ItemDraft::turn_end(
        "t1",
        StopReason::EndTurn,
        Some(2000),
        Some(320),
        Some(usage.clone()),
    ));

    let events = state.merge_history(vec![
        user("u1", Some("t1"), "hi"),
        ItemDraft::turn_end("t1", StopReason::EndTurn, None, None, None),
    ]);
    assert!(events.is_empty());
    assert_eq!(state.items[0].ts, Some(1000));
    assert_eq!(state.items[1].ts, Some(2000));
    assert!(matches!(
        &state.items[1].kind,
        ItemKind::TurnEnd {
            duration_ms: Some(320),
            usage: Some(u),
            ..
        } if *u == usage
    ));
}
