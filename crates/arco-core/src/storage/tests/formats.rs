use super::*;

#[test]
fn current_generation_leaves_legacy_index_and_user_state_untouched() {
    let root = tempfile::tempdir().unwrap();
    let names = [
        "index.db",
        "index.db-wal",
        "index.db-shm",
        "index.db-journal",
        "config.json",
        "state.json",
    ];
    let snapshots: Vec<_> = names
        .iter()
        .map(|name| {
            let bytes = format!("preserved {name}; not a SQLite database").into_bytes();
            fs::write(root.path().join(name), &bytes).unwrap();
            (*name, bytes)
        })
        .collect();
    let index = Index::open(root.path()).unwrap();
    assert!(root.path().join(INDEX_FILE).is_file());
    assert!(index.list(&Filter::default(), 10, "{}").unwrap().is_empty());
    assert!(
        index
            .search("preserved", 10, "{}", EVERYTHING, |_| true)
            .unwrap()
            .is_empty()
    );
    drop(index);
    for (name, bytes) in snapshots {
        assert_eq!(fs::read(root.path().join(name)).unwrap(), bytes);
    }
}

#[test]
fn excludes_legacy_codex_web_and_remote_stubs_from_lists_and_search() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let put = |agent: &str, id: &str, source: ThreadSource, origin: Option<&str>| {
        let summary = legacy_summary(agent, id, source, origin);
        index.mark(&summary, None, id, &summary.title).unwrap();
    };
    put("codex", "local-quick", ThreadSource::Desktop, None);
    put(
        "codex-0123456789abcdef",
        "profile-web",
        ThreadSource::Cloud,
        None,
    );
    put(
        "codex-0123456789abcdef",
        "profile-remote",
        ThreadSource::Desktop,
        Some("Codex desktop catalog (remote)"),
    );
    put(
        "codex-0123456789abcdeg",
        "custom-cloud",
        ThreadSource::Cloud,
        None,
    );
    put("antigravity", "coding-cloud", ThreadSource::Cloud, None);
    put(
        "codex",
        "local-catalog",
        ThreadSource::Desktop,
        Some("Codex desktop catalog (local)"),
    );
    put(
        "codex",
        "cloud-stub",
        ThreadSource::Cloud,
        Some("Codex desktop catalog (cloud)"),
    );
    put(
        "codex",
        "remote-stub",
        ThreadSource::Desktop,
        Some("Codex desktop catalog (remote)"),
    );
    put(
        "codex",
        "web-thread",
        ThreadSource::Unknown,
        Some("chatgpt"),
    );

    verify_local_sources(&index);

    verify_cloud_sources(index)
}

#[test]
fn lists_hide_unregistered_codex_profiles_until_they_return() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let (kept, orphan) = ("codex-0123456789abcdef", "codex-fedcba9876543210");
    for (agent, id) in [
        ("codex", "default"),
        (kept, "kept"),
        (orphan, "orphan"),
        ("codex-0123456789abcdeg", "custom"),
    ] {
        let mut summary = legacy_summary(agent, id, ThreadSource::Cli, None);
        summary.cwd = Some("/project".into());
        index.mark(&summary, None, id, &summary.title).unwrap();
    }
    let visible = |index: &Index| {
        let mut listed: Vec<_> = index
            .list(&Filter::default(), 50, "{}")
            .unwrap()
            .into_iter()
            .map(|t| t.native_id)
            .collect();
        listed.sort();
        let mut found: Vec<_> = index
            .search("History", 50, "{}", EVERYTHING, |_| true)
            .unwrap()
            .into_iter()
            .map(|hit| hit.thread.native_id)
            .collect();
        found.sort();
        let counted = index.projects("{}").unwrap()[0].thread_count;
        let looked_up = index
            .lookup_catalog(&[format!("{kept}:kept"), format!("{orphan}:orphan")])
            .unwrap()
            .len();
        (listed, found, counted, looked_up)
    };
    // An index no core has configured lists everything.
    assert_eq!(visible(&index).0, ["custom", "default", "kept", "orphan"]);
    assert!(index.list_added_agents(["codex", kept, "claude"]));
    assert!(!index.list_added_agents(["claude", kept, "codex"]));
    let shown = ["custom", "default", "kept"].map(String::from).to_vec();
    assert_eq!(visible(&index), (shown.clone(), shown, 3, 1));
    // Opening reports the missing agent instead of an unknown thread.
    assert!(index.get(&format!("{orphan}:orphan")).unwrap().is_some());
    assert!(index.list_added_agents([orphan]));
    let shown = ["custom", "default", "orphan"].map(String::from).to_vec();
    assert_eq!(visible(&index), (shown.clone(), shown, 3, 1));
}

fn legacy_summary(
    agent: &str,
    id: &str,
    source: ThreadSource,
    origin: Option<&str>,
) -> ThreadSummary {
    crate::service::summary(
        agent,
        arco_agent_api::SessionRecord {
            native_id: id.into(),
            title: format!("History {id}"),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 100,
            source,
            origin: origin.map(str::to_owned),
            model: None,
            resumable: origin.is_none(),
            parent_native_id: None,
            internal: false,
        },
    )
}

fn verify_cloud_sources(index: crate::storage::Index) {
    let cloud_sources = [ThreadSource::Cloud];
    let cloud_ids: Vec<_> = index
        .list(
            &Filter {
                sources: Some(&cloud_sources),
                include_internal: true,
                ..Default::default()
            },
            50,
            "{}",
        )
        .unwrap()
        .into_iter()
        .map(|t| t.native_id)
        .collect();
    assert_eq!(cloud_ids, vec!["coding-cloud", "custom-cloud"]);

    let all_ids: Vec<_> = index
        .list(
            &Filter {
                include_internal: true,
                ..Default::default()
            },
            50,
            "{}",
        )
        .unwrap()
        .into_iter()
        .map(|t| t.native_id)
        .collect();
    assert_eq!(
        all_ids,
        vec![
            "coding-cloud",
            "custom-cloud",
            "local-catalog",
            "local-quick"
        ]
    );

    let mut search_ids: Vec<_> = index
        .search("History", 50, "{}", EVERYTHING, |_| true)
        .unwrap()
        .into_iter()
        .map(|hit| hit.thread.native_id)
        .collect();
    search_ids.sort();
    assert_eq!(search_ids, all_ids);
}

fn verify_local_sources(index: &crate::storage::Index) {
    let default_ids: Vec<_> = index
        .list(&Filter::default(), 50, "{}")
        .unwrap()
        .into_iter()
        .map(|t| t.native_id)
        .collect();
    assert_eq!(
        default_ids,
        vec!["coding-cloud", "custom-cloud", "local-quick"]
    );
}

#[test]
fn current_generation_reopens_committed_idle_snapshots_and_item_ids() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let mut thread = crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: "current".into(),
            title: "Current conversation".into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 42,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    );
    index
        .index(
            &thread,
            Some("current-mark"),
            &Projection {
                messages: vec![IndexedMessage {
                    item_id: "current:item".into(),
                    text: "retained needle".into(),
                }],
                ..Projection::default()
            },
            &thread.title,
        )
        .unwrap();
    thread.status = ThreadStatus::Running;
    thread.live = true;
    index.attached(&thread, &thread.title).unwrap();
    assert_eq!(
        index.get(&thread.id).unwrap().unwrap().status,
        ThreadStatus::Running
    );
    drop(index);
    let reopened = Index::open(root.path()).unwrap();
    let loaded = reopened.get(&thread.id).unwrap().unwrap();
    assert_eq!(loaded.status, ThreadStatus::Idle);
    assert!(!loaded.live);
    assert_eq!(
        reopened.marks("codex").unwrap(),
        [(thread.id, None, Some("current-mark".into()))]
    );
    let hits = reopened
        .search("needle", 10, "{}", EVERYTHING, |_| true)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item_id.as_deref(), Some("current:item"));
}

#[test]
fn corrupt_current_generation_is_rebuilt_without_touching_legacy_files() {
    let root = tempfile::tempdir().unwrap();
    let legacy = b"preserved legacy index";
    fs::write(root.path().join("index.db"), legacy).unwrap();
    fs::write(root.path().join(INDEX_FILE), b"not a SQLite database").unwrap();
    let index = Index::open(root.path()).unwrap();
    assert!(index.list(&Filter::default(), 10, "{}").unwrap().is_empty());
    drop(index);
    let reopened = Connection::open(root.path().join(INDEX_FILE)).unwrap();
    assert_eq!(
        reopened
            .query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(fs::read(root.path().join("index.db")).unwrap(), legacy);
}

#[test]
fn reopening_current_generation_performs_no_data_reconciliation() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    {
        let conn = index.0.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO message_items VALUES (99,'retained-item');
                 INSERT INTO thread_options VALUES ('orphan','[]');
                 INSERT INTO thread_usage VALUES ('orphan','{}');
                 CREATE TRIGGER no_item_reconcile BEFORE DELETE ON message_items BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile item mappings'); END;
                 CREATE TRIGGER no_options_reconcile BEFORE DELETE ON thread_options BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile remembered options'); END;
                 CREATE TRIGGER no_usage_reconcile BEFORE DELETE ON thread_usage BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile remembered usage'); END;
                 CREATE TRIGGER no_marks_reconcile BEFORE UPDATE ON threads BEGIN
                     SELECT RAISE(ABORT,'startup must not reconcile thread marks'); END;",
        )
        .unwrap();
    }
    drop(index);
    let reopened = Index::open(root.path()).unwrap();
    let conn = reopened.0.lock().unwrap();
    assert_eq!(conn.total_changes(), 0);
    assert_eq!(
        conn.query_row(
            "SELECT item FROM message_items WHERE row_id=99",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "retained-item"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM thread_options", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM thread_usage", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
}

/// Projects are counted again after every change of a conversation.
#[test]
fn projects_are_counted_without_reading_summaries() {
    let index = Index::temporary();
    for n in 0..3 {
        let mut thread = batch_thread(n);
        thread.cwd = (n < 2).then(|| "/project".into());
        index.mark(&thread, None, "mark", &thread.title).unwrap();
    }
    let counted = index.projects("{}").unwrap();
    assert_eq!((counted.len(), counted[0].thread_count), (1, 2));
    let query = format!("EXPLAIN QUERY PLAN {}", index.projects_query("{}"));
    let conn = index.0.lock().unwrap();
    let mut plan = conn.prepare(&query).unwrap();
    let steps = collect(&mut plan, ["{}"], |row| row.get::<_, String>(3)).unwrap();
    let covered = |step: &String| step.contains("COVERING INDEX threads_projects");
    assert!(steps.iter().any(covered), "{steps:?}");
}

/// The indexes of projects and failures read every summary once, and one that is no JSON prevents
/// them.
#[test]
fn a_broken_summary_costs_no_other_conversation() {
    let root = tempfile::tempdir().unwrap();
    let mut healthy = batch_thread(1);
    healthy.cwd = Some("/project".into());
    {
        let index = Index::open(root.path()).unwrap();
        index.mark(&healthy, None, "mark", &healthy.title).unwrap();
        let conn = index.0.lock().unwrap();
        conn.execute_batch(
            "DROP INDEX threads_projects;
             DROP INDEX threads_failed;
             INSERT INTO threads(id,agent,cwd,source,updated,archived,summary)
             VALUES ('pi:broken','pi','/project','cli',1,0,'no JSON');",
        )
        .unwrap();
    }
    let index = Index::open(root.path()).unwrap();
    assert_eq!(
        index.get(&healthy.id).unwrap().unwrap().title,
        healthy.title
    );
    assert_eq!(index.projects("{}").unwrap()[0].thread_count, 2);
}
