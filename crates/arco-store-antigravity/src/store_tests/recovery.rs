use super::*;

#[test]
fn a_run_that_stops_at_a_refused_permission_is_marked() {
    let tmp = TempDir::new("refused");
    let root = tmp.0.join("antigravity-cli");
    fs::create_dir_all(root.join("conversations")).unwrap();
    let denied = Enc::new()
        .str(
            2,
            "permission check failed for read_file \"C:/skill.md\": user denied permission for read_file(C:/skill.md)\nProceed without performing this action.",
        )
        .build();
    let missing = Enc::new().str(2, "file not found").build();
    let tool = |idx, status, error: Option<&Vec<u8>>| {
        let meta = meta(T0 + idx * 1000).msg(4, call(&format!("call_{idx}"), "read_file", "{}"));
        let payload = step(132, status, meta, 140, Enc::new());
        (idx, 132, status as i64, payload, error.cloned())
    };
    let answer = |idx| {
        let body = Enc::new().str(1, "Continued without the file");
        (
            idx,
            15,
            3,
            step(15, 3, meta(T0 + idx * 1000), 20, body),
            None,
        )
    };
    for (name, steps, refused) in [
        ("stopped", vec![tool(1, 7, Some(&denied))], true),
        // A tool requested together with the refused one is only cancelled.
        (
            "parallel",
            vec![tool(1, 7, Some(&denied)), tool(2, 6, None)],
            true,
        ),
        (
            "answered",
            vec![tool(1, 7, Some(&denied)), answer(2)],
            false,
        ),
        (
            "continued",
            vec![tool(1, 7, Some(&denied)), user_step(2, "Go on")],
            false,
        ),
        ("missing-file", vec![tool(1, 7, Some(&missing))], false),
    ] {
        let mut rows = vec![user_step(0, "Edit the text")];
        rows.extend(steps);
        let path = root.join("conversations").join(format!("{name}.db"));
        drop(create_conversation(&path, None, &rows));
        assert_eq!(
            Store::open(&root).read(name).unwrap().refused,
            refused,
            "{name}"
        );
    }
}

#[test]
fn subagent_prompt_from_parent_is_the_first_user_message() {
    let tmp = TempDir::new("subagent");
    let root = tmp.0.join("antigravity");
    fs::create_dir_all(root.join("conversations")).unwrap();
    let msg = |text: &str| {
        Enc::new().str(3, "agent_message").msg(
            2,
            Enc::new()
                .str(1, "Message from Parent Agent")
                .msg(10, Enc::new().str(1, text)),
        )
    };
    let steps = vec![
        (
            0,
            101,
            3,
            step(101, 3, meta(T0), 114, msg("inspect the page")),
            None,
        ),
        (
            1,
            15,
            3,
            step(15, 3, meta(T0), 20, Enc::new().str(1, "done")),
            None,
        ),
        (
            2,
            101,
            3,
            step(101, 3, meta(T0), 114, msg("follow-up")),
            None,
        ),
    ];
    drop(create_conversation(
        &root.join("conversations/ffff-6.db"),
        None,
        &steps,
    ));
    let items = Store::open(&root).read("ffff-6").unwrap().items;
    assert!(
        matches!(&items[0].kind, ItemKind::UserMessage { content, .. } if content == &[ContentBlock::Text { text: "inspect the page".into() }])
    );
    assert!(
        matches!(&items[2].kind, ItemKind::Notice { text, .. } if text == "Message from Parent Agent")
    );
}

#[test]
fn rejects_bad_and_missing_ids() {
    let (_tmp, store) = desktop_store();
    assert_eq!(
        store.read("../x").unwrap_err().code,
        arco_proto::rpc::ErrorCode::BadRequest
    );
    assert_eq!(
        store.read("nope").unwrap_err().code,
        arco_proto::rpc::ErrorCode::NotFound
    );
    assert!(
        Store::open(std::env::temp_dir().join("arco-agstore-missing-root"))
            .list()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn saved_reads_tell_empty_conversations_from_undecoded_ones() {
    let tmp = TempDir::new("saved");
    let desktop = tmp.0.join("antigravity");
    let cli = tmp.0.join("antigravity-cli");
    for root in [&desktop, &cli] {
        fs::create_dir_all(root.join("conversations")).unwrap();
    }
    let conversation = |root: &Path, id: &str, steps: &[StepRow]| {
        let path = root.join("conversations").join(format!("{id}.db"));
        drop(create_conversation(&path, None, steps));
    };
    let undecoded = (0, 14, 3, step(14, 3, meta(T0), 19, Enc::new()), None);
    conversation(&cli, "0000-1", &[]);
    conversation(&cli, "0000-2", std::slice::from_ref(&undecoded));
    conversation(&desktop, "0000-3", &[]);
    conversation(&cli, "0000-3", &[user_step(0, "hello")]);
    fs::write(cli.join("conversations/0000-4.db"), b"not a database").unwrap();
    conversation(&desktop, "0000-6", &[]);
    conversation(&cli, "0000-6", &[undecoded]);
    Connection::open(cli.join("conversations/0000-7.db"))
        .unwrap()
        .execute_batch("CREATE TABLE trajectory_meta (trajectory_id text)")
        .unwrap();
    let roots = [desktop, cli];
    let before = snapshot(&tmp.0);

    let empty = crate::read_saved(&roots, "0000-1").unwrap().unwrap();
    assert!(empty.items.is_empty() && empty.store_ids);
    assert!(crate::read_saved(&roots, "0000-2").unwrap().is_none());
    let found = crate::read_saved(&roots, "0000-3").unwrap().unwrap();
    assert_eq!(found.items.len(), 1);
    assert!(crate::read_saved(&roots, "0000-5").unwrap().is_none());
    assert!(crate::read_saved(&roots, "../x").unwrap().is_none());
    assert_eq!(
        crate::read_saved(&roots, "0000-4").unwrap_err().code,
        arco_proto::rpc::ErrorCode::Internal
    );
    assert!(
        crate::read_saved(&roots, "0000-6").unwrap().is_none(),
        "an empty copy must not hide undecoded steps in the other root"
    );
    assert_eq!(
        crate::read_saved(&roots, "0000-7").unwrap_err().code,
        arco_proto::rpc::ErrorCode::Internal,
        "a file without a steps table is unknown, not empty"
    );
    assert_eq!(snapshot(&tmp.0), before);
}

#[test]
fn reads_uncheckpointed_frames_of_a_live_writer_without_disturbing_it() {
    let tmp = TempDir::new("live");
    let root = tmp.0.join("antigravity");
    fs::create_dir_all(root.join("conversations")).unwrap();
    let path = root.join("conversations/1234-7.db");
    let writer = create_conversation(&path, None, &[user_step(0, "first")]);
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    let late = user_step(1, "second");
    writer
        .execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
            params![late.0, late.1, late.2, late.3],
        )
        .unwrap();
    assert!(
        fs::metadata(path.with_file_name("1234-7.db-wal"))
            .unwrap()
            .len()
            > 0
    );

    let files_before: Vec<PathBuf> = snapshot(&tmp.0).into_keys().collect();
    let items = Store::open(&root).read("1234-7").unwrap().items;
    assert_eq!(items.len(), 2, "frames still in the WAL are visible");
    let files_after: Vec<PathBuf> = snapshot(&tmp.0).into_keys().collect();
    assert_eq!(files_before, files_after);

    let more = user_step(2, "third");
    writer
        .execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
            params![more.0, more.1, more.2, more.3],
        )
        .unwrap();
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            r.get::<_, i64>(0)
        })
        .map(|busy| assert_eq!(busy, 0))
        .unwrap();
    drop(writer);
    assert!(
        !path.with_file_name("1234-7.db-wal").exists(),
        "the writer could clean up after itself"
    );
    assert_eq!(Store::open(&root).read("1234-7").unwrap().items.len(), 3);
}

#[test]
fn wal_without_shm_defers_without_creating_files() {
    let tmp = TempDir::new("orphan-wal");
    let root = tmp.0.join("antigravity");
    fs::create_dir_all(root.join("conversations")).unwrap();
    let src = tmp.0.join("src.db");
    let writer = create_conversation(&src, None, &[user_step(0, "checkpointed")]);
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    let late = user_step(1, "only in wal");
    writer
        .execute(
            "INSERT INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)",
            params![late.0, late.1, late.2, late.3],
        )
        .unwrap();
    let dst = root.join("conversations/5678-8.db");
    fs::copy(&src, &dst).unwrap();
    fs::copy(
        tmp.0.join("src.db-wal"),
        root.join("conversations/5678-8.db-wal"),
    )
    .unwrap();
    drop(writer);

    let before = snapshot(&root);
    let error = Store::open(&root).read("5678-8").unwrap_err();
    assert_eq!(error.code, arco_proto::rpc::ErrorCode::Busy);
    assert_eq!(snapshot(&root), before);
    assert!(!root.join("conversations/5678-8.db-shm").exists());
}
