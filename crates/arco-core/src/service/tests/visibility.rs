use super::*;

#[test]
fn thread_visibility_and_project_root_activity() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let records = visibility_records();
    for (position, (id, source, origin, title, preview, parent, archived)) in
        records.into_iter().enumerate()
    {
        let mut thread = summary(
            "codex",
            SessionRecord {
                native_id: id.into(),
                title: title.into(),
                preview: preview.map(str::to_owned),
                cwd: Some(root.path().into()),
                created_at: None,
                updated_at: position as i64 + 10,
                source,
                origin: origin.map(str::to_owned),
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        );
        thread.archived = archived;
        core.store.mark(&thread, parent, id, title).unwrap();
    }
    assert_lookup(&core);
    assert_visible_threads(&core);

    let project = core.projects().unwrap().pop().unwrap();
    assert_eq!(
        (project.thread_count, project.last_activity_at),
        (7, Some(16))
    );
    assert_eq!(
        (project.root_thread_count, project.last_root_activity_at),
        (2, Some(13))
    );
    core.update_thread(ThreadUpdateParams {
        thread_id: "codex:root".into(),
        title: None,
        archived: Some(true),
        pinned: None,
    })
    .unwrap();
    let project = core.projects().unwrap().pop().unwrap();
    assert_eq!(
        (project.root_thread_count, project.last_root_activity_at),
        (1, Some(13))
    );
}

type VisibilityRecord = (
    &'static str,
    ThreadSource,
    Option<&'static str>,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    bool,
);
fn visibility_records() -> [VisibilityRecord; 7] {
    [
        ("root", ThreadSource::Cli, None, "Root", None, None, false),
        ("exec", ThreadSource::Exec, None, "Exec", None, None, false),
        (
            "compact",
            ThreadSource::Unknown,
            Some("subAgentCompact"),
            "Compact",
            None,
            Some("codex:root"),
            false,
        ),
        ("arco", ThreadSource::Arco, None, "Arco", None, None, false),
        (
            "projection",
            ThreadSource::Unknown,
            Some("history projection"),
            "Codex thread",
            None,
            None,
            false,
        ),
        (
            "child",
            ThreadSource::Cli,
            None,
            "Interactive child",
            None,
            Some("codex:root"),
            false,
        ),
        (
            "archived",
            ThreadSource::Cli,
            None,
            "Archived",
            None,
            None,
            true,
        ),
    ]
}

fn assert_lookup(core: &Core) {
    let lookup = |ids| core.lookup_threads(ThreadLookupParams { thread_ids: ids });
    let records = lookup(
        [
            "codex:root",
            "codex:child",
            "codex:archived",
            "unknown",
            "codex:root",
        ]
        .map(str::to_owned)
        .to_vec(),
    )
    .unwrap()
    .threads;
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .any(|t| t.id == "codex:child" && t.parent.is_some())
    );
    assert!(
        records
            .iter()
            .any(|t| t.id == "codex:archived" && t.archived)
    );
    assert!(lookup(vec![String::new(); THREAD_LOOKUP_LIMIT + 1]).is_err());
}

fn assert_visible_threads(core: &Core) {
    let list = |params| core.threads(params).unwrap().threads;
    let roots = list(ThreadsListParams::default());
    assert_eq!(
        roots
            .iter()
            .map(|thread| thread.native_id.as_str())
            .collect::<Vec<_>>(),
        ["arco", "root"]
    );
    let all = list(ThreadsListParams {
        include_internal: Some(true),
        include_children: Some(true),
        ..Default::default()
    });
    let internal = all
        .iter()
        .filter(|thread| thread.internal)
        .map(|thread| thread.native_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(internal, ["projection", "compact", "exec"]);
    let exec = list(ThreadsListParams {
        sources: Some(vec![ThreadSource::Exec]),
        ..Default::default()
    });
    assert_eq!(exec[0].native_id, "exec");
    let children = list(ThreadsListParams {
        parent_id: Some("codex:root".into()),
        ..Default::default()
    });
    assert_eq!(children.len(), 2);
    assert!(children[1].internal);
    assert_eq!(children[1].parent.as_ref().unwrap().thread_id, "codex:root");
    assert_eq!(core.links().unwrap().len(), 2);
}

#[tokio::test]
async fn deleted_thread_stays_hidden_after_reopen_and_can_be_restored() {
    let root = tempfile::tempdir().unwrap();
    let open_core = || {
        let home = Home::open(root.path().join("arco"), root.path().into()).unwrap();
        Core::new(home, Registry::default())
    };
    let core = open_core();
    let thread = summary(
        "codex",
        SessionRecord {
            native_id: "deleted".into(),
            title: "Unique conversation".into(),
            preview: None,
            cwd: Some(root.path().into()),
            created_at: None,
            updated_at: 100,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    );
    core.store
        .mark(&thread, None, "snapshot", &thread.title)
        .unwrap();
    core.set_thread_deleted(ThreadSetDeletedParams {
        thread_id: thread.id.clone(),
        deleted: true,
        purge: None,
        force: None,
    })
    .unwrap();
    drop(core);

    let core = open_core();
    check_deleted_search(core, thread).await
}

async fn check_deleted_search(core: Arc<Core>, thread: arco_proto::ThreadSummary) {
    let search = || {
        core.search(SearchParams {
            interactive: None,
            titles_only: None,
            query: "Unique conversation".into(),
            limit: None,
            include_hidden: Some(true),
            include_internal: Some(true),
        })
        .unwrap()
        .hits
    };
    assert!(
        core.threads(ThreadsListParams {
            include_archived: Some(true),
            ..Default::default()
        })
        .unwrap()
        .threads
        .is_empty()
    );
    assert!(core.projects().unwrap().is_empty());
    assert!(search().is_empty());
    assert_eq!(
        core.open_thread(&thread.id, None).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert!(core.store.get(&thread.id).unwrap().is_some());

    core.set_thread_deleted(ThreadSetDeletedParams {
        thread_id: thread.id.clone(),
        deleted: false,
        purge: None,
        force: None,
    })
    .unwrap();
    assert_eq!(
        core.threads(Default::default()).unwrap().threads[0].id,
        thread.id
    );
    assert_eq!(core.projects().unwrap()[0].thread_count, 1);
    assert_eq!(search()[0].thread.id, thread.id);
}

#[tokio::test]
async fn concurrent_refreshes_share_detection_but_a_later_request_runs_again() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::default());
    let mut events = core.events.subscribe();
    let lock = core.detection_refresh.lock().await;
    let (one, two, ()) = tokio::join!(core.agents(true), core.agents(true), async {
        tokio::task::yield_now().await;
        drop(lock);
    });
    assert_eq!(one, two);
    assert!(events.try_recv().is_ok());
    assert!(events.try_recv().is_err());
    core.agents(true).await;
    assert!(events.try_recv().is_ok());
}
