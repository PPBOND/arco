use super::*;

#[test]
fn reads_all_segments_of_a_compressed_rollout() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    for (clock, suffix, text) in [
        ("00-00-00", "", "first segment"),
        (
            "00-05-00",
            "_01a07cb2-cb63-7610-b7ff-ea388523104b",
            "second segment",
        ),
    ] {
        let path = sessions.join(format!("rollout-2026-09-07T{clock}-{id}{suffix}.jsonl.zst"));
        let body = if suffix.is_empty() {
            json!({"type": "event_msg", "payload": {"type": "user_message", "message": text}})
        } else {
            json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
                "type": "UserMessage", "id": "message", "content": [{"type": "text", "text": text}],
            }}})
        };
        let mut line = serde_json::to_vec(&body).unwrap();
        line.push(b'\n');
        let compressed = zstd::encode_all(line.as_slice(), 1).unwrap();
        fs::write(path, compressed).unwrap();
    }
    assert_eq!(inventory(root.path(), false).unwrap().files.len(), 1);
    let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
    assert_eq!(transcript.items.len(), 2);
    assert_ne!(transcript.items[0].id, transcript.items[1].id);
    let actual: Vec<_> = transcript
        .items
        .into_iter()
        .filter_map(|item| {
            let ItemKind::UserMessage { content } = item.kind else {
                return None;
            };
            match content.into_iter().next() {
                Some(ContentBlock::Text { text }) => Some(text),
                _ => None,
            }
        })
        .collect();
    assert_eq!(actual, ["first segment", "second segment"]);
}

#[test]
fn rollout_activity_uses_the_latest_native_timestamp_across_segments() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.jsonl");
    let second = root.path().join("second.jsonl.zst");
    fs::write(
            &first,
            concat!(
                r#"{"type":"session_meta","payload":{"timestamp":"2026-09-07T00:00:00Z","source":"cli"}}"#,
                "\n",
                r#"{"type":"event_msg","timestamp":"2026-09-07T00:01:00Z","payload":{"type":"user_message","message":"First prompt"}}"#,
                "\n",
            ),
        )
        .unwrap();
    let tail = concat!(
        r#"{"type":"event_msg","timestamp":"2026-09-07T00:05:00Z","payload":{"type":"task_complete"}}"#,
        "\n",
        r#"{"type":"event_msg","timestamp":"2026-09-07T00:04:00Z"}"#,
        "\n",
        r#"{"type":"metadata","payload":{"title":"Renamed"}}"#,
        "\n",
    );
    fs::write(&second, zstd::encode_all(tail.as_bytes(), 1).unwrap()).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let record = rollout_record(&[first.clone(), second], id.into())
        .unwrap()
        .unwrap();
    assert_eq!(record.title, "First prompt");
    assert_eq!(
        Some(record.updated_at),
        timestamp_text("2026-09-07T00:05:00Z")
    );

    fs::write(&first, "{\"type\":\"metadata\"}\n").unwrap();
    let record = rollout_record(std::slice::from_ref(&first), id.into())
        .unwrap()
        .unwrap();
    assert_eq!(record.updated_at, modified_ms(&first));
}

#[test]
fn aborted_rollout_turns_end_as_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    fs::write(
            sessions.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl")),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Stop me"}}
{"type":"event_msg","timestamp":"2026-09-07T00:00:05Z","payload":{"type":"turn_aborted","turn_id":"turn-one","reason":"interrupted"}}
"#,
        )
        .unwrap();
    let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
    let [_, end] = transcript.items.as_slice() else {
        panic!("expected a message and its end");
    };
    assert_eq!(end.turn_id.as_deref(), Some("turn-one"));
    assert!(matches!(
        end.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::Cancelled,
            ..
        }
    ));
}

#[test]
fn rollout_failure_is_a_terminal_error_not_a_successful_answer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    fs::write(
        &path,
        r#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"a"}}
{"type":"event_msg","payload":{"type":"turn_failed","turn_id":"a","duration_ms":3000}}"#,
    )
    .unwrap();
    let paths = std::slice::from_ref(&path);
    let matching = read_rollouts_for_projection(paths, "fixture", false, Some("a")).unwrap();
    assert!(matches!(
        matching.items[0].kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::Error,
            ..
        }
    ));
    assert!(
        read_rollouts_for_projection(paths, "fixture", false, Some("b"))
            .unwrap()
            .items
            .is_empty()
    );
    let transcript = read_rollouts(&[path], "fixture", true).unwrap();
    assert!(matches!(
        transcript.items.last().unwrap().kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::Error,
            duration_ms: Some(3000),
            ..
        }
    ));
}

#[test]
fn restores_only_measurable_completed_turns_in_both_rollout_readers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("usage.jsonl");
    let history = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":9000}}}}
{"type":"event_msg","payload":{"type":"task_started","turn_id":"a"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":9100}}}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"a","duration_ms":2000}}
"#;
    for include_items in [true, false] {
        let speed = |data: &str| {
            fs::write(&path, data).unwrap();
            read_rollouts(std::slice::from_ref(&path), "fixture", include_items)
                .unwrap()
                .usage
                .output_speed
        };
        let sample = speed(history).unwrap();
        assert_eq!(sample.per_second(), Some(50.));
        assert_eq!(
            sample.basis,
            Some(arco_proto::OutputSpeedBasis::TurnAverage)
        );
        assert!(speed(&history.replace("9100", "8900")).is_none());
        assert!(speed(&history.replace("2000", "0")).is_none());
        assert!(speed(&history.replace("task_complete", "turn_aborted")).is_none());
        assert!(speed(&history.replacen("\"a\"", "\"b\"", 1)).is_none());
        assert!(speed(history.split_once('\n').unwrap().1).is_none());
    }
}

#[test]
fn reads_latest_token_count_with_rollout_or_projection_items() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    fs::write(
            sessions.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl")),
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"rollout"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":9},"total_token_usage":{"input_tokens":9},"model_context_window":200000}}}
{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":42,"cached_input_tokens":12,"output_tokens":8,"reasoning_output_tokens":3,"total_tokens":50},"total_token_usage":{"input_tokens":100,"cached_input_tokens":24,"output_tokens":20,"reasoning_output_tokens":6,"total_tokens":120},"model_context_window":828400}}}
{"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{}}}
"#,
        )
        .unwrap();

    let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
    assert_eq!(transcript.items.len(), 1);
    assert_eq!(
        transcript.usage,
        ThreadUsage {
            last_turn: Some(TokenUsage {
                input: Some(42),
                cached_input: Some(12),
                output: Some(8),
                reasoning: Some(3),
                context_used: Some(50),
                context_window: Some(828_400),
            }),
            total: Some(TokenUsage {
                input: Some(100),
                cached_input: Some(24),
                output: Some(20),
                reasoning: Some(6),
                context_used: None,
                context_window: Some(828_400),
            }),
            rate_limits: Vec::new(),
            output_speed: None,
        }
    );

    let projection = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
    projection
        .execute_batch(
            "CREATE TABLE thread_items(thread_id, rollout_ordinal, item_json, turn_id,
             started_at_ms, created_at_ms, completed_at_ms)",
        )
        .unwrap();
    let item = json!({"id": "projected", "type": "agentMessage", "text": "from projection"});
    projection
        .execute(
            "INSERT INTO thread_items VALUES (?1,1,?2,'turn',NULL,0,NULL)",
            (id, item.to_string()),
        )
        .unwrap();
    let projected = fallback(root.path(), id, None, false).unwrap().unwrap();
    assert_eq!(projected.items[0].id, "projected");
    assert_eq!(projected.usage, transcript.usage);
}

#[test]
fn rollout_cursor_restarts_at_last_complete_line_and_rebuilds_on_truncate() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let dir = root.path().join("sessions");
    fs::create_dir(&dir).unwrap();
    let path = dir.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
    let header = json!({"type":"session_meta","payload":{"id":id,"source":"cli"}});
    let line = |text| json!({"type":"event_msg","payload":{"type":"agent_message","message":text}});
    fs::write(
        &path,
        format!("{header}\n{}\n{}", line("first"), line("second")),
    )
    .unwrap();
    let summary =
        crate::service::summary("codex", rollout_header(&path, id.into()).unwrap().unwrap());
    let read = |cursor| {
        read_tail(root.path(), &path, &summary, cursor)
            .unwrap()
            .unwrap()
    };
    let first = read(None);
    assert!(first.replace);
    assert_eq!(first.projection.messages.len(), 1);
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file).unwrap();
    drop(file);
    let next = read(Some(first.cursor));
    assert!(!next.replace);
    assert_eq!(next.projection.messages.len(), 1);
    assert_eq!(next.projection.messages[0].text, "second");
    assert_eq!(
        read_rollouts(std::slice::from_ref(&path), id, true)
            .unwrap()
            .items[1]
            .id,
        next.projection.messages[0].item_id
    );
    // An in-place, same-length rewrite can leave the bytes at the cursor unchanged.
    // Keep a longer unchanged suffix than the continuity anchor.
    let suffix = "z".repeat(400);
    let body = format!("{header}\n{}\n{}\n", line("old"), line(&suffix));
    fs::write(&path, &body).unwrap();
    let original = read(None);
    fs::write(&path, body.replace("old", "NEW")).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(123456))
        .unwrap();
    drop(file);
    let rewrite = read(Some(original.cursor));
    assert!(rewrite.replace);
    assert!(rewrite.projection.messages.iter().any(|m| m.text == "NEW"));
    fs::write(&path, format!("{header}\n{}\n", line("new"))).unwrap();
    let replaced = read(Some(next.cursor));
    assert!(replaced.replace);
    assert_eq!(replaced.projection.messages.len(), 1);
    assert_eq!(replaced.projection.messages[0].text, "new");
}
