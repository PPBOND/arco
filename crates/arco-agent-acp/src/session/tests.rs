use tokio::sync::mpsc;

use super::*;

fn autonomous_state() -> (State, mpsc::UnboundedReceiver<SessionEvent>) {
    let (sink, events) = mpsc::unbounded_channel();
    let state = State {
        sink: Some(sink),
        instance: 1,
        timings: SettleTimings {
            reply_closed: Duration::from_millis(20),
            message_quiet: Duration::from_millis(60),
            tool_quiet: Duration::from_millis(100),
        },
        ..State::default()
    };
    (state, events)
}

#[test]
fn agent_permission_receipt_resolves_only_the_matching_card() {
    let (mut state, mut events) = autonomous_state();
    for id in ["interaction_42", "two"] {
        let (protocol, request) = Interaction::parse(
            "session/request_permission",
            &json!({"toolCall":{"toolCallId":id,"title":"edit_file"},"options":[
                {"optionId":"always","name":"Allow always","kind":"allow_always"},
                {"optionId":"once","name":"Allow once","kind":"allow_once"}
            ]}),
            id.into(),
            Dialect::Standard,
        )
        .unwrap();
        if id == "interaction_42" {
            assert_eq!(auto_approve_permission_option(&request), None);
        }
        let draft = state.draft(id.into(), ItemKind::Request(request));
        state.interactions.insert(
            id.into(),
            PendingInteraction {
                wire_id: Id::String(format!("wire-{id}")),
                protocol,
                draft,
            },
        );
    }
    let approved = json!({"requestId":"wire-interaction_42","approved":true});
    state.permission_resolution(&approved);
    state.permission_resolution(&approved);
    assert!(state.interactions.contains_key("two"));
    assert!(!state.interactions.contains_key("interaction_42"));
    let resolutions = |events: &mut mpsc::UnboundedReceiver<SessionEvent>| {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| {
                if let SessionEvent::Item(item) = event
                    && let ItemKind::Request(request) = &item.kind
                {
                    return request.resolution.clone();
                }
                None
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        resolutions(&mut events),
        [RequestResolution::Selected {
            option_id: "once".into()
        }]
    );
    state.permission_resolution(&json!({"requestId":"wire-two","approved":false}));
    assert!(state.interactions.is_empty());
    assert_eq!(resolutions(&mut events), [RequestResolution::Cancelled]);
}

#[test]
fn permission_receipts_never_grant_persistent_access_or_answer_forms() {
    let (mut state, mut events) = autonomous_state();
    for (method, params) in [
        (
            "session/request_permission",
            json!({"options":[
                {"optionId":"always","name":"Allow always","kind":"allow_always"}
            ]}),
        ),
        (
            "elicitation/create",
            json!({"requestedSchema":{"type":"object","properties":{"q":{"type":"string"}}}}),
        ),
    ] {
        let (protocol, request) =
            Interaction::parse(method, &params, method.into(), Dialect::Standard).unwrap();
        let draft = state.draft(method.into(), ItemKind::Request(request));
        state.interactions.insert(
            method.into(),
            PendingInteraction {
                wire_id: Id::String(method.into()),
                protocol,
                draft,
            },
        );
        state.permission_resolution(&json!({"requestId":method,"approved":true}));
    }
    state.permission_resolution(&json!({"requestId":"elicitation/create","approved":false}));
    assert_eq!(state.interactions.len(), 2);
    assert!(events.try_recv().is_err());
}

#[test]
fn acp_speed_requires_an_active_turn_and_valid_native_counts() {
    let (mut state, _) = autonomous_state();
    let sample = json!({"used":10,"size":100,"_meta":{"arco.dev/outputSpeed":{
        "tokens":25,"elapsedMicros":500_000,"basis":"turnAverage"
    }}});
    state.update_usage(&sample);
    assert!(state.usage.output_speed.is_none());

    state.start_autonomous_turn();
    state.turn.as_mut().unwrap().autonomous = false;
    state.update_usage(&sample);
    let speed = state.usage.output_speed.unwrap();
    assert_eq!(speed.basis, Some(arco_proto::OutputSpeedBasis::TurnAverage));
    assert_eq!(speed.per_second(), Some(50.));
    state.update_usage(&json!({"used":11,"size":100}));
    assert!(state.usage.output_speed.is_none());
    assert_eq!(
        state.usage.last_turn.as_ref().unwrap().context_used,
        Some(11)
    );

    let mut invalid = sample.clone();
    invalid["_meta"]["arco.dev/outputSpeed"]["elapsedMicros"] = json!(0);
    state.update_usage(&invalid);
    assert!(state.usage.output_speed.is_none());
    state.update_usage(&sample);
    AcpSession::finish_prompt(&mut state, StopReason::Cancelled);
    assert!(state.usage.output_speed.is_none());
}

#[test]
fn autonomous_burst_reuses_one_timer_and_closes_it_with_the_turn() {
    let (mut state, _events) = autonomous_state();
    state.start_autonomous_turn();
    let turn = state.turn.as_mut().unwrap();
    let now = tokio::time::Instant::now();
    let mut deadlines = turn.arm_timer((0, now + Duration::from_secs(1))).unwrap();
    for _ in 0..8192 {
        turn.settle_gen += 1;
        assert!(
            turn.arm_timer((turn.settle_gen, now + Duration::from_millis(20)))
                .is_none()
        );
    }
    assert_eq!(deadlines.borrow_and_update().0, 8192);
    AcpSession::finish_prompt(&mut state, StopReason::EndTurn);
    state.start_autonomous_turn();
    assert!(deadlines.has_changed().is_err());
}

#[test]
fn autonomous_settle_tracks_tools_and_usage_updates() {
    let (mut state, mut events) = autonomous_state();
    state.update_usage(&json!({ "used": 10, "size": 100 }));
    assert!(state.turn.is_none());
    assert!(matches!(events.try_recv().unwrap(), SessionEvent::Usage(_)));

    state.start_autonomous_turn();
    assert!(matches!(
        events.try_recv().unwrap(),
        SessionEvent::Status(ThreadStatus::Running)
    ));

    state.tool(
        &json!({ "toolCallId": "c1", "title": "Search", "status": "in_progress" }),
        true,
        "antigravity",
    );
    assert_eq!(state.schedule_autonomous_settle(Some("tool_call")), None);

    assert_tool_activity(&mut state);

    let end = AcpSession::finish_prompt(&mut state, StopReason::EndTurn);
    assert!(state.accepts_suggestion(&end));
    assert!(!state.accepts_suggestion("older:end"));
    assert!(state.turn.is_none());
    let drained: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert_eq!(
        drained
            .iter()
            .filter(|e| matches!(e, SessionEvent::AutonomousEnd { .. }))
            .count(),
        1
    );
    assert!(
        !drained
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnConfirmed { .. }))
    );
    assert!(drained.iter().any(|event| matches!(
            event,
            SessionEvent::Item(item) if matches!(&item.kind, ItemKind::AgentMessage { text, streaming: false } if text == "Final.")
        )));
    assert!(drained.iter().any(|event| matches!(
            event,
            SessionEvent::Item(item) if matches!(&item.kind, ItemKind::TurnEnd { stop_reason: StopReason::EndTurn, .. })
        )));
    assert!(matches!(
        drained.last(),
        Some(SessionEvent::Status(ThreadStatus::Idle))
    ));
    state.start_autonomous_turn();
    assert!(!state.accepts_suggestion(&end));
    AcpSession::finish_prompt(&mut state, StopReason::EndTurn);
    assert!(!state.accepts_suggestion(&end));
}

fn assert_tool_activity(state: &mut State) {
    state.tool(
        &json!({ "toolCallId": "c1", "status": "completed" }),
        false,
        "antigravity",
    );
    let first = state
        .schedule_autonomous_settle(Some("tool_call_update"))
        .unwrap();
    assert_eq!(first.1, Duration::from_millis(100));

    state.message(
        Role::Agent,
        &json!({ "content": { "type": "text", "text": "Done." } }),
        "antigravity",
    );
    let second = state
        .schedule_autonomous_settle(Some("agent_message_chunk"))
        .unwrap();
    assert_eq!(second.1, Duration::from_millis(60));
    assert!(second.0 > first.0);

    state.update_usage(&json!({ "used": 20, "size": 100 }));
    let third = state
        .schedule_autonomous_settle(Some("usage_update"))
        .unwrap();
    assert_eq!(third.1, Duration::from_millis(20));

    // Mid-continuation tool after usage_update cancels reply_closed fast-settle.
    state.tool(
        &json!({ "toolCallId": "c2", "title": "Next", "status": "pending" }),
        true,
        "antigravity",
    );
    assert_eq!(state.schedule_autonomous_settle(Some("tool_call")), None);
    assert!(!state.turn.as_ref().unwrap().reply_closed);

    state.tool(
        &json!({ "toolCallId": "c2", "status": "completed" }),
        false,
        "antigravity",
    );
    state.message(
        Role::Agent,
        &json!({ "content": { "type": "text", "text": "Final." } }),
        "antigravity",
    );
    state.update_usage(&json!({ "used": 30, "size": 100 }));
    let fourth = state
        .schedule_autonomous_settle(Some("usage_update"))
        .unwrap();
    assert!(fourth.0 > third.0);
}

#[test]
fn consecutive_chunks_keep_the_final_snapshot_and_replay() {
    for replay in [false, true] {
        let (mut state, mut events) = autonomous_state();
        state.replay = replay.then(Replay::default);
        for role in [Role::Agent, Role::Thought] {
            for text in ["first", " 后"] {
                state.message(
                    role,
                    &json!({"messageId":"same","content":{"type":"text","text":text}}),
                    "magpie",
                );
            }
            state.end_message();
            let SessionEvent::Item(first) = events.try_recv().unwrap() else {
                panic!()
            };
            let next = events.try_recv().unwrap();
            let SessionEvent::Item(last) = events.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(first.id, last.id);
            assert!(matches!(&last.kind,
                ItemKind::AgentMessage { text, streaming: false } |
                ItemKind::Reasoning { text, streaming: false } if text == "first 后"));
            if let Some(replay) = &state.replay {
                assert!(matches!(next, SessionEvent::Item(_)));
                assert_eq!(replay.transcript.items.last(), Some(&last));
            } else {
                assert_eq!(
                    next,
                    SessionEvent::TextDelta {
                        item_id: last.id,
                        delta: " 后".into()
                    }
                );
            }
        }
    }
}

#[test]
#[ignore]
fn perf_acp_chunks() {
    for size in [8, 24] {
        let part = json!({"messageId":"answer","content":{"type":"text","text":"a".repeat(size)}});
        let (mut state, mut events) = autonomous_state();
        let count = 65536_usize.div_ceil(size);
        let start = std::time::Instant::now();
        for _ in 0..count {
            state.message(Role::Agent, &part, "magpie");
        }
        let elapsed = start.elapsed();
        state.end_message();
        assert_eq!(events.len(), count + 1);
        assert!(
            matches!(std::iter::from_fn(|| events.try_recv().ok()).last(),
            Some(SessionEvent::Item(ItemDraft { kind: ItemKind::AgentMessage { text, .. }, .. }))
            if text.len() == size * count)
        );
        eprintln!("ACP {count} x {size} bytes in {elapsed:?}");
    }
}

#[test]
fn goose_response_ids_are_local_to_each_turn_in_live_and_replayed_history() {
    for replay in [false, true] {
        let (mut state, mut events) = autonomous_state();
        state.goose = true;
        state.replay = replay.then(Replay::default);
        for label in ["first", "second"] {
            if replay {
                state.message(
                    Role::User,
                    &json!({"messageId":label, "content":{"type":"text","text":label}}),
                    "goose",
                );
            } else {
                state.start_autonomous_turn();
            }
            for (role, text) in [
                (Role::Agent, label),
                (Role::Thought, "checking"),
                (Role::Agent, " answer"),
            ] {
                state.message(
                    role,
                    &json!({"messageId":"reused","content":{"type":"text","text":text}}),
                    "goose",
                );
            }
            if replay {
                state.end_message();
            } else {
                AcpSession::finish_prompt(&mut state, StopReason::EndTurn);
            }
        }
        let items = if let Some(replay) = state.replay {
            replay.transcript.items
        } else {
            let mut by_id = HashMap::new();
            while let Ok(event) = events.try_recv() {
                if let SessionEvent::Item(item) = event {
                    by_id.insert(item.id.clone(), item);
                }
            }
            by_id.into_values().collect()
        };
        let mut replies: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        replies.sort();
        assert_eq!(replies, ["first answer", "second answer"]);
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::Reasoning { .. }))
                .count(),
            2
        );
    }
}

#[test]
fn acp_shared_native_id_keeps_thought_and_answer_separate() {
    let (mut state, mut events) = autonomous_state();
    state.replay = Some(Replay::default());
    for (role, text) in [
        (Role::Thought, "Thinking"),
        (Role::Agent, "First"),
        (Role::Thought, " again"),
        (Role::Agent, " answer"),
    ] {
        state.message(
            role,
            &json!({
                "messageId": "dsh-message",
                "content": {"type": "text", "text": text}
            }),
            "deepseek",
        );
    }
    state.end_message();
    let transcript = state.replay.take().unwrap().transcript;
    assert_eq!(transcript.items.len(), 2);
    let thought = &transcript.items[0];
    let answer = &transcript.items[1];
    assert_ne!(thought.id, answer.id);
    assert!(
        matches!(&thought.kind, ItemKind::Reasoning { text, streaming: false } if text == "Thinking again")
    );
    assert!(
        matches!(&answer.kind, ItemKind::AgentMessage { text, streaming: false } if text == "First answer")
    );
    let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(emitted.iter().any(|event| matches!(event,
        SessionEvent::Item(item) if item == answer
    )));
}

#[test]
fn replay_mode_never_starts_autonomous_turn() {
    let (mut state, _events) = autonomous_state();
    state.replay = Some(Replay::default());
    state.start_autonomous_turn();
    assert!(state.turn.is_none());
}

#[test]
fn late_terminal_tool_update_and_dangling_usage_settle_safely() {
    let (mut state, _events) = autonomous_state();
    state.start_autonomous_turn();
    state.tool(
        &json!({ "toolCallId": "done", "title": "Read", "status": "completed" }),
        true,
        "antigravity",
    );
    AcpSession::finish_prompt(&mut state, StopReason::EndTurn);
    assert!(state.turn.is_none());
    assert!(state.is_late_terminal_tool_update(&json!({
        "toolCallId": "done",
        "status": "completed"
    })));
    assert!(!state.is_late_terminal_tool_update(&json!({
        "toolCallId": "new-tool",
        "status": "completed"
    })));

    state.start_autonomous_turn();
    state.tool(
        &json!({ "toolCallId": "dangling", "title": "Run", "status": "in_progress" }),
        true,
        "antigravity",
    );
    assert_eq!(state.schedule_autonomous_settle(Some("tool_call")), None);
    let fallback = state
        .schedule_autonomous_settle(Some("usage_update"))
        .unwrap();
    assert_eq!(fallback.1, Duration::from_millis(100));
}
