use super::*;

#[cfg(feature = "antigravity-store")]
#[tokio::test(start_paused = true)]
async fn idle_history_work_stops_when_nothing_changes() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("antigravity-cli");
    fs::create_dir_all(store.join("conversations")).unwrap();
    fs::write(store.join("conversations/conversation.db"), b"db").unwrap();
    let disk = CountingAgent::new("antigravity", vec![record("conversation")]);
    let protocol = CountingAgent::new("kiro", vec![record("session")]);
    let registry = Registry::new([
        disk.clone() as Arc<dyn Agent>,
        protocol.clone() as Arc<dyn Agent>,
    ])
    .unwrap()
    .watch_history("antigravity", vec![store]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    tokio::spawn(core.clone().history_worker());

    time::sleep(Duration::from_secs(2 * 3600)).await;
    assert_eq!(disk.listed(), 0, "read from disk");
    assert_eq!(protocol.listed(), 0, "nobody looks, so nobody is asked");
    assert!(
        core.store
            .get("antigravity:conversation")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        disk.reads() + protocol.reads(),
        0,
        "nothing started to read"
    );

    let window = core.presence_join();
    core.set_presence(window.id(), true);
    time::sleep(Duration::from_secs(10)).await;
    assert_eq!(protocol.listed(), 1, "asked once a window is on screen");
    assert_eq!(protocol.reads(), 1);
    time::sleep(Duration::from_secs(9 * 60)).await;
    assert_eq!(protocol.listed(), 1);
    time::sleep(Duration::from_secs(60)).await;
    assert_eq!(protocol.listed(), 2, "slow revisit while visible");
    assert_eq!(disk.listed(), 0, "a disk store never needs the agent");

    core.set_presence(window.id(), false);
    time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(protocol.listed(), 2);
    assert_eq!(disk.reads() + protocol.reads(), 1, "nothing indexed twice");

    core.request_history_refresh();
    time::sleep(Duration::from_secs(10)).await;
    assert_eq!(disk.listed(), 1, "an explicit refresh asks every agent");
    assert_eq!(protocol.listed(), 3);
}

#[tokio::test]
async fn cold_scan_marks_threads_in_batches_and_indexes_every_one() {
    let root = tempfile::tempdir().unwrap();
    let records = (0..100).map(|index| record(&format!("cold-{index:03}")));
    let agent = CountingAgent::new("kiro", records.collect());
    let erased: Arc<dyn Agent> = agent.clone();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::new([erased.clone()]).unwrap());
    let registry = core.registry();
    let mut events = core.events.subscribe();
    let mut synced = core
        .scan(&registry, &erased, true, true, &PastReads::default())
        .await
        .unwrap();
    verify_published_threads(&mut events);
    assert_eq!(synced.queue.len(), 100);
    let marks = core.store.marks("kiro").unwrap();
    assert_eq!(marks.len(), 100);
    assert!(
        marks
            .iter()
            .all(|(_, mark, indexed)| mark.is_some() && indexed.is_none())
    );

    core.drain(&registry, &erased, &mut synced, None)
        .await
        .unwrap();
    assert_eq!((synced.indexed, synced.scanned), (100, 100));
    assert_eq!(agent.reads(), 100);
    assert!(synced.queue.is_empty());
    assert!(
        core.store
            .marks("kiro")
            .unwrap()
            .iter()
            .all(|(_, mark, indexed)| mark.is_some() && indexed == mark)
    );
    let again = core
        .scan(&registry, &erased, true, true, &PastReads::default())
        .await
        .unwrap();
    assert!(again.queue.is_empty());
    assert_eq!(agent.reads(), 100);
}

/// Some agents report a session as updated because Arco loaded it. Reading it again each time
/// would never end.
#[tokio::test]
async fn a_load_that_touches_its_session_is_not_repeated_forever() {
    let root = tempfile::tempdir().unwrap();
    let agent = CountingAgent::new("dario", vec![record("touched")]);
    let erased: Arc<dyn Agent> = agent.clone();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, Registry::new([erased.clone()]).unwrap());
    let registry = core.registry();
    let mut past = PastReads::default();
    let mut round = async |updated_at: i64| {
        agent.listing.lock().unwrap()[0].updated_at = updated_at;
        let mut synced = core
            .scan(&registry, &erased, true, true, &past)
            .await
            .unwrap();
        core.drain(&registry, &erased, &mut synced, None)
            .await
            .unwrap();
        past.record(&mut synced);
        agent.reads()
    };
    assert_eq!(round(1).await, 1);
    // Only a second load with the same messages shows that loading is what updated the session.
    assert_eq!(round(crate::now()).await, 2);
    for _ in 0..3 {
        assert_eq!(round(crate::now()).await, 2);
    }
    let later = crate::now() + 60_000;
    assert_eq!(round(later).await, 3, "someone else updated the session");
    assert_eq!(round(later).await, 3);
}

fn verify_published_threads(
    events: &mut tokio::sync::broadcast::Receiver<Arc<arco_proto::rpc::ServerEvent>>,
) {
    let mut published = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::ThreadsUpserted { threads } = &*event {
            published.push(
                threads
                    .iter()
                    .map(|thread| thread.id.clone())
                    .collect::<Vec<_>>(),
            );
        }
    }
    assert_eq!(
        published[0].len(),
        FIRST_MARK_BATCH,
        "the first batch fills the sidebar"
    );
    let published: HashSet<_> = published.into_iter().flatten().collect();
    let expected: HashSet<_> = (0..100)
        .map(|index| format!("kiro:cold-{index:03}"))
        .collect();
    assert_eq!(published, expected);
}

#[tokio::test]
async fn budget_stops_after_a_batch_and_keeps_the_transcript_read_ahead_queued() {
    let (_root, core, agent, _reads, mut synced) = offline_drain(false);
    let registry = core.registry();
    let erased: Arc<dyn Agent> = agent.clone();
    core.drain(&registry, &erased, &mut synced, Some(Duration::ZERO))
        .await
        .unwrap();
    assert_eq!((synced.indexed, synced.scanned), (1, 1));
    assert_eq!(agent.reads(), ["first", "second"]);
    let queued: Vec<_> = synced
        .queue
        .iter()
        .map(|(thread, _)| thread.native_id.as_str())
        .collect();
    assert_eq!(
        queued,
        ["third", "second"],
        "the read-ahead thread stays queued"
    );
    let marks = core.store.marks("kiro").unwrap();
    assert_eq!(indexed_mark(&marks, "first").as_deref(), Some("listed"));
    assert_eq!(indexed_mark(&marks, "second"), None);
    assert_eq!(indexed_mark(&marks, "third"), None);

    core.drain(&registry, &erased, &mut synced, None)
        .await
        .unwrap();
    assert_eq!((synced.indexed, synced.scanned), (3, 3));
    assert_eq!(agent.reads(), ["first", "second", "second", "third"]);
    assert!(synced.queue.is_empty());
    let marks = core.store.marks("kiro").unwrap();
    for native in ["first", "second", "third"] {
        assert_eq!(indexed_mark(&marks, native).as_deref(), Some("listed"));
    }
    let everything = crate::storage::SearchScope {
        titles_only: false,
        interactive: false,
        post_filter: false,
        agent: None,
        parent: None,
        include_internal: true,
    };
    let mut hits: Vec<_> = core
        .store
        .search("offline", 10, "{}", everything, |_| true)
        .unwrap()
        .into_iter()
        .map(|hit| hit.thread.native_id)
        .collect();
    hits.sort();
    assert_eq!(hits, ["first", "second", "third"]);
}

#[tokio::test]
async fn history_edit_runs_during_a_read_and_the_stale_read_is_read_again() {
    let (_root, core, agent, mut reads, synced) = offline_drain(true);
    let (release, held) = tokio::sync::oneshot::channel();
    *agent.held.lock().unwrap() = Some(("second".into(), held));
    let drain = {
        let core = core.clone();
        let erased: Arc<dyn Agent> = agent.clone();
        let mut synced = synced;
        tokio::spawn(async move {
            let registry = core.registry();
            core.drain(&registry, &erased, &mut synced, None)
                .await
                .map(|()| synced)
        })
    };
    // "first" is written while "second" is read ahead and held.
    assert_eq!(reads.recv().await.as_deref(), Some("first"));
    assert_eq!(reads.recv().await.as_deref(), Some("second"));
    time::timeout(Duration::from_secs(5), async {
        while indexed_mark(&core.store.marks("kiro").unwrap(), "first").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // The edit no longer waits for the held read.
    let during_edit = time::timeout(Duration::from_secs(5), async {
        let _edit = core.begin_history_edit().await;
        core.store.marks("kiro").unwrap()
    })
    .await
    .unwrap();
    assert_eq!(indexed_mark(&during_edit, "second"), None);
    release.send(()).unwrap();
    let synced = time::timeout(Duration::from_secs(5), drain)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!((synced.indexed, synced.scanned), (3, 3));
    // The read that spanned the edit is discarded and read again.
    assert_eq!(agent.reads(), ["first", "second", "second", "third"]);
    let marks = core.store.marks("kiro").unwrap();
    for native in ["first", "second", "third"] {
        assert_eq!(indexed_mark(&marks, native).as_deref(), Some("listed"));
    }
}

#[tokio::test]
async fn transcripts_are_written_once_they_reach_the_byte_budget() {
    // Three transcripts of one 3 MiB item pass 8 MiB far below 64 threads or 2,048 items,
    // and the fourth is read only after they are written.
    let threads = (1..=5).map(|index| (format!("large-{index}"), (1, 3 << 20)));
    let seen = indexed_at_each_read(threads.collect()).await;
    assert_eq!(seen, [0, 0, 0, 3, 3]);
}

#[tokio::test]
async fn small_transcripts_are_still_written_by_thread_count() {
    let threads = (0..70).map(|index| (format!("small-{index:02}"), (1, 0)));
    let seen = indexed_at_each_read(threads.collect()).await;
    assert!(
        seen[..BATCH_THREADS].iter().all(|&indexed| indexed == 0),
        "{seen:?}"
    );
    // The 65th is read ahead while the first 64 are written; the rest start after them.
    assert_eq!(&seen[BATCH_THREADS + 1..], [BATCH_THREADS; 5]);
}

#[tokio::test]
async fn an_oversized_transcript_is_written_alone_without_read_ahead() {
    let threads = [("oversized", BATCH_BYTES), ("next", 0), ("last", 0)];
    let threads = threads.map(|(id, extra)| (id.to_owned(), (1, extra)));
    let seen = indexed_at_each_read(threads.to_vec()).await;
    assert_eq!(seen, [0, 1, 1], "written before the next read, without it");
}

#[test]
fn transcript_size_counts_tool_output_and_a_fixed_cost_per_item() {
    let output = "y".repeat(1 << 20);
    let call = arco_proto::ToolCall {
        call_id: "call".into(),
        kind: arco_proto::ToolKind::Execute,
        name: None,
        title: "run".into(),
        status: arco_proto::ToolStatus::Completed,
        input: Some(json!({ "command": "ls" })),
        output: Some(json!({ "stdout": output.clone() })),
        content: vec![ToolContent::Terminal {
            command: None,
            cwd: None,
            output,
            output_deferred: None,
            exit_code: Some(0),
        }],
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    };
    let transcript = Transcript {
        items: vec![arco_agent_api::ItemDraft {
            id: "1".into(),
            ts: None,
            turn_id: None,
            kind: ItemKind::ToolCall(call),
        }],
        ..Transcript::default()
    };
    // The id, the title, `command` with `ls`, `stdout` with its text, and the terminal text.
    let text = 1 + 3 + 9 + 6 + (1 << 20) + (1 << 20);
    assert_eq!(transcript_bytes(&transcript), ITEM_BYTES + text);
}
