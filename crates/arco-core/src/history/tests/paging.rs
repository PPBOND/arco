use super::*;

#[cfg(feature = "codex")]
#[tokio::test]
async fn cancelled_page_readers_hold_capacity_until_blocking_work_finishes() {
    let gate = Arc::new(tokio::sync::Semaphore::new(2));
    let (started, mut starts) = mpsc::unbounded_channel();
    let mut releases = Vec::new();
    let mut readers = Vec::new();
    for index in 0..2 {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        releases.push(release);
        let gate = gate.clone();
        let started = started.clone();
        readers.push(tokio::spawn(blocking_history(
            gate,
            job("test-reader", "codex", None),
            move || {
                started.send(index).unwrap();
                let _ = wait.recv();
                Ok(())
            },
        )));
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        for _ in 0..2 {
            starts.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    for reader in readers {
        reader.abort();
        assert!(reader.await.unwrap_err().is_cancelled());
    }
    assert_eq!(gate.available_permits(), 0);
    let third = tokio::spawn(blocking_history(
        gate.clone(),
        job("test-reader", "codex", None),
        move || {
            started.send(2).unwrap();
            Ok(42)
        },
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), starts.recv())
            .await
            .is_err()
    );
    drop(releases);
    verify_permits(third, gate).await
}

#[cfg(feature = "codex")]
async fn verify_permits(
    third: tokio::task::JoinHandle<std::result::Result<i32, arco_agent_api::AgentError>>,
    gate: Arc<tokio::sync::Semaphore>,
) {
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), third)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        42
    );
    let finished = tokio::time::timeout(Duration::from_secs(5), gate.clone().acquire_many_owned(2))
        .await
        .unwrap()
        .unwrap();
    drop(finished);
    assert_eq!(gate.available_permits(), 2);
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn cancelling_a_cooperative_history_reader_releases_capacity_after_actual_exit() {
    let gate = Arc::new(tokio::sync::Semaphore::new(1));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = exited.clone();
    let reader = tokio::spawn(blocking_history(
        gate.clone(),
        job("cancel-reader", "codex", None),
        move || {
            let _ = started_tx.send(());
            while arco_agent_api::blocking::check().is_ok() {
                std::thread::yield_now();
            }
            finished.store(true, Ordering::Release);
            arco_agent_api::blocking::check()
        },
    ));
    started_rx.await.unwrap();
    reader.abort();
    assert!(reader.await.unwrap_err().is_cancelled());
    let permit = tokio::time::timeout(Duration::from_secs(5), gate.clone().acquire_owned())
        .await
        .unwrap()
        .unwrap();
    assert!(exited.load(Ordering::Acquire));
    drop(permit);
    assert_eq!(
        blocking_history(gate, job("next-reader", "codex", None), || Ok(42))
            .await
            .unwrap(),
        42
    );
}

#[test]
fn native_history_watch_ignores_sqlite_shared_memory_but_keeps_wal_changes() {
    for name in [
        "state_5.sqlite",
        "state_5.sqlite-wal",
        "thread_history_1.sqlite-wal",
        "rollout-2026-12-04.jsonl",
    ] {
        assert!(relevant("codex", Path::new(name)), "{name}");
    }
    for name in [
        "state_5.sqlite-shm",
        "thread_history_1.sqlite-shm",
        "codex.db-shm",
    ] {
        assert!(!relevant("codex", Path::new(name)), "{name}");
    }
}
