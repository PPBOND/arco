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

#[tokio::test]
async fn only_a_matching_public_spawn_supplies_the_task_on_the_oldest_page_and_replay() {
    use arco_proto::{LinkConfidence, MessageSource, ThreadParent};
    use std::sync::Arc;

    let root = tempfile::tempdir().unwrap();
    let native = root.path().join("codex");
    fs::create_dir(&native).unwrap();
    child(&native);
    let agent: Arc<dyn arco_agent_api::Agent> =
        Arc::new(arco_agent_codex::CodexAgent::from_spec(None));
    let registry = crate::registry::Registry::new([agent.clone()])
        .unwrap()
        .watch_history("codex", vec![native.clone()]);
    let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let core = crate::Core::new(home, registry);
    let mut summary = crate::sessions::new_summary("codex", ID, "Review".into(), None);
    summary.parent = Some(ThreadParent {
        thread_id: "codex:parent".into(),
        call_id: Some("spawn".into()),
        delegated: false,
        confidence: LinkConfidence::Exact,
    });
    let write = |tool: &str, receiver: &str, status: &str, prompt: Option<&str>| {
        let history = Connection::open(native.join("thread_history_1.sqlite")).unwrap();
        let call = json!({"type":"collabAgentToolCall","id":"spawn","tool":tool,
            "status":status,"receiverThreadIds":[receiver],"prompt":prompt});
        history
            .execute("DELETE FROM thread_items WHERE thread_id='parent'", [])
            .unwrap();
        history.execute(
            "INSERT INTO thread_items VALUES ('parent',1,?1,'turn',NULL,1,NULL,'collabAgentToolCall')",
            [call.to_string()],
        ).unwrap();
    };
    let prompt = Some("  Check the licence.\nReport the result.  ");
    for (tool, receiver, status, text) in [
        ("wait", ID, "completed", prompt),
        ("spawnAgent", "other", "completed", prompt),
        ("spawnAgent", ID, "failed", prompt),
        ("spawnAgent", ID, "completed", None),
    ] {
        write(tool, receiver, status, text);
        let history = core.read_history_items(&agent, &summary).await.unwrap();
        assert_eq!(history.items[0].id, "reply-2");
    }
    write("spawnAgent", ID, "completed", prompt);
    let latest = core
        .read_history_page(&summary, u64::MAX, 2, true)
        .await
        .unwrap();
    assert!(latest.has_more);
    assert_eq!(latest.items[0].id, "reply-5");
    let before = latest.items[0].ordinal;
    let oldest = core
        .read_history_page(&summary, before, 2, false)
        .await
        .unwrap();
    assert!(!oldest.has_more);
    assert_eq!(oldest.items[0].id, "codex-spawn:spawn");
    assert_eq!(text(&oldest.items[0].kind), prompt);
    assert!(matches!(&oldest.items[0].kind, ItemKind::UserMessage {
        from: Some(MessageSource::Parent { thread_id }), ..
    } if thread_id == "codex:parent"));
    let history = core.read_history_items(&agent, &summary).await.unwrap();
    let pages = oldest.items.iter().chain(&latest.items);
    assert!(pages.map(|i| &i.id).eq(history.items.iter().map(|i| &i.id)));
    assert_eq!(history.items[0].kind, oldest.items[0].kind);
}
