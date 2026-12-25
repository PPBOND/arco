use super::*;
use arco_proto::rpc::ThreadItemsResult;

const ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";

fn letter(ordinal: i64, id: &str, author: &str, recipient: &str, content: Value) -> String {
    // Codex writes the kind of a record first.
    format!(
        r#"{{"timestamp":"2026-12-24T00:24:03.869Z","ordinal":{ordinal},"type":"response_item","payload":{{"type":"agent_message","id":"{id}","author":"{author}","recipient":"{recipient}","content":{content}}}}}"#
    )
}

fn plain(text: &str) -> Value {
    json!([{"type":"input_text","text":text}])
}

/// A child whose projection holds three replies, and the rollout that they come from.
fn child(root: &Path) -> PathBuf {
    let history = Connection::open(root.join("thread_history_1.sqlite")).unwrap();
    history
        .execute_batch(
            "CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT,
                turn_id TEXT, started_at_ms INTEGER, created_at_ms INTEGER,
                completed_at_ms INTEGER, item_type TEXT)",
        )
        .unwrap();
    for ordinal in [2, 5, 9] {
        let item = json!({"type":"agentMessage","id":format!("reply-{ordinal}"),"text":"Reply"});
        history
            .execute(
                "INSERT INTO thread_items VALUES (?1,?2,?3,'turn',NULL,1,NULL,'agentMessage')",
                rusqlite::params![ID, ordinal, item.to_string()],
            )
            .unwrap();
    }
    let encrypted = json!([
        {"type":"input_text","text":"Message Type: NEW_TASK\nTask name: /root/a\nSender: /root\nPayload:\n"},
        {"type":"encrypted_content","encrypted_content":"secret"}]);
    let from_codex = plain(
        "Message Type: MESSAGE\nTask name: /root/a\nSender: /root\nPayload:\nFrom the parent",
    );
    let head = json!({"timestamp":"2026-12-24T00:24:02Z","ordinal":0,"type":"session_meta",
        "payload":{"id":ID,"source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}});
    let lines = [
        head.to_string(),
        letter(1, "task", "/root", "/root/a", encrypted),
        letter(
            4,
            "said",
            "/root",
            "/root/a",
            plain("Also check the README."),
        ),
        letter(6, "below", "/root/a/b", "/root/a", plain("I am done")),
        letter(7, "beside", "/root/ab", "/root/a", plain("Not above")),
        letter(8, "parent", "/root", "/root/a", from_codex),
        letter(11, "late", "/root", "/root/a", plain("One more thing")),
    ];
    let folder = root.join("sessions/2026/12/24");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("rollout-2026-12-24T00-24-02-{ID}.jsonl"));
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    path
}

fn text(kind: &ItemKind) -> Option<&str> {
    let ItemKind::UserMessage { content, .. } = kind else {
        return None;
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("{content:?}")
    };
    Some(text)
}

#[test]
fn messages_from_above_show_where_the_child_read_them() {
    let root = tempfile::tempdir().unwrap();
    let path = child(root.path());
    let history = fallback(root.path(), ID, Some(vec![path]), false)
        .unwrap()
        .unwrap();
    let ids: Vec<_> = history.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(
        ids,
        ["reply-2", "said", "reply-5", "parent", "reply-9", "late"]
    );
    let words: Vec<_> = history.items.iter().filter_map(|i| text(&i.kind)).collect();
    assert_eq!(
        words,
        [
            "Also check the README.",
            "From the parent",
            "One more thing"
        ]
    );
    assert!(history.items.iter().all(|item| item.ts.is_some()));
}

#[test]
fn a_page_holds_the_messages_of_its_own_stretch() {
    let root = tempfile::tempdir().unwrap();
    let parts = vec![child(root.path())];
    let cache = StoreCache::default();
    let page = |before: u64, limit: usize| -> ThreadItemsResult {
        ProjectionCache::default()
            .page(
                root.path(),
                (ID, false),
                &parts,
                &cache,
                (before, limit),
                true,
            )
            .unwrap()
            .unwrap()
    };
    let ids = |page: &ThreadItemsResult| -> Vec<String> {
        assert!(page.items.is_sorted_by_key(|item| item.ordinal));
        page.items.iter().map(|item| item.id.clone()).collect()
    };
    let latest = page(u64::MAX, 2);
    assert_eq!(ids(&latest), ["reply-5", "parent", "reply-9", "late"]);
    assert!(latest.has_more);
    let earlier = page(latest.items[0].ordinal, 2);
    assert_eq!(ids(&earlier), ["reply-2", "said"]);
    assert!(!earlier.has_more);
}
