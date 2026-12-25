use super::*;

#[test]
fn projected_output_respects_decoded_bytes_status_and_expansion() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE thread_items(thread_id TEXT,rollout_ordinal INTEGER,item_json TEXT,turn_id TEXT,started_at_ms INTEGER,created_at_ms INTEGER,completed_at_ms INTEGER)").unwrap();
    for (status, text, expected) in [
        ("completed", "x".repeat(8192), false),
        ("completed", "x".repeat(8193), true),
        ("failed", "一".repeat(2800), true),
        ("inProgress", "x".repeat(9000), false),
        ("completed", "\\n".repeat(3500), false),
        ("completed", "\n".repeat(9000), false),
        ("completed", "x\n".repeat(5000), true),
        ("completed", "x\n".repeat(4000), false),
    ] {
        let raw=json!({"id":"tool","type":"commandExecution","status":status,"aggregatedOutput":text,"command":"test","exitCode":0}).to_string();
        conn.execute("DELETE FROM thread_items", []).unwrap();
        conn.execute(
            "INSERT INTO thread_items VALUES ('s',5,?1,'t',NULL,123,456)",
            [&raw],
        )
        .unwrap();
        let page = read_projection_page(&conn, "s", u64::MAX, 1, true).unwrap();
        let full = read_projection_page(&conn, "s", u64::MAX, 1, false).unwrap();
        let ItemKind::ToolCall(tool) = &page.items[0].kind else {
            panic!()
        };
        let ToolContent::Terminal {
            output_deferred,
            output,
            ..
        } = &tool.content[0]
        else {
            panic!()
        };
        assert_eq!(*output_deferred, expected.then_some(true));
        assert_eq!(
            output,
            if expected || text.trim().is_empty() {
                ""
            } else {
                &text
            }
        );
        assert_eq!(tool.input.as_ref().unwrap()["completedAtMs"], 456);
        assert_eq!(
            page.items[0],
            crate::transcript::page::page_item(&full.items[0])
        );
        if expected {
            assert!(can_skip_output(&serde_json::to_string(&text).unwrap()));
        }
    }
}

#[test]
fn projection_pages_keep_sparse_ordinals_and_skip_unsupported_items() {
    let root = tempfile::tempdir().unwrap();
    let conn = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
    seed_sparse_items(&conn);
    let page = ProjectionCache::default()
        .whole_page(root.path(), "session", u64::MAX, 2, false)
        .unwrap()
        .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.ordinal)
            .collect::<Vec<_>>(),
        [10, 11]
    );
    assert!(page.has_more);
    let previous = ProjectionCache::default()
        .whole_page(root.path(), "session", page.items[0].ordinal, 2, false)
        .unwrap()
        .unwrap();
    assert_eq!(previous.items[0].ordinal, 4);
    assert!(!previous.has_more);
    append_search_cases(&conn);
    let page = ProjectionCache::default()
        .whole_page(root.path(), "session", u64::MAX, 2, false)
        .unwrap()
        .unwrap();
    let ItemKind::UserMessage { content, .. } = &page.items[0].kind else {
        panic!("expected a user message");
    };
    assert!(
        matches!(&content[1], ContentBlock::Image { mime_type, data: Some(data), uri: None }
            if mime_type == "image/png" && data == "aW1hZ2U=")
    );
    let visit = ProjectionCache::default()
        .find_whole(root.path(), "session", "answer\näö")
        .unwrap()
        .unwrap();
    assert_eq!(visit.matches.len(), 1);
    assert_eq!(visit.matches[0].item_id, "user");
    assert_eq!(visit.matches[0].ordinal, 22);
    let visit = ProjectionCache::default()
        .find_whole(root.path(), "session", "Äö")
        .unwrap()
        .unwrap();
    assert_eq!(visit.matches.len(), 2);
    assert_eq!(visit.matches[1].item_id, "answer");
    assert_eq!(visit.matches[1].count, 2);
}

fn seed_sparse_items(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER,
            PRIMARY KEY(thread_id,rollout_ordinal)
        )",
    )
    .unwrap();
    for (ordinal, kind) in [
        (3, "agentMessage"),
        (5, "unknown"),
        (9, "agentMessage"),
        (10, "agentMessage"),
    ] {
        conn.execute(
            "INSERT INTO thread_items VALUES ('session', ?1, ?2, 'turn', NULL, 10, NULL)",
            (
                ordinal,
                json!({"id": format!("item-{ordinal}"), "type": kind, "text": "answer"})
                    .to_string(),
            ),
        )
        .unwrap();
    }
}

fn append_search_cases(conn: &Connection) {
    for (ordinal, item) in [
        (
            20,
            json!({"id": "output", "type": "commandExecution", "aggregatedOutput": "ANSWER".repeat(2048)}),
        ),
        (
            21,
            json!({"id": "user", "type": "userMessage", "content": [
                {"text": "ANSWER"}, {"type": "image", "url": "data:image/png;base64,aW1hZ2U="}, {"text": "ÄÖ"},
            ]}),
        ),
        (
            22,
            json!({"id": "answer", "type": "agentMessage", "text": "ÄÖ äö"}),
        ),
    ] {
        conn.execute(
            "INSERT INTO thread_items VALUES ('session', ?1, ?2, 'turn', NULL, 10, NULL)",
            (ordinal, item.to_string()),
        )
        .unwrap();
    }
}

#[test]
fn typed_projection_find_reads_messages_and_untyped_rows_and_folds_like_lowercase() {
    let root = tempfile::tempdir().unwrap();
    let conn = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
    conn.execute_batch(
            "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, item_type TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(thread_id,rollout_ordinal)
        )",
        )
        .unwrap();
    for (ordinal, kind, stored, text) in [
        (1, "agentMessage", "agentMessage", "会话 Ä \u{212A}ey"),
        (2, "commandExecution", "commandExecution", "key"),
        (3, "agentMessage", "", "KEY \u{130}tem"),
        (4, "userMessage", "userMessage", "ÄÖ key"),
    ] {
        let item = if kind == "userMessage" {
            json!({"id": format!("item-{ordinal}"), "type": kind, "content": [{"text": text}]})
        } else {
            json!({"id": format!("item-{ordinal}"), "type": kind, "text": text, "aggregatedOutput": text})
        };
        conn.execute(
            "INSERT INTO thread_items VALUES ('session', ?1, ?2, ?3)",
            (ordinal, item.to_string(), stored),
        )
        .unwrap();
    }
    let cache = ProjectionCache::default();
    let ordinals = |query: &str| {
        cache
            .find_whole(root.path(), "session", query)
            .unwrap()
            .unwrap()
            .matches
            .into_iter()
            .map(|found| (found.ordinal, found.count))
            .collect::<Vec<_>>()
    };
    // The Kelvin sign lowercases to an ASCII k; a command's output is never a message.
    assert_eq!(ordinals("key"), [(2, 1), (4, 1), (5, 1)]);
    assert_eq!(ordinals("i\u{307}tem"), [(4, 1)]);
    assert_eq!(ordinals("item"), Vec::<(u64, u32)>::new());
    assert_eq!(ordinals("ä"), [(2, 1), (5, 1)]);
}

#[test]
fn native_exec_state_and_rollout_preserve_explicit_completion_metadata() {
    let root = tempfile::tempdir().unwrap();
    let id = "20000000-0000-4000-8000-000000000002";
    let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(include_str!(
            "../../../../../tests/fixtures/codex_state.sql"
        ))
        .unwrap();
    drop(state);
    let sessions = root.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    fs::write(
        sessions.join(format!("rollout-2027-01-15T08-00-00-{id}.jsonl")),
        include_str!("../../../../../tests/fixtures/codex_rollout.jsonl"),
    )
    .unwrap();

    let inventory = inventory(root.path(), false).unwrap();
    assert!(inventory.authoritative && inventory.errors.is_empty());
    assert_eq!(inventory.files.len(), 1);
    let record = inventory.files[id].record.as_ref().unwrap();
    assert_eq!(record.source, ThreadSource::Exec);
    assert!(record.internal);
    assert_eq!(record.updated_at, 1_800_000_003_456);
    let transcript = fallback(root.path(), id, None, false).unwrap().unwrap();
    let [user, answer, first, second] = transcript.items.as_slice() else {
        panic!("expected the two native completion events");
    };
    assert_eq!(first.turn_id, user.turn_id);
    assert_eq!(first.turn_id, answer.turn_id);
    assert!(matches!(&answer.kind, ItemKind::AgentMessage { text, .. } if text == "Plum."));
    assert!(matches!(
        &first.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            duration_ms: Some(3222),
            usage: Some(TokenUsage {
                input: Some(12),
                output: Some(3),
                ..
            }),
        }
    ));
    assert!(matches!(
        &second.kind,
        ItemKind::TurnEnd {
            duration_ms: None,
            usage: None,
            ..
        }
    ));
}

#[test]
fn typed_projection_reads_skip_rows_whose_type_maps_to_no_item() {
    let conn = Connection::open_in_memory().unwrap();
    let schema = "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER{typed},
            PRIMARY KEY(thread_id,rollout_ordinal)
        )";
    let message = |id: &str| json!({"id": id, "type": "agentMessage", "text": id}).to_string();
    let read = |conn: &Connection| {
        read_projection(conn, "session")
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>()
    };
    conn.execute_batch(&schema.replace("{typed}", ", item_type TEXT NOT NULL DEFAULT ''"))
        .unwrap();
    // A row's column type decides, so a message stored as a pause proves the row was not read;
    // untyped rows are parsed as before.
    for (ordinal, id, kind) in [
        (1, "typed", "agentMessage"),
        (2, "skipped", "sleep"),
        (3, "untyped", ""),
    ] {
        conn.execute(
            "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id,item_type)
                 VALUES ('session', ?1, ?2, 'turn', ?3)",
            (ordinal, message(id), kind),
        )
        .unwrap();
    }
    assert_eq!(read(&conn), ["typed", "untyped"]);
    conn.execute_batch(&format!(
        "DROP TABLE thread_items; {}",
        schema.replace("{typed}", "")
    ))
    .unwrap();
    for (ordinal, id) in [(1, "typed"), (2, "skipped")] {
        conn.execute(
            "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id)
                 VALUES ('session', ?1, ?2, 'turn')",
            (ordinal, message(id)),
        )
        .unwrap();
    }
    assert_eq!(read(&conn), ["typed", "skipped"]);
}

#[test]
fn typed_projection_reads_return_the_same_transcript_as_reading_every_row() {
    let schema = "CREATE TABLE thread_items(
            thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT,
            started_at_ms INTEGER, created_at_ms INTEGER, completed_at_ms INTEGER{typed},
            PRIMARY KEY(thread_id,rollout_ordinal)
        )";
    let rows = projection_rows();
    let read = |typed: &str| {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&schema.replace("{typed}", typed))
            .unwrap();
        for (ordinal, row) in rows.iter().enumerate() {
            let ordinal = i64::try_from(ordinal).unwrap();
            conn.execute(
                "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id,
                         started_at_ms,completed_at_ms)
                     VALUES ('session', ?1, ?2, 'turn', ?3, ?4)",
                (ordinal, row.to_string(), 1_000 + ordinal, 2_000 + ordinal),
            )
            .unwrap();
            if !typed.is_empty() {
                conn.execute(
                    "UPDATE thread_items SET item_type=?2 WHERE rollout_ordinal=?1",
                    (ordinal, row["type"].as_str()),
                )
                .unwrap();
            }
        }
        conn.execute(
            "INSERT INTO thread_items(thread_id,rollout_ordinal,item_json,turn_id)
                 VALUES ('session', 100, 'not json', 'turn')",
            [],
        )
        .unwrap();
        let items = read_projection(&conn, "session").unwrap().items;
        let mut before = u64::MAX;
        let mut ids = Vec::new();
        loop {
            let page = read_projection_page(&conn, "session", before, 3, true).unwrap();
            ids.extend(page.items.iter().rev().map(|item| item.id.clone()));
            if !page.has_more {
                break;
            }
            let next = page.items.first().unwrap().ordinal;
            assert!(next < before);
            before = next;
        }
        assert!(ids.iter().rev().eq(items.iter().map(|item| &item.id)));
        items
    };
    let every_row = read("");
    assert!(every_row.len() >= 6, "{every_row:?}");
    assert_eq!(read(", item_type TEXT"), every_row);
    assert_eq!(read(", item_type TEXT NOT NULL DEFAULT ''"), every_row);
}

fn projection_rows() -> Vec<serde_json::Value> {
    vec![
        json!({"id": "u", "type": "userMessage", "content": [{"type": "text", "text": "hi"}]}),
        json!({"id": "m", "type": "mcpToolCall", "server": "s", "tool": "t", "result": "x"}),
        json!({"id": "a", "type": "agentMessage", "text": "answer"}),
        json!({"id": "blank", "type": "agentMessage", "text": " "}),
        json!({"id": "r", "type": "reasoning", "summary": ["think"]}),
        json!({"id": "img", "type": "imageGeneration", "result": "base64"}),
        json!({"id": "w", "type": "webSearch", "query": "q"}),
        json!({"id": "c", "type": "commandExecution", "command": "ls", "status": "failed",
                "aggregatedOutput": "out", "exitCode": 2}),
        json!({"id": "col", "type": "collabAgentToolCall", "tool": "spawn",
                "receiverThreadIds": ["t2"]}),
        json!({"id": "s", "type": "subAgentActivity", "kind": "started",
                "agentThreadId": "t2"}),
        json!({"id": "f", "type": "fileChange", "status": "completed",
                "changes": [{"path": "a.txt", "kind": {"type": "add"}, "diff": "x"}]}),
        json!({"id": "pending", "type": "fileChange", "status": "inProgress", "changes": []}),
        json!({"id": "F", "type": "FileChange", "changes": []}),
        json!({"id": "plan", "type": "plan", "text": "steps"}),
        json!({"type": "agentMessage", "text": "no id"}),
    ]
}
