use super::*;
#[test]
fn question_card_preserves_custom_and_multiple_answers() {
    let mut state = State::default();
    state.permission(
        "q",
        &json!({"tool_name":"AskUserQuestion","tool_use_id":"tool",
        "input":{"questions":[{"question":"Which?","options":[{"label":"One"}]},
            {"question":"Anything else?","multiSelect":true,"options":[{"label":"Two"}]}]}}),
        &mut vec![],
    );
    let request = &state.permissions["q"];
    let answer = |values: Vec<String>| RequestResolution::Answered {
        answers: BTreeMap::from([
            ("Which?".into(), values),
            ("Anything else?".into(), vec!["Two".into(), "补充".into()]),
        ]),
    };
    assert!(
        request
            .answer(&answer(vec!["One".into(), "custom".into()]))
            .is_err()
    );
    let payload = request.answer(&answer(vec!["自行回答".into()])).unwrap();
    assert_eq!(
        payload["updatedInput"]["answers"],
        json!({"Which?":"自行回答","Anything else?":"Two, 补充"})
    );
    assert_eq!(
        request.answer(&RequestResolution::Cancelled).unwrap()["behavior"],
        "deny"
    );
}

#[test]
fn picker_uses_native_effort_and_resolves_model_descriptions() {
    let mut state = State {
        model: "default".into(),
        initialize: json!({"models":[
            {"value":"fable","resolvedModel":"claude-fable-5-2","displayName":"Fable","description":"Hard tasks","supportsFastMode":true,"supportedEffortLevels":["low","high","max"]},
            {"value":"opus","resolvedModel":"claude-opus-5-5","description":"Opus 5.5 · Work","supportedEffortLevels":["low","medium","high"]},
            {"value":"other","supportsEffort":false,"supportedEffortLevels":["high"]}
        ]}),
        ..State::default()
    };
    state.apply_settings(
        &json!({"applied":{"model":"claude-fable-5-2","effort":"max","ultracode":false}}),
    );
    let current = state.options();
    assert_eq!(current[0].current_value, "fable");
    assert_eq!(
        current[0].choices[0].description.as_deref(),
        Some("Fable 5.2 · Hard tasks")
    );
    assert_eq!(
        current[0].choices[1].description.as_deref(),
        Some("Opus 5.5 · Work")
    );
    assert_eq!(current[1].current_value, "max");
    assert!(
        current
            .iter()
            .any(|o| o.id == "ultracode" && o.current_value == "false")
    );
    let select = |value: &str| state.options_for(&BTreeMap::from([("model".into(), value.into())]));
    let opus = select("opus");
    assert_eq!(opus[1].current_value, "medium");
    assert!(!opus.iter().any(|o| o.id == "speed"));
    assert!(!select("other").iter().any(|o| o.id == "effort"));
    assert!(ultracode("yes").is_err());
}
#[test]
fn the_default_model_shows_as_the_alias_of_the_same_model() {
    let models = |state: &State| {
        let option = state
            .options()
            .into_iter()
            .find(|option| option.id == "model")
            .unwrap();
        let values: Vec<_> = option.choices.into_iter().map(|c| c.value).collect();
        (option.current_value, values)
    };
    let mut state = State {
        model: "default".into(),
        initialize: serde_json::json!({"models": [
            {"value": "default", "displayName": "Default (recommended)",
                "resolvedModel": "claude-opus-5-5"},
            {"value": "opus", "displayName": "Opus", "resolvedModel": "claude-opus-5-5"},
            {"value": "sonnet", "displayName": "Sonnet", "resolvedModel": "claude-sonnet-5-5"},
        ]}),
        ..State::default()
    };
    assert_eq!(
        models(&state),
        ("opus".into(), vec!["opus".into(), "sonnet".into()])
    );
    state.model = "claude-opus-5-5".into();
    assert_eq!(
        models(&state).0,
        "opus",
        "the model Claude reports at start"
    );
    state.model = "sonnet".into();
    assert_eq!(models(&state).0, "sonnet");
    state.initialize["models"][1]["resolvedModel"] = "claude-opus-5-1".into();
    state.model = "default".into();
    assert_eq!(
        models(&state),
        (
            "default".into(),
            vec!["default".into(), "opus".into(), "sonnet".into()]
        ),
        "a default no alias names stays listed"
    );
}

#[test]
fn the_default_model_is_named_by_the_model_it_currently_uses() {
    let resolved = json!({"value":"default","displayName":"Default (recommended)",
            "resolvedModel":"claude-opus-5-5[1m]","description":"Most capable"});
    assert_eq!(model_name(&resolved, "default"), "Opus 5.5 (default)");
    assert_eq!(
        model_family("claude-sonnet-4-5-20250929").unwrap(),
        "Sonnet 4.5"
    );
    assert_eq!(model_family("gpt-5"), None);
    let model_name = |value, display: Option<&str>, description: Option<&str>| {
        let model = json!({"value":value,"displayName":display,"description":description});
        model_name(&model, value)
    };
    let described = Some("Use the default model (currently Opus 5.5) · $5/$25 per Mtok");
    let name = model_name("default", Some("Default (recommended)"), described);
    assert_eq!(name, "Opus 5.5 (default)");
    let name = model_name(
        "default",
        Some("Default (recommended)"),
        Some("Org default"),
    );
    assert_eq!(name, "Default (recommended)");
    assert_eq!(model_name("sonnet", Some("Sonnet"), described), "Sonnet");
    assert_eq!(model_name("haiku", None, None), "haiku");
}
fn timed(s: &mut State, event: Value, now: Instant) {
    s.time_output(
        &json!({"type":"stream_event","event":event}),
        now,
        &mut Vec::new(),
    );
}
fn begin(s: &mut State, count: Option<u64>, now: Instant) {
    timed(
        s,
        json!({"type":"message_start","message":{"id":format!("message-{}",s.output_messages.len()),"usage":{"output_tokens":count}}}),
        now,
    );
}
#[test]
fn steer_abort_waits_for_the_continuation_and_counts_both_parts_once() {
    for reason in ["aborted_streaming", "aborted_tools"] {
        let mut s = State::default();
        s.prompts.extend(["first".into(), "guide".into()]);
        s.managed_prompts.insert("first".into());
        let mut events = Vec::new();
        s.result(
            &json!({"terminal_reason":reason,"user_message_uuid":"first","is_error":true,
            "duration_ms":35,"usage":{"input_tokens":7,"output_tokens":3}}),
            &mut events,
        );
        assert!(events.is_empty());
        assert_eq!(s.status(), ThreadStatus::Running);
        s.match_prompt(&json!({"type":"user","uuid":"guide","isReplay":true}));
        s.result(
            &json!({"terminal_reason":"completed","subtype":"success","user_message_uuid":"guide",
            "duration_ms":42,"usage":{"input_tokens":5,"output_tokens":4}}),
            &mut events,
        );
        assert_eq!(s.status(), ThreadStatus::Idle);
        assert_eq!(s.usage.last_turn.as_ref().unwrap().input, Some(12));
        assert_eq!(s.usage.last_turn.as_ref().unwrap().output, Some(7));
        assert!(
            events
                .iter()
                .any(|e| matches!(e,SessionEvent::TurnBreakdown {prompt,..} if prompt=="first"))
        );
        assert!(events.iter().any(|e| matches!(e,SessionEvent::Item(item) if matches!(item.kind,ItemKind::TurnEnd {duration_ms:Some(77), ..}))));
    }
}
#[test]
fn a_message_that_waits_stays_behind_the_users() {
    let mut s = State::default();
    s.prompts
        .extend(["first".into(), "news".into(), "guide".into()]);
    s.waiting.insert("news".into());
    // Claude takes the user's words up at once, and the news after the next step or in a turn.
    s.match_prompt(&json!({"type":"user","uuid":"guide","isReplay":true}));
    assert_eq!(s.prompts, ["first", "news"]);
    s.result(&json!({"subtype":"success"}), &mut Vec::new());
    assert_eq!(s.status(), ThreadStatus::Running);
    s.match_prompt(&json!({"type":"user","uuid":"news","isReplay":true}));
    s.result(&json!({"subtype":"success"}), &mut Vec::new());
    assert_eq!(s.status(), ThreadStatus::Idle);

    s.prompts.extend(["second".into(), "news".into()]);
    s.waiting.insert("news".into());
    s.match_prompt(&json!({"type":"user","uuid":"news","isReplay":true}));
    assert_eq!(s.prompts, ["second"]);
    assert!(s.waiting.is_empty());
}
#[test]
fn managed_result_uses_child_deltas_and_last_main_context_only() {
    let mut s = State::default();
    let mut events = Vec::new();
    for (id, total) in [("t1", 10), ("t2", 20)] {
        s.prompts.push_back(id.into());
        s.managed_prompts.insert(id.into());
        s.last_request = Some(TokenUsage {
            input: Some(4),
            output: Some(1),
            ..Default::default()
        });
        events.clear();
        s.result(&json!({"subtype":"success","usage":{"input_tokens":9,"output_tokens":2},
                "modelUsage":{"main":{"inputTokens":total,"outputTokens":total/5},
                "child":{"inputTokens":total*2,"cacheReadInputTokens":total,"outputTokens":total/2}}}),&mut events);
        assert_eq!(s.usage.last_turn.as_ref().unwrap().context_used, Some(5));

        let models = events
            .iter()
            .find_map(|e| match e {
                SessionEvent::TurnBreakdown { models, .. } => Some(models),
                _ => None,
            })
            .unwrap();
        if id == "t1" {
            assert!(models.is_empty());
            continue;
        }
        assert_eq!(models["child"].input, Some(30));
        assert_eq!(models["child"].output, Some(5));
        assert_eq!(models["main"].input, Some(10));
    }
    let (_, delta) = s.model_deltas(&json!({"main":{"inputTokens":1,"outputTokens":1}}));
    assert!(delta.is_empty());
    let (_, delta) = s.model_deltas(&json!({"main":{"inputTokens":3,"outputTokens":2}}));
    assert_eq!(delta["main"].input, Some(2));
}
#[test]
fn output_on_error_only_confirms_managed_prompts() {
    for managed in [false, true] {
        let mut s = State::default();
        s.prompts.push_back("id".into());
        if managed {
            s.managed_prompts.insert("id".into());
        }
        let mut events = Vec::new();
        s.result(
            &json!({"subtype":"error","usage":{"output_tokens":8}}),
            &mut events,
        );
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::TurnConfirmed { .. })),
            managed
        );
    }
}
#[test]
fn output_counter_subtracts_initial_usage_and_ignores_duplicate_metadata_tail() {
    let mut s = State::default();
    s.prompts.push_back("turn".into());
    let now = Instant::now();
    begin(&mut s, Some(17), now);
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":117}}),
        now + Duration::from_secs(2),
    );
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":117}}),
        now + Duration::from_secs(8),
    );
    timed(
        &mut s,
        json!({"type":"message_stop"}),
        now + Duration::from_secs(12),
    );
    let speed = s.usage.output_speed.unwrap();
    assert_eq!((speed.tokens, speed.per_second()), (100, Some(50.)));
    assert_eq!(
        speed.basis,
        Some(arco_proto::OutputSpeedBasis::CounterWindow)
    );
    begin(&mut s, Some(7), now + Duration::from_secs(20));
    assert!(s.usage.output_speed.is_none());
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":57}}),
        now + Duration::from_secs(22),
    );
    timed(
        &mut s,
        json!({"type":"message_stop"}),
        now + Duration::from_secs(25),
    );
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(25.));
}
#[test]
fn starts_seen_while_cancelled_cannot_be_replayed_in_the_next_turn() {
    let now = Instant::now();
    let mut s = State::default();
    s.prompts.push_back("a".into());
    s.interrupted = true;
    let start = json!({"type":"message_start","message":{"id":"cancelled-message","usage":{"output_tokens":17}}});
    timed(&mut s, start.clone(), now);
    assert!(s.request_timing.is_none());
    s.prompts.pop_front();
    s.prompts.push_back("b".into());
    s.interrupted = false;
    timed(&mut s, start, now + Duration::from_secs(1));
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":117}}),
        now + Duration::from_secs(2),
    );
    timed(
        &mut s,
        json!({"type":"message_stop"}),
        now + Duration::from_secs(3),
    );
    assert!(s.usage.output_speed.is_none());
}
#[test]
fn completed_message_replay_cannot_create_a_new_fast_sample() {
    let mut s = State::default();
    s.prompts.push_back("turn".into());
    let now = Instant::now();
    let start =
        json!({"type":"message_start","message":{"id":"replayed","usage":{"output_tokens":17}}});
    for (a, b) in [(0, 2), (10, 11)] {
        timed(&mut s, start.clone(), now + Duration::from_secs(a));
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":117}}),
            now + Duration::from_secs(b),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(b),
        );
        if a == 0 {
            assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(50.));
        } else {
            assert!(s.usage.output_speed.is_none());
        }
    }
}
#[test]
fn unknown_or_regressing_counters_and_overlapping_starts_are_not_guessed() {
    let now = Instant::now();
    for case in 0..3 {
        let mut s = State::default();
        s.prompts.push_back("turn".into());
        begin(&mut s, (case != 0).then_some(17), now);
        if case == 2 {
            begin(&mut s, Some(17), now + Duration::from_secs(1));
        }
        if case == 1 {
            timed(
                &mut s,
                json!({"type":"message_delta","usage":{"output_tokens":10}}),
                now + Duration::from_secs(1),
            );
        }
        timed(
            &mut s,
            json!({"type":"message_delta","usage":{"output_tokens":117}}),
            now + Duration::from_secs(2),
        );
        timed(
            &mut s,
            json!({"type":"message_stop"}),
            now + Duration::from_secs(3),
        );
        assert!(s.usage.output_speed.is_none(), "case {case}");
    }
}
#[test]
fn child_lane_counters_and_late_stops_cannot_cross_turn_ownership() {
    let mut s = State::default();
    s.prompts.push_back("a".into());
    let now = Instant::now();
    begin(&mut s, Some(1), now);
    s.time_output(&json!({"parent_tool_use_id":"tool","event":{"type":"message_delta","usage":{"output_tokens":9999}}}),now+Duration::from_secs(1),&mut Vec::new());
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":101}}),
        now + Duration::from_secs(2),
    );
    s.prompts.pop_front();
    s.prompts.push_back("b".into());
    timed(
        &mut s,
        json!({"type":"message_stop"}),
        now + Duration::from_secs(3),
    );
    assert!(s.usage.output_speed.is_none());
    begin(&mut s, Some(1), now + Duration::from_secs(4));
    s.interrupted = true;
    timed(
        &mut s,
        json!({"type":"message_delta","usage":{"output_tokens":101}}),
        now + Duration::from_secs(5),
    );
    timed(
        &mut s,
        json!({"type":"message_stop"}),
        now + Duration::from_secs(6),
    );
    assert!(s.usage.output_speed.is_none());
}

#[test]
fn rate_limit_reads_every_unified_window() {
    let row = serde_json::from_str(include_str!("../../tests/fixtures/rate_limit.json")).unwrap();
    let mut state = State::default();
    let mut events = Vec::new();
    state.rate_limit(&row, &mut events);
    assert_eq!(events.len(), 1);
    let limits: Vec<_> = state
        .usage
        .rate_limits
        .iter()
        .map(|limit| {
            (
                limit.label.as_str(),
                limit.used_percent.round() as i64,
                limit.resets_at,
            )
        })
        .collect();
    assert_eq!(
        limits,
        [
            ("five_hour", 18, Some(1_800_000_000_000)),
            ("seven_day", 74, Some(1_800_604_800_000))
        ]
    );
}

#[test]
fn speed_follows_the_model_and_claudes_fast_mode_report() {
    let speed = |state: &State, selected: &[(&str, &str)]| {
        let selected = selected
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        state
            .options_for(&selected)
            .into_iter()
            .find(|option| option.id == "speed")
            .map(|option| {
                let names: Vec<_> = option.choices.iter().map(|c| c.name.clone()).collect();
                (option.current_value, names)
            })
    };
    let mut state = State {
        model: "default".into(),
        initialize: serde_json::json!({
            "models": [
                {"value": "default", "supportsFastMode": true},
                {"value": "haiku"},
            ],
            "fast_mode_state": "off",
            "fast_mode_disabled_reason": "sdk_opt_in_required",
        }),
        ..State::default()
    };
    assert_eq!(
        speed(&state, &[]),
        Some((
            "standard".into(),
            vec!["Standard".into(), "Fast mode".into()]
        ))
    );
    assert_eq!(speed(&state, &[("speed", "fast")]).unwrap().0, "fast");
    assert_eq!(speed(&state, &[("model", "haiku")]), None);
    state.initialize["fast_mode_disabled_reason"] = "extra_usage_disabled".into();
    assert_eq!(speed(&state, &[]), None);
    state.speed = "fast".into();
    assert_eq!(
        speed(&state, &[]).unwrap().0,
        "fast",
        "a chosen Fast can be turned off"
    );
    check_speed_choices(&mut state);
    state.speed.clear();
    state.initialize["fast_mode_disabled_reason"] = serde_json::Value::Null;
    state.initialize["fast_mode_state"] = "on".into();
    assert_eq!(speed(&state, &[]).unwrap().0, "fast");
    assert!(fast("fast").unwrap());
    assert!(!fast("standard").unwrap());
    assert!(fast("max").is_err());
}

fn check_speed_choices(state: &mut crate::session::State) {
    let fast_choice = state
        .options()
        .into_iter()
        .find(|option| option.id == "speed")
        .unwrap()
        .choices
        .remove(1);
    assert_eq!(
        fast_choice.description.as_deref(),
        Some("Claude Code reports fast mode is unavailable (extra_usage_disabled)")
    );
    let mut events = Vec::new();
    state.result(
        &serde_json::json!({"type": "result", "subtype": "success", "fast_mode_state": "on"}),
        &mut events,
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SessionEvent::Options(options)
            if options.iter().any(|option| option.id == "speed"
                && option.choices[1].description.is_none())))
    );
}
#[test]
fn a_stop_hook_runs_after_the_answer_unless_it_sends_claude_back() {
    let after = |row: Value| {
        let mut events = Vec::new();
        ClaudeSession::apply_system(&mut State::default(), &row, &mut events);
        events.into_iter().find_map(|event| match event {
            SessionEvent::AfterAnswer(runs) => Some(runs),
            _ => None,
        })
    };
    let hook = |subtype: &str, more: Value| {
        let mut row = json!({"type":"system","subtype":subtype,"uuid":"row","hook_name":"Stop","hook_event":"Stop"});
        row.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        row
    };
    assert_eq!(
        after(hook("hook_started", json!({}))),
        Some(Some("Stop hook".into()))
    );
    for (more, back) in [
        (json!({"exit_code":0,"stdout":""}), false),
        (json!({"exit_code":1,"stdout":"","stderr":"failed"}), false),
        (
            json!({"exit_code":0,"stdout":"{\"systemMessage\":\"saved\"}"}),
            false,
        ),
        (json!({"exit_code":2,"stderr":"go on"}), true),
        (
            json!({"exit_code":0,"stdout":"{\"decision\":\"block\",\"reason\":\"go on\"}\n"}),
            true,
        ),
    ] {
        assert_eq!(after(hook("hook_response", more)), back.then_some(None));
    }
    // Hooks of other events, and those of a child, do not end the answer of this conversation.
    for more in [
        json!({"hook_event":"PreToolUse"}),
        json!({"parent_tool_use_id":"tool"}),
    ] {
        assert_eq!(after(hook("hook_started", more)), None);
    }
}

#[test]
fn unusable_rate_reports_each_window_shape_once() {
    let mut state = State::default();
    let mut events = Vec::new();
    for _ in 0..2 {
        for info in [
            serde_json::json!({"unifiedWindows":{"five_hour":{"utilization":"0.3"}}}),
            serde_json::json!({"unifiedWindows":[]}),
        ] {
            state.rate_limit(&serde_json::json!({"rate_limit_info":info}), &mut events);
        }
    }
    assert!(events.is_empty());
    let diagnostics = arco_agent_api::drift::drain();
    for shape in ["unifiedWindows", "invalid-unifiedWindows"] {
        let expected = format!("Native format drift: claude rate_limit_event ({shape})");
        assert_eq!(
            diagnostics
                .iter()
                .filter(|entry| **entry == expected)
                .count(),
            1
        );
    }
}

#[test]
fn an_approved_plan_ends_the_plan_mode_at_once() {
    let mut state = State {
        mode: "plan".into(),
        initialize: json!({"models": []}),
        ..State::default()
    };
    let mut report = |mode: &str| {
        let row = json!({"type":"system","subtype":"status","status":null,"permissionMode":mode});
        let mut events = Vec::new();
        ClaudeSession::apply_system(&mut state, &row, &mut events);
        events
    };
    assert!(report("plan").is_empty());
    let events = report("acceptEdits");
    let [SessionEvent::Options(options)] = events.as_slice() else {
        panic!("one report of the options, not {events:?}")
    };
    let mode = options.iter().find(|option| option.id == "mode").unwrap();
    assert_eq!(mode.current_value, "acceptEdits");
}

#[test]
fn child_text_shows_after_a_short_wait_even_if_claude_goes_on() {
    let mut state = State::default();
    let mut events = Vec::new();
    let child = |state: &mut State, event: Value| {
        let row = json!({"type":"stream_event","parent_tool_use_id":"call","event":event});
        state.timeline.stream(&row, &mut Vec::new());
    };
    let words = |text: &str| json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}});
    child(
        &mut state,
        json!({"type":"message_start","message":{"id":"api"}}),
    );
    child(
        &mut state,
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
    );
    child(&mut state, words("First"));
    let now = Instant::now();
    assert_eq!(state.late_text(None, now, &mut events), None);
    child(&mut state, words(" and more"));
    let due = state.late_text(None, now, &mut events).unwrap();
    assert_eq!(due, now + transport::TEXT_DELAY);
    // More text does not put it off.
    child(&mut state, words(" words"));
    let later = now + transport::TEXT_DELAY / 2;
    assert_eq!(state.late_text(Some(due), later, &mut events), Some(due));
    assert!(events.is_empty());
    assert_eq!(state.late_text(Some(due), due, &mut events), None);
    let [SessionEvent::Item(item)] = events.as_slice() else {
        panic!("one snapshot of the call, not {events:?}")
    };
    let ItemKind::ToolCall(call) = &item.kind else {
        panic!("the call that started the child")
    };
    assert_eq!(
        call.output.as_ref().unwrap()["subagentItems"][0]["kind"]["text"],
        "First and more words"
    );
}
