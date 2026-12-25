use super::*;
use arco_proto::ThreadStatus;

#[test]
fn summaries_stored_with_whole_messages_shrink_once() {
    let index = Index::temporary();
    let threads: Vec<_> = (0..70).map(batch_thread).collect();
    for thread in &threads {
        index.mark(thread, None, "listed", &thread.title).unwrap();
    }
    let long = "字".repeat(9000);
    index
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE threads SET summary=json_set(summary,'$.title',?1,'$.preview',
                iif(rowid % 2, ?1, NULL)) WHERE id<>?2",
            [&long, &threads[0].id],
        )
        .unwrap();
    assert!(
        index.shorten_summaries().unwrap(),
        "one batch is not enough"
    );
    assert!(!index.shorten_summaries().unwrap());
    let mut previews = 0;
    for thread in &threads {
        let stored = index.get(&thread.id).unwrap().unwrap();
        if thread.id == threads[0].id {
            assert_eq!(&stored, thread);
            continue;
        }
        assert_eq!(stored.title, "字".repeat(512));
        assert_eq!(stored.updated_at, thread.updated_at);
        if let Some(preview) = stored.preview {
            assert_eq!(preview.chars().count(), 2048);
            previews += 1;
        }
    }
    assert!((1..69).contains(&previews));
    let marks = index.marks("codex").unwrap();
    assert!(
        marks
            .iter()
            .all(|(_, mark, _)| mark.as_deref() == Some("listed"))
    );
}

#[test]
fn a_refused_run_stays_failed_until_its_history_is_read_again() {
    let index = Index::temporary();
    let mut thread = batch_thread(0);
    thread.source = ThreadSource::Exec;
    let status = || index.get(&thread.id).unwrap().unwrap().status;
    let list = |mark: &str| {
        let mark = NativeMark {
            thread: thread.clone(),
            hint: None,
            mark: mark.into(),
            title: thread.title.clone(),
            indexed: false,
        };
        index.mark_many(&[mark]).unwrap();
    };
    let read = |mark: &str, refused| {
        let projection = Projection {
            refused,
            ..batch_projection(&thread)
        };
        index
            .index(&thread, Some(mark), &projection, &thread.title)
            .unwrap();
    };
    list("first");
    assert_eq!(status(), ThreadStatus::Idle);
    read("first", true);
    assert_eq!(status(), ThreadStatus::Error);
    // A listing only shows that the file changed.
    list("second");
    assert_eq!(status(), ThreadStatus::Error);
    read("second", false);
    assert_eq!(status(), ThreadStatus::Idle);

    // The states of a session that Arco attached still end with it.
    read("second", true);
    let mut live = thread.clone();
    live.live = true;
    live.status = ThreadStatus::Running;
    index.attached(&live, &live.title).unwrap();
    assert_eq!(status(), ThreadStatus::Running);
    live.live = false;
    live.status = ThreadStatus::Error;
    index.attached(&live, &live.title).unwrap();
    assert_eq!(status(), ThreadStatus::Idle);
}
