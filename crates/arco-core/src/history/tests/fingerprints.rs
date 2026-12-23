use super::*;

#[test]
fn record_fingerprints_are_fixed_size_and_detect_every_change_bearing_field() {
    let original = record("same-id");
    let mark = record_mark(&original);
    assert_eq!(mark.len(), 64);
    assert!(
        mark.bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    assert_eq!(mark, record_mark(&original.clone()));
    let mut variants = vec![original.clone(); 11];
    variants[0].updated_at += 1;
    variants[1].created_at = Some(0);
    variants[2].title.push_str(" changed");
    variants[3].source = ThreadSource::Exec;
    variants[4].origin = Some("other origin".into());
    variants[5].cwd = Some("another/path".into());
    variants[6].resumable = false;
    variants[7].parent_native_id = Some("parent".into());
    variants[8].model = Some("model".into());
    variants[9].preview = Some("preview".into());
    variants[10].internal = true;
    for (index, changed) in variants.into_iter().enumerate() {
        let next = record_mark(&changed);
        assert_eq!(next.len(), 64);
        assert_ne!(mark, next, "field {index}");
    }
    let mut huge = original;
    huge.title = "large metadata \"中文\"\\\n".repeat(100_000);
    assert!(huge.title.len() > 2 * 1024 * 1024);
    let huge_mark = record_mark(&huge);
    assert_eq!(huge_mark.len(), 64);
    assert_eq!(huge_mark, record_mark(&huge));
    huge.title.push('x');
    assert_ne!(record_mark(&huge), huge_mark);
}

#[test]
fn streamed_fingerprints_frame_fields_and_keep_linear_work_with_large_sidechains() {
    use std::io::Write;
    let fields = |domain, first: &[u8], second: &[u8]| {
        let mut mark = Fingerprint::new(domain);
        mark.field(first);
        mark.field(second);
        mark.finish()
    };
    assert_ne!(fields("a", b"ab", b"c"), fields("a", b"a", b"bc"));
    assert_ne!(fields("a", b"ab", b"c"), fields("b", b"ab", b"c"));
    let mut whole = Fingerprint::new("stream");
    whole.write_all(b"same bytes").unwrap();
    let mut chunks = Fingerprint::new("stream");
    for chunk in [b"same".as_slice(), b" ", b"bytes"] {
        chunks.write_all(chunk).unwrap();
    }
    assert_eq!(whole.finish(), chunks.finish());
    let large = |count: u64| {
        let mut mark = Fingerprint::new("history.claude-sidechains.v1");
        let payload = [b'x'; 256];
        for index in 0..count {
            mark.field(&index.to_le_bytes());
            mark.field(&payload);
        }
        assert!(
            std::mem::size_of_val(&mark) <= 256,
            "Digest state does not grow with input"
        );
        mark
    };
    let once = large(8192);
    let twice = large(16384);
    let initial = Fingerprint::new("history.claude-sidechains.v1");
    assert!(once.bytes > 2 * 1024 * 1024);
    assert_eq!(
        twice.bytes - initial.bytes,
        2 * (once.bytes - initial.bytes)
    );
    assert_eq!(
        twice.writes - initial.writes,
        2 * (once.writes - initial.writes)
    );
    assert_eq!(once.finish().len(), 64);
    assert_eq!(twice.finish().len(), 64);
}

#[tokio::test]
async fn fingerprint_marks_share_failure_cache_and_indexed_equality_without_reindexing() {
    let root = tempfile::tempdir().unwrap();
    let agent = CountingAgent::new("kiro", vec![record("fingerprint")]);
    agent.read_error.store(true, Ordering::SeqCst);
    let erased: Arc<dyn Agent> = agent.clone();
    let registry = Registry::new([erased.clone()]).unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let registry = core.registry();
    core.remember_created_here("kiro:fingerprint");
    let mut first = core
        .scan(&registry, &erased, true, true, &PastReads::default())
        .await
        .unwrap();
    assert_eq!(first.queue.len(), 1);
    let original = first.queue[0].1.clone();
    assert_eq!(original.strip_suffix("|arco").unwrap().len(), 64);
    core.drain(&registry, &erased, &mut first, None)
        .await
        .unwrap();
    assert_eq!((agent.reads(), first.failed), (1, 1));
    let mut past = PastReads::default();
    past.record(&mut first);
    assert_eq!(past.failed["kiro:fingerprint"], original);
    let same = core
        .scan(&registry, &erased, true, true, &past)
        .await
        .unwrap();
    assert!(same.queue.is_empty());
    assert_eq!(agent.reads(), 1);
    agent.listing.lock().unwrap()[0].title.push_str(" changed");
    agent.read_error.store(false, Ordering::SeqCst);
    let mut changed = core
        .scan(&registry, &erased, true, true, &past)
        .await
        .unwrap();
    assert_eq!(changed.queue.len(), 1);
    let next = changed.queue[0].1.clone();
    assert_ne!(original, next);
    core.drain(&registry, &erased, &mut changed, None)
        .await
        .unwrap();
    assert_eq!((agent.reads(), changed.indexed), (2, 1));
    let stored = core.store.marks("kiro").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].1.as_deref(), Some(next.as_str()));
    assert_eq!(stored[0].2, stored[0].1);
    let again = core
        .scan(&registry, &erased, true, true, &past)
        .await
        .unwrap();
    assert!(again.queue.is_empty());
    assert_eq!(agent.reads(), 2);
    assert_eq!(
        core.store.get("kiro:fingerprint").unwrap().unwrap().source,
        ThreadSource::Arco
    );
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn compact_compressed_marks_keep_projection_fallback_and_status_tags() {
    let root = tempfile::tempdir().unwrap();
    let native = root.path().join("codex");
    fs::create_dir(&native).unwrap();
    let agent = CountingAgent::new("codex", Vec::new());
    let registry = Registry::new([agent as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![native.clone()]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let thread = summary("codex", record("compressed"));
    let plain = native_mark("plain source");
    core.store
        .mark(&thread, None, &plain, &thread.title)
        .unwrap();
    assert_eq!(core.history_projection(&thread).await, Some((native, None)));
    let compressed = combined_mark(
        &record_mark(&record("compressed")),
        &native_mark("source:compressed:spawn-activity"),
    );
    assert_eq!(compressed.strip_suffix(":compressed").unwrap().len(), 64);
    core.store
        .mark(&thread, None, &format!("{compressed}|arco"), &thread.title)
        .unwrap();
    assert!(core.history_projection(&thread).await.is_none());
    let unreadable = format!("unreadable:{compressed}|arco");
    assert!(unreadable.starts_with("unreadable:"));
    assert_eq!(
        unreadable
            .strip_prefix("unreadable:")
            .unwrap()
            .strip_suffix("|arco"),
        Some(compressed.as_str())
    );
    assert!(unreadable.len() <= 92);
}

#[cfg(feature = "acp")]
#[tokio::test]
async fn compact_unreadable_native_marks_retry_only_after_source_change() {
    let root = tempfile::tempdir().unwrap();
    let native = root.path().join("dsh");
    let id = "session-00000000-0000-4000-8000-000000000009";
    let (log, agent) = unreadable_rollout(&native, id);
    let registry = Registry::new([agent.clone()])
        .unwrap()
        .watch_history("deepseek", vec![native]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let registry = core.registry();
    let thread_id = format!("deepseek:{id}");
    core.remember_created_here(&thread_id);
    // `history_mark` exists only with Codex support. Read the same column through the agent's marks.
    let stored_mark = |core: &Core| {
        let marks = core.store.marks("deepseek").unwrap();
        marks
            .into_iter()
            .find(|(id, ..)| *id == thread_id)
            .and_then(|(_, mark, _)| mark)
    };
    let broken = core
        .scan(&registry, &agent, true, true, &PastReads::default())
        .await
        .unwrap();
    assert_eq!(broken.failed, 1);
    assert!(broken.queue.is_empty());
    let first = stored_mark(&core).unwrap();
    assert_eq!(
        first
            .strip_prefix("unreadable:")
            .unwrap()
            .strip_suffix("|arco")
            .unwrap()
            .len(),
        64
    );
    let same = core
        .scan(&registry, &agent, true, true, &PastReads::default())
        .await
        .unwrap();
    assert_eq!(same.failed, 0);
    assert!(same.queue.is_empty());
    assert_eq!(stored_mark(&core).unwrap(), first);
    let header = json!({"type":"session","version":4,"id":id,"cwd":root.path(),"createdAt":999});
    fs::write(
        &log,
        zstd::encode_all(format!("{header}\n").as_bytes(), 1).unwrap(),
    )
    .unwrap();
    let fixed = core
        .scan(&registry, &agent, true, true, &PastReads::default())
        .await
        .unwrap();
    assert_eq!(fixed.failed, 0);
    assert_eq!(fixed.queue.len(), 1);
    assert_ne!(fixed.queue[0].1, first);
    assert!(!fixed.queue[0].1.starts_with("unreadable:"));
    assert_eq!(fixed.queue[0].1.strip_suffix("|arco").unwrap().len(), 64);
}

#[cfg(feature = "acp")]
fn unreadable_rollout(native: &std::path::Path, id: &str) -> (std::path::PathBuf, Arc<dyn Agent>) {
    let log = native
        .join("sessions/project")
        .join(id)
        .join("session.v4.jsonl.zstd");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, b"invalid compressed frame").unwrap();
    let agent: Arc<dyn Agent> = Arc::new(InventoryAgent {
        id: "deepseek",
        auth: Mutex::new(None),
        listing: Mutex::new(Ok(SessionPage {
            sessions: vec![record(id)],
            ..Default::default()
        })),
        initial_usage: None,
    });
    (log, agent)
}

#[tokio::test]
async fn purge_cleans_local_records_only_after_the_agent_deletes_the_session() {
    use arco_proto::{RawDirection, RawEntry};

    let root = tempfile::tempdir().unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "codex",
        auth: Mutex::new(None),
        listing: Mutex::new(Err(internal("Native deletion failed"))),
        initial_usage: None,
    });
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let core = Core::new(home, registry);
    let native = record("purge-fixture");
    let thread = summary("codex", native.clone());
    core.store
        .mark(&thread, None, "mark", &thread.title)
        .unwrap();
    core.home
        .write_raw(
            &thread.id,
            &[RawEntry {
                ts: 0,
                direction: RawDirection::Received,
                text: "fixture log".into(),
            }],
        )
        .unwrap();
    let actor = core.thread(&thread.id).await.unwrap();

    assert!(actor.purge(false).await.is_err());
    assert!(!core.thread_deleted(&thread.id));
    assert_eq!(core.home.read_raw(&thread.id).unwrap().len(), 1);

    *agent.listing.lock().unwrap() = Ok(SessionPage {
        sessions: vec![native],
        ..Default::default()
    });
    actor.purge(false).await.unwrap();
    assert!(agent.list(None).await.unwrap().sessions.is_empty());
    assert!(core.store.get(&thread.id).unwrap().is_none());
    assert!(core.home.read_raw(&thread.id).unwrap().is_empty());
    assert!(core.sessions.get(&thread.id).is_none());

    *agent.listing.lock().unwrap() = Ok(SessionPage {
        sessions: vec![record("purge-fixture")],
        ..Default::default()
    });
    verify_purge(core, thread).await
}

async fn verify_purge(core: Arc<crate::service::Core>, thread: arco_proto::ThreadSummary) {
    use arco_proto::rpc::ThreadSetDeletedParams;
    core.refresh_history().await;
    core.thread_changed(thread.clone());
    assert!(core.store.get(&thread.id).unwrap().is_none());

    core.store
        .mark(&thread, None, "stale", &thread.title)
        .unwrap();
    assert!(
        core.set_thread_deleted(ThreadSetDeletedParams {
            thread_id: thread.id,
            deleted: false,
            purge: None,
            force: None,
        })
        .is_err()
    );
}
