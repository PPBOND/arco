use super::*;
use arco_proto::{LastTurn, StopReason, ThreadStatus};

/// A conversation whose last turn failed at 100,000 and that Arco no longer runs.
fn failed() -> ThreadSummary {
    let mut thread = batch_thread(0);
    thread.status = ThreadStatus::Error;
    thread.unseen_failure_id = Some("news".into());
    thread.last_turn = Some(LastTurn {
        stop_reason: StopReason::Error,
        ended_at: 100_000,
        error: Some("The limit is reached".into()),
        for_user: false,
    });
    thread
}

/// The agent's own history, in which the user last wrote at this time.
fn history(thread: &ThreadSummary, mark: &str, prompted_at: Option<i64>) -> IndexedHistory {
    IndexedHistory {
        thread: thread.clone(),
        mark: mark.into(),
        projection: Projection {
            prompted_at,
            ..batch_projection(thread)
        },
        usage: Default::default(),
        title: thread.title.clone(),
    }
}

#[test]
fn a_failure_lasts_until_the_user_goes_on_elsewhere() {
    let index = Index::temporary();
    let failed = failed();
    index.attached(&failed, &failed.title).unwrap();
    let stored = || index.get(&failed.id).unwrap().unwrap();
    assert_eq!(stored(), failed);
    assert_eq!(index.unseen_failures().unwrap(), [failed.id.as_str()]);

    // Agents write to their files at other times too, and only list what they have.
    let mut listed = batch_thread(0);
    listed.updated_at = 900_000;
    index.mark(&listed, None, "two", &listed.title).unwrap();
    for (mark, prompted_at) in [
        ("two", None),
        ("three", Some(99_000)),
        ("four", Some(100_400)),
    ] {
        let history = history(&listed, mark, prompted_at);
        index.index_histories(&[history]).unwrap();
        assert_eq!(stored().last_turn, failed.last_turn, "{mark}");
        assert_eq!(stored().status, ThreadStatus::Error, "{mark}");
        assert_eq!(index.unseen_failures().unwrap().len(), 1, "{mark}");
    }

    let changes = index
        .index_histories(&[history(&listed, "five", Some(160_000))])
        .unwrap();
    let thread = stored();
    assert_eq!(
        (thread.status, thread.last_turn),
        (ThreadStatus::Idle, None)
    );
    assert!(index.unseen_failures().unwrap().is_empty());
    assert_eq!(changes.upserted, [stored()], "clients hear of it");
    // It is no refusal either, which only the history could take back.
    index.mark(&listed, None, "six", &listed.title).unwrap();
    assert_eq!(stored().status, ThreadStatus::Idle);
}

#[test]
fn a_seen_failure_is_no_news_but_still_one() {
    let index = Index::temporary();
    let failed = failed();
    index.attached(&failed, &failed.title).unwrap();
    assert!(!index.acknowledge_failure(&failed.id, "another").unwrap());
    assert!(index.acknowledge_failure(&failed.id, "news").unwrap());
    assert!(!index.acknowledge_failure(&failed.id, "news").unwrap());
    assert!(index.unseen_failures().unwrap().is_empty());
    let stored = index.get(&failed.id).unwrap().unwrap();
    assert_eq!(stored.status, ThreadStatus::Error);
    assert_eq!(stored.last_turn, failed.last_turn);
}

/// Every client that connects asks for them.
#[test]
fn unseen_failures_are_found_without_reading_other_summaries() {
    let index = Index::temporary();
    let conn = index.0.lock().unwrap();
    let query = "EXPLAIN QUERY PLAN
        SELECT id FROM threads WHERE summary->>'unseenFailureId' IS NOT NULL";
    let mut plan = conn.prepare(query).unwrap();
    let steps = collect(&mut plan, [], |row| row.get::<_, String>(3)).unwrap();
    assert!(steps[0].contains("USING INDEX threads_failed"), "{steps:?}");
}
