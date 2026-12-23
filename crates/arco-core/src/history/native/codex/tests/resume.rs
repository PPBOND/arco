use super::*;
use std::io::Write;

const ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";

#[test]
fn a_scan_that_knows_the_rows_lists_what_a_fresh_one_lists() {
    let root = tempfile::tempdir().unwrap();
    let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, source, title, preview, first_user_message,
                name, archived, updated_at_ms, \"odd \"\"name\"\"\");",
        )
        .unwrap();
    let long = "长".repeat(5000);
    for (id, source) in [("kept", "cli"), ("gone", "cli"), ("web", "chatgpt")] {
        state
            .execute(
                "INSERT INTO threads VALUES (?1,?2,?3,?3,?3,NULL,0,1,NULL)",
                [id, source, &long],
            )
            .unwrap();
    }
    let cache = StoreCache::default();
    let scan = || {
        let known = super::super::inventory(root.path(), false, &cache).unwrap();
        let fresh = inventory(root.path(), false).unwrap();
        let list = |found: &Inventory| {
            let mut rows: Vec<_> = found
                .files
                .iter()
                .map(|(id, file)| {
                    let record = file.record.clone().unwrap();
                    (
                        id.clone(),
                        file.mark.clone(),
                        file.archived,
                        record.title,
                        record.preview,
                    )
                })
                .collect();
            rows.sort();
            rows
        };
        let rows = list(&known);
        assert_eq!(rows, list(&fresh));
        rows
    };
    let first = scan();
    assert_eq!(scan(), first);
    let kept = first.iter().find(|row| row.0 == "kept").unwrap();
    assert_eq!(kept.3.chars().count(), SessionRecord::TITLE_CHARS);
    assert_eq!(
        kept.4.as_ref().unwrap().chars().count(),
        SessionRecord::PREVIEW_CHARS
    );
    let mut previous = first;
    for change in [
        // Renaming a conversation changes neither its other columns nor its time.
        "UPDATE threads SET title='Short' WHERE id='kept'",
        "UPDATE threads SET name='Named' WHERE id='kept'",
        "UPDATE threads SET archived=1 WHERE id='kept'",
        "UPDATE threads SET updated_at_ms=2 WHERE id='kept'",
        "DELETE FROM threads WHERE id='gone'",
    ] {
        state.execute(change, []).unwrap();
        let next = scan();
        assert_ne!(next, previous, "{change}");
        previous = next;
    }
    assert_eq!(previous.len(), 1);
    assert_eq!((previous[0].2, previous[0].3.as_str()), (true, "Named"));
}

#[test]
fn usage_continues_from_the_last_read_and_restarts_after_a_rewrite() {
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join(format!("rollout-2026-09-07T00-00-00-{ID}.jsonl"));
    let parts = std::slice::from_ref(&path);
    let event = |payload: Value| json!({"type":"event_msg","payload":payload}).to_string();
    let tokens = |output: u64| {
        event(json!({"type":"token_count","info":{"total_token_usage":{"output_tokens":output}}}))
    };
    let turn = |kind: &str, id: &str| event(json!({"type":kind,"turn_id":id,"duration_ms":2000}));
    let append = |text: &str| {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    let cache = StoreCache::default();
    // Whatever was read before, the result is that of reading the whole file.
    let read = |wanted: &str| {
        let followed = cache.usage(parts, Some(wanted)).unwrap();
        let fresh = StoreCache::default().usage(parts, Some(wanted)).unwrap();
        assert_eq!(followed.usage, fresh.usage);
        assert_eq!(followed.items.len(), fresh.items.len());
        let output = followed.usage.total.and_then(|total| total.output);
        let speed = followed.usage.output_speed.map(|speed| speed.tokens);
        (output, speed, followed.items.len())
    };
    // A quote of an event in tool output is not an event.
    let quoted =
        json!({"type":"response_item","payload":{"type":"message","text":turn("turn_failed","a")}});
    append(&format!(
        "{quoted}\n{}\n{}\n",
        tokens(100),
        turn("task_started", "a")
    ));
    assert_eq!(read("a"), (Some(100), None, 0));
    append(&format!("{}\n", tokens(150)));
    assert_eq!(read("a"), (Some(150), None, 0));
    // The turn began before the last read, and its end is still being written.
    let end = turn("task_complete", "a");
    append(&end[..20]);
    assert_eq!(read("a"), (Some(150), None, 0));
    append(&end[20..]);
    assert_eq!(read("a"), (Some(150), Some(50), 1));
    append("\n");
    assert_eq!(read("a"), (Some(150), Some(50), 1));
    append(&format!(
        "{}\n{}\n",
        turn("task_started", "b"),
        turn("turn_aborted", "b")
    ));
    // The projection can still be at the turn before.
    assert_eq!(read("a").2, 1);
    assert_eq!(read("b").2, 1);
    fs::write(&path, format!("{}\n", tokens(7))).unwrap();
    assert_eq!(read("a"), (Some(7), None, 0));
}
