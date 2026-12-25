use super::*;

fn profiles(roots: &[PathBuf]) -> Result<Inventory> {
    super::super::super::inventory("codex", roots, &Default::default())
}

#[test]
fn old_state_times_retain_precision_even_for_whole_millisecond_seconds() {
    let db = Connection::open_in_memory().unwrap();
    for (value, expected) in [("NULL", "seconds:"), ("1000", "")] {
        db.query_row(
            &format!("SELECT 1 AS created_at, {value} AS created_at_ms"),
            [],
            |row| {
                assert_eq!(creation_precision(row), expected);
                assert_eq!(times(row, "created_at_ms", "created_at"), Some(1000));
                Ok(())
            },
        )
        .unwrap();
    }
}

#[test]
fn imports_only_present_local_coding_catalog_rows() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("catalog.db");
    let catalog = Connection::open(&path).unwrap();
    catalog
        .execute_batch(
            "CREATE TABLE local_thread_catalog(thread_id, display_title, source_created_at,
             source_updated_at, cwd, host_id, source_kind, missing_candidate);
             INSERT INTO local_thread_catalog VALUES
                ('local','Local',1.0,2.0,'/project','local','cli',0),
                ('local-web','Web',1.0,2.0,NULL,'local','chatgpt',0),
                ('web','Web',1.0,2.0,NULL,'chatgpt','chatgpt',0),
                ('remote','Remote',1.0,2.0,'/private/tmp/arco-probe','remote-control:mac','cli',0),
                ('missing','Missing',1.0,2.0,NULL,'local','cli',1)",
        )
        .unwrap();
    let mut files = HashMap::new();
    read_catalog(&path, &mut files).unwrap();
    assert_eq!(files.len(), 1);
    let record = files["local"].record.as_ref().unwrap();
    assert_eq!(record.source, ThreadSource::Desktop);
    assert_eq!(record.cwd.as_deref(), Some(Path::new("/project")));
    assert!(!record.resumable);
}

#[test]
fn projection_spans_group_unindexed_turns_and_distinguish_homes() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = [tmp.path().join("a"), tmp.path().join("b")];
    for root in &roots {
        fs::create_dir(root).unwrap();
        fs::write(root.join("thread_history_9.sqlite"), "older").unwrap();
        let history = Connection::open(root.join("thread_history_10.sqlite")).unwrap();
        history
            .execute_batch(
                "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
                     CREATE TABLE thread_turns(thread_id, started_at, completed_at);
                     WITH RECURSIVE ids(i) AS (
                        VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<1024
                     ) INSERT INTO thread_history_projection_state SELECT 'id-'||i, i FROM ids;
                     INSERT INTO thread_turns SELECT thread_id, 10, 20
                        FROM thread_history_projection_state;
                     INSERT INTO thread_turns VALUES ('id-1', 5, 8), ('id-1', 25, NULL),
                        ('orphan', 1, 2);
                     INSERT INTO thread_history_projection_state VALUES ('empty', 5);",
            )
            .unwrap();
    }
    let first = profiles(&roots).unwrap();
    assert!(first.errors.is_empty());
    assert_eq!(first.files.len(), 1024);
    let record = first.files["id-1"].record.as_ref().unwrap();
    assert_eq!(record.created_at, Some(5));
    assert_eq!(record.updated_at, 25);
    assert!(!first.files.contains_key("empty"));
    assert!(!first.files.contains_key("orphan"));
    let other = profiles(&roots[1..]).unwrap();
    assert_ne!(first.files["id-1"].mark, other.files["id-1"].mark);
}

#[test]
fn codex_profile_does_not_follow_a_copied_rollout_path_into_another_home() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("profile");
    fs::create_dir(&root).unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let external = tmp
        .path()
        .join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
    fs::write(
        &external,
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"external"}}"#,
    )
    .unwrap();
    let state = Connection::open(root.join("state_5.sqlite")).unwrap();
    state
        .execute_batch("CREATE TABLE threads(id, source, rollout_path)")
        .unwrap();
    state
        .execute(
            "INSERT INTO threads VALUES (?1, 'cli', ?2)",
            (id, external.to_str().unwrap()),
        )
        .unwrap();
    assert!(inventory(&root, true).unwrap().files[id].paths.is_empty());
    assert!(fallback(&root, id, None, true).unwrap().is_none());
    assert_eq!(
        inventory(&root, false).unwrap().files[id].paths,
        vec![external]
    );
}

#[test]
fn missing_state_rollout_is_a_cached_miss_until_the_next_inventory() {
    let root = tempfile::tempdir().unwrap();
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let path = root
        .path()
        .join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
    let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch("CREATE TABLE threads(id, source, rollout_path)")
        .unwrap();
    state
        .execute(
            "INSERT INTO threads VALUES (?1, 'cli', ?2)",
            (id, path.to_str().unwrap()),
        )
        .unwrap();
    let first = inventory(root.path(), false).unwrap();
    assert!(first.files[id].paths.is_empty());
    fs::write(
        &path,
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"new"}}"#,
    )
    .unwrap();
    assert!(
        fallback(root.path(), id, Some(Vec::new()), false)
            .unwrap()
            .is_none()
    );
    let next = inventory(root.path(), false).unwrap();
    assert_eq!(next.files[id].paths, vec![path]);
    assert_ne!(first.files[id].mark, next.files[id].mark);
    assert!(fallback(root.path(), id, None, false).unwrap().is_some());
}

#[test]
fn cancelled_database_discovery_cannot_become_a_missing_profile() {
    let root = tempfile::tempdir().unwrap();
    let token = arco_agent_api::blocking::Cancellation::default();
    token.scope(|| {
        token.cancel();
        assert!(databases(root.path()).is_err());
        assert!(
            ProjectionCache::default()
                .find_whole(root.path(), "missing", "test")
                .is_err()
        );
    });
}

#[test]
fn codex_child_task_labels_survive_state_and_rollout_discovery() {
    let root = tempfile::tempdir().unwrap();
    let state = Connection::open(root.path().join("state_1.sqlite")).unwrap();
    state
        .execute_batch("CREATE TABLE threads(id, source, agent_path, name);")
        .unwrap();
    let source = json!({"subagent":{"thread_spawn":{"parent_thread_id":"p","agent_path":"/root/drive_relay","agent_role":"reviewer","agent_nickname":"Ada"}}});
    state.execute("INSERT INTO threads VALUES ('child',?1,NULL,NULL),('renamed',?1,NULL,'My title'),('other',?1,'/root/mobile',NULL)", [source.to_string()]).unwrap();
    let result = inventory(root.path(), false).unwrap();
    let title = |id: &str| result.files[id].record.as_ref().unwrap().title.as_str();
    assert_eq!(title("child"), "Drive relay");
    assert_eq!(title("renamed"), "My title");
    assert_eq!(title("other"), "Mobile");
    let path = root.path().join("child.jsonl");
    fs::write(
        &path,
        json!({"type":"session_meta","payload":{"source":source}}).to_string(),
    )
    .unwrap();
    let child = rollout_header(&path, "child".into()).unwrap().unwrap();
    assert_eq!(child.title, "Drive relay");
    state.execute_batch("ALTER TABLE threads ADD COLUMN first_user_message; ALTER TABLE threads ADD COLUMN preview;").unwrap();
    state.execute("UPDATE threads SET first_user_message=?1,preview='Later follow-up' WHERE id IN ('child','renamed')",
        ["Task: Review worker.rs startup. Then test it."]).unwrap();
    state
        .execute("UPDATE threads SET name='reviewer' WHERE id='child'", [])
        .unwrap();
    let refreshed = inventory(root.path(), false).unwrap();
    assert_eq!(
        refreshed.files["child"].record.as_ref().unwrap().title,
        "Review worker.rs startup"
    );
    assert_eq!(
        refreshed.files["renamed"].record.as_ref().unwrap().title,
        "My title"
    );
    let id = "01a07c95-7d45-7983-a759-ad414c92947e";
    let sessions = root.path().join("sessions");
    fs::create_dir(&sessions).unwrap();
    let path = sessions.join(format!("rollout-2026-09-07T00-00-00-{id}.jsonl"));
    fs::write(
        &path,
        format!(
            "{}\n",
            json!({"type":"session_meta","payload":{"id":id,"source":source}})
        ),
    )
    .unwrap();
    state
        .execute(
            "INSERT INTO threads(id,source,agent_path,name) VALUES (?1,?2,NULL,NULL)",
            [
                id,
                &json!({"subagent":{"thread_spawn":{"parent_thread_id":"p","agent_role":"reviewer"}}}).to_string(),
            ],
        )
        .unwrap();
    let result = inventory(root.path(), false).unwrap();
    let record = result.files[id].record.as_ref().unwrap();
    assert_eq!(record.title, "Drive relay");
    let summary = crate::service::summary("codex", record.clone());
    assert_eq!(
        read_tail(root.path(), &path, &summary, None)
            .unwrap()
            .unwrap()
            .summary
            .title,
        "Drive relay"
    );
    let lines = [
        json!({"type":"session_meta","payload":{"id":id,"source":source}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"<environment_context>local</environment_context>"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"## 任务\n修复侧栏状态。随后写测试。"}}),
    ];
    fs::write(
        &path,
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    for automatic in ["drive_relay", "Drive relay"] {
        assert_eq!(
            rollout_task(&path, id, Some(automatic)).as_deref(),
            Some("修复侧栏状态")
        );
    }
    assert!(rollout_task(&path, id, Some("My title")).is_none());
    assert_eq!(
        inventory(root.path(), false).unwrap().files[id]
            .record
            .as_ref()
            .unwrap()
            .title,
        "修复侧栏状态"
    );
    for message in [
        json!(format!(
            "<environment_context>{}</environment_context>\nTask: Fix parser",
            "x".repeat(350)
        )),
        json!([{"text":"<environment_context>local</environment_context>"},{"text":"Task: Fix parser"}]),
    ] {
        fs::write(
            &path,
            format!(
                "{}\n{}\n",
                lines[0],
                json!({"type":"event_msg","payload":{"type":"user_message","message":message}})
            ),
        )
        .unwrap();
        assert_eq!(
            rollout_task(&path, id, Some("Ada")).as_deref(),
            Some("Fix parser")
        );
    }
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new().append(true).open(&path).unwrap(),
        "{}",
        json!({"type":"test_padding","payload":"x".repeat(1<<20)})
    )
    .unwrap();
    let result = inventory(root.path(), false).unwrap();
    let batch = read_tail(root.path(), &path, &summary, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        batch.mark,
        crate::history::native_mark(&result.files[id].mark)
    );
    assert_eq!(batch.summary.title, "Fix parser");
}

/// While Codex copies what the parent knows, there is only the file of the child to go by.
#[test]
fn a_copied_history_does_not_describe_the_conversation_that_holds_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("rollout.jsonl");
    let header = |id: &str, time: &str, source: Value| json!({"type":"session_meta","payload":{"id":id,"timestamp":time,"cwd":id,"source":source}});
    let said =
        |text: &str| json!({"type":"event_msg","payload":{"type":"user_message","message":text}});
    let read = |rows: &[Value]| {
        let lines: Vec<_> = rows.iter().map(Value::to_string).collect();
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        rollout_header(&path, "own".into()).unwrap().unwrap()
    };
    let old = header("other", "2026-01-01T00:00:00Z", json!("vscode"));
    let spawned = json!({"subagent":{"thread_spawn":{"parent_thread_id":"other",
        "agent_path":"/root/client_io","agent_nickname":"Ada"}}});

    let child = read(&[
        header("own", "2026-02-02T00:00:00Z", spawned.clone()),
        old.clone(),
        said("Plan the release"),
    ]);
    assert_eq!(child.parent_native_id.as_deref(), Some("other"));
    assert_eq!((child.title.as_str(), child.preview), ("Client io", None));
    assert!(!child.resumable);
    assert_eq!(child.cwd.as_deref(), Some(Path::new("own")));
    let own_time = child.created_at;
    assert_eq!(
        rollout_task(&path, "own", None).as_deref(),
        Some("Client io")
    );

    // A copy that the user made goes on with the conversation, and is called like it.
    let copy = read(&[
        header("own", "2026-02-02T00:00:00Z", json!("vscode")),
        old,
        said("Plan the release"),
    ]);
    assert_eq!(copy.title, "Plan the release");
    assert_eq!(copy.cwd.as_deref(), Some(Path::new("own")));
    assert_eq!(copy.created_at, own_time);

    // Codex can write the header of a conversation again when it goes on.
    let moved =
        json!({"type":"session_meta","payload":{"id":"own","cwd":"moved","source":spawned}});
    let again = read(&[
        header("own", "2026-02-02T00:00:00Z", json!("vscode")),
        moved,
    ]);
    assert_eq!(again.cwd.as_deref(), Some(Path::new("moved")));
    assert_eq!(again.parent_native_id.as_deref(), Some("other"));
}

#[test]
fn web_state_records_cannot_be_reintroduced_by_projections() {
    let root = tempfile::tempdir().unwrap();
    let state = Connection::open(root.path().join("state_1.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id, source);
             INSERT INTO threads VALUES ('local','cli'), ('web','chatgpt'), ('cloud','\"cloud\"');",
        )
        .unwrap();
    let history = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
    history
        .execute_batch(
            "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
             INSERT INTO thread_history_projection_state VALUES ('web',1), ('projected',1);
             CREATE TABLE thread_turns(thread_id, started_at, completed_at);
             INSERT INTO thread_turns VALUES ('web',1,2), ('projected',1,2);",
        )
        .unwrap();
    let result = inventory(root.path(), false).unwrap();
    assert!(result.authoritative);
    assert!(result.errors.is_empty());
    assert_eq!(result.files.len(), 2);
    assert!(result.files.contains_key("local"));
    assert!(result.files.contains_key("projected"));
}

#[test]
fn two_codex_homes_keep_their_own_threads_and_prefer_the_primary_on_a_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let roots = [tmp.path().join("primary"), tmp.path().join("second")];
    for (root, id) in roots.iter().zip(["one", "two"]) {
        fs::create_dir(root).unwrap();
        let conn = Connection::open(root.join("state_5.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, source TEXT);
                INSERT INTO threads VALUES ('duplicate','cli'), ('web','chatgpt');",
        )
        .unwrap();
        conn.execute("INSERT INTO threads VALUES (?1, 'cli')", [id])
            .unwrap();
    }
    let found = profiles(&roots).unwrap();
    assert!(found.authoritative);
    assert_eq!(found.files.len(), 3);
    assert_eq!(found.codex_sources.len(), 1);
    assert_eq!(found.codex_sources["two"], 1);
    assert_eq!(thread_home(&roots, "one").unwrap(), None);
    assert_eq!(thread_home(&roots, "duplicate").unwrap(), None);
    assert_eq!(thread_home(&roots, "two").unwrap(), Some(roots[1].clone()));
    assert!(thread_home(&roots, "missing").is_err());
    assert!(thread_home(&roots, "web").is_err());
    fs::remove_file(roots[1].join("state_5.sqlite")).unwrap();
    assert!(!profiles(&roots).unwrap().authoritative);
}

#[test]
fn bad_databases_do_not_hide_records_from_healthy_sources() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::create_dir(path.join("sqlite")).unwrap();
    for name in [
        "state_1.sqlite",
        "thread_history_1.sqlite",
        "sqlite/codex.db",
    ] {
        fs::write(path.join(name), "corrupt").unwrap();
    }
    let catalog = Connection::open(path.join("sqlite/codex-dev.db")).unwrap();
    catalog.execute_batch(
            "CREATE TABLE local_thread_catalog(thread_id, display_title, source_created_at,
             source_updated_at, cwd, host_id, source_kind, missing_candidate);
             INSERT INTO local_thread_catalog VALUES ('healthy','Desktop',1.0,2.0,NULL,'local','cli',0)"
        ).unwrap();
    let result = inventory(path, false).unwrap();
    assert_eq!(result.errors.len(), 3);
    assert!(!result.authoritative);
    assert_eq!(
        result.files["healthy"].record.as_ref().unwrap().title,
        "Desktop"
    );
}
