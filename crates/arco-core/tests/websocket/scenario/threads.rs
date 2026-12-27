use super::*;

pub(super) async fn authenticate(
    cwd: &Path,
    first: &mut Client,
    fake: &Fake,
    second: &mut Client,
    fake_bin: &Path,
) -> (Value, Value) {
    let content = json!([{"type": "text", "text": "  Exact \r\nテキスト \"\u{1f30d}\"\n"}, {"type": "file", "path": "file.rs", "name": null}]);
    let start =
        json!({"agentId": "fake", "cwd": cwd, "content": content, "options": {"model": "chosen"}});
    assert_eq!(
        first.request("threads.start", start.clone()).await["error"]["code"],
        "auth_required"
    );
    first.until_agent_auth("required").await;
    let auth_id = first
        .send_request(
            "agents.authenticate",
            json!({"agentId": "fake", "methodId": "fake-login"}),
        )
        .await;
    first.call("projects.list", json!({})).await;
    assert!(!fake.authenticated.load(Ordering::Relaxed));
    second.call("projects.add", json!({"path": fake_bin})).await;
    let updated = first.recv().await;
    assert_eq!(updated["event"], "projects.updated");
    let auth = first.recv_response(auth_id).await;
    assert!(auth["error"].is_null());
    first.until_agent_auth("ok").await;
    (content, start)
}

pub(super) async fn first_turn(
    first: &mut Client,
    id: &str,
    observer: &mut Client,
    fake: &Fake,
    content: &Value,
) -> u64 {
    let mut seq = 0;
    let mut delta = String::new();
    let mut start_statuses = Vec::new();
    loop {
        let (next_seq, event) = first.thread_event(id).await;
        assert_eq!(next_seq, seq + 1);
        seq = next_seq;
        if event["type"] == "text_delta" {
            delta.push_str(event["delta"].as_str().unwrap());
        }
        if let Some(status) = event["thread"]["status"].as_str() {
            if start_statuses.last().is_none_or(|last| last != status) {
                start_statuses.push(status.to_owned());
            }
            if status == "awaiting_input" {
                break;
            }
        }
    }
    assert_eq!(delta, "Fake stream");
    assert_eq!(start_statuses, ["idle", "running", "awaiting_input"]);
    loop {
        let frame = observer.recv().await;
        assert_ne!(frame["event"], "thread.completed");
        if frame["event"] == "threads.upserted"
            && frame["data"]["threads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|thread| thread["id"] == id && thread["status"] == "awaiting_input")
        {
            break;
        }
    }
    assert_eq!(
        serde_json::to_value(&fake.prompts.lock().unwrap()[0]).unwrap(),
        *content
    );
    seq
}

pub(super) async fn pending_attention(
    second: &mut Client,
    id: &str,
    seq: u64,
    content: &Value,
    first: &mut Client,
    fake: &Fake,
) {
    let opened = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(opened["seq"], seq);
    assert_eq!(opened["thread"]["title"], "Agent title");
    assert_eq!(opened["thread"]["model"], "chosen");
    assert_eq!(opened["items"][0]["content"], *content);
    assert_eq!(opened["items"][1]["text"], "Fake stream");
    assert_eq!(opened["items"][2]["resolution"], Value::Null);
    let filtered = second
        .call("threads.list", json!({"sources": ["cli"]}))
        .await;
    assert!(
        filtered["threads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|thread| thread["id"] != id)
    );
    let attention = second.call("threads.active", json!({})).await;
    assert_eq!(attention["threads"][0]["id"], id);
    assert_eq!(attention["threads"][0]["status"], "awaiting_input");
    assert!(attention["nextCursor"].is_null());
    assert_eq!(
        first
            .request("threads.detach", json!({"threadId": id}))
            .await["error"]["code"],
        "busy"
    );
    assert_eq!(fake.detaches.load(Ordering::Relaxed), 0);
    fake.background.store(true, Ordering::Relaxed);
}

pub(super) async fn resolve_queue(
    id: &str,
    first: &mut Client,
    second: &mut Client,
    content: &Value,
    fake: &Fake,
    mut seq: u64,
) {
    let queued = json!({
        "threadId": id,
        "content": [{"type": "text", "text": "Queued"}],
        "clientMessageId": "queued-message"
    });
    tokio::join!(
        first.call("threads.send", queued.clone()),
        second.call("threads.send", queued),
    );
    second
        .call(
            "threads.send",
            json!({"threadId": id, "content": [], "clientMessageId": "queued-message", "recoverOnly": true}),
        )
        .await;
    assert_eq!(
        second
            .request(
                "threads.send",
                json!({"threadId": id, "content": content, "clientMessageId": "absent-message", "recoverOnly": true}),
            )
            .await["error"]["code"],
        "delivery_unknown"
    );
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(snapshot["queue"].as_array().unwrap().len(), 1);
    assert_eq!(fake.prompts.lock().unwrap().len(), 1);
    second.call("threads.respond", json!({"threadId": id, "requestId": "permission", "resolution": {"type": "selected", "optionId": "allow"}})).await;
    let mut resolved = false;
    loop {
        let (next_seq, event) = first.thread_event(id).await;
        assert_eq!(next_seq, seq + 1);
        seq = next_seq;
        resolved |= event["item"]["resolution"]["optionId"] == "allow";
        if event["item"]["content"][0]["text"] == "Queued" {
            break;
        }
    }
    assert!(resolved);
}

pub(super) async fn detach(
    second: &mut Client,
    id: &str,
    observer: &mut Client,
    reopened: &Value,
    fake: &Fake,
    first: &mut Client,
) {
    let (_, detached) = second
        .until_event(id, |event| event["thread"]["live"] == false)
        .await;
    assert_eq!(detached["thread"]["live"], false);
    loop {
        let frame = observer.recv().await;
        assert_ne!(frame["event"], "thread.completed");
        if frame["event"] == "threads.upserted"
            && frame["data"]["threads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|thread| thread["id"] == id && thread["live"] == false)
        {
            break;
        }
    }
    let dormant = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(dormant["options"][0]["currentValue"], "updated");
    assert_eq!(dormant["options"], reopened["options"]);
    assert!(fake.shutdowns.load(Ordering::Relaxed) > 0);
    first
        .call(
            "threads.send",
            json!({"threadId": id, "content": [{"type": "text", "text": "Resumed"}]}),
        )
        .await;
    second
        .until_event(id, |event| event["item"]["content"][0]["text"] == "Resumed")
        .await;
    first.call("agents.list", json!({})).await;
    assert!(
        first
            .events
            .iter()
            .all(|event| event["event"] != "thread.event")
    );
    assert_eq!(fake.attaches.load(Ordering::Relaxed), 1);
}

pub(super) async fn resume(second: &mut Client, id: &str, fake: &Fake) {
    let resumed = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(resumed["options"][0]["currentValue"], "updated");
    assert_eq!(fake.detaches.load(Ordering::Relaxed), 1);
    let resumed_items = resumed["items"].as_array().unwrap();
    let resumed_ids: std::collections::HashSet<&str> = resumed_items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(resumed_ids.len(), resumed_items.len());
    assert_eq!(
        resumed_items
            .iter()
            .filter(|item| item["type"] == "user_message" && item["content"][0]["text"] == "Resumed")
            .count(),
        1
    );
    fake.authenticated.store(false, Ordering::Relaxed);
}

pub(super) async fn retry_after_login(first: &mut Client, second: &mut Client, id: &str) {
    let send = json!({"threadId": id, "content": [{"type": "text", "text": "Retry after login"}]});
    first
        .call("threads.interrupt", json!({"threadId": id}))
        .await;
    second
        .until_event(id, |event| event["thread"]["status"] == "idle")
        .await;
    // This is how a client that was away finds out that the turn was stopped and is not done.
    let known = second
        .call("threads.lookup", json!({"threadIds": [id]}))
        .await;
    assert_eq!(
        known["threads"][0]["lastTurn"]["stopReason"], "cancelled",
        "{known}"
    );
    assert_eq!(
        first.request("threads.send", send.clone()).await["error"]["code"],
        "auth_required"
    );
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    let failed = &snapshot["thread"];
    let failure_id = failed["unseenFailureId"].as_str().unwrap();
    assert_eq!(failed["status"], "error");
    assert_active(second, id, true).await;
    let acknowledged = first
        .call(
            "threads.acknowledgeFailure",
            json!({"threadId": id, "failureId": failure_id}),
        )
        .await;
    assert_eq!(acknowledged["thread"]["status"], "error");
    assert_eq!(acknowledged["thread"]["updatedAt"], failed["updatedAt"]);
    assert_eq!(acknowledged["thread"]["archived"], failed["archived"]);
    assert!(acknowledged["thread"]["unseenFailureId"].is_null());
    assert_active(second, id, false).await;
    assert_eq!(
        second.call("threads.open", json!({"threadId": id})).await["items"],
        snapshot["items"]
    );
    assert_eq!(
        first.request("threads.send", send.clone()).await["error"]["code"],
        "auth_required"
    );
    let stale = first
        .call(
            "threads.acknowledgeFailure",
            json!({"threadId": id, "failureId": failure_id}),
        )
        .await;
    let new_failure = stale["thread"]["unseenFailureId"].as_str().unwrap();
    assert_ne!(new_failure, failure_id);
    first.until_agent_auth("required").await;
    first
        .call(
            "agents.authenticate",
            json!({"agentId": "fake", "methodId": "fake-login"}),
        )
        .await;
    first.until_agent_auth("ok").await;
    first.call("threads.send", send).await;
    assert_eq!(
        first.call("threads.raw", json!({"threadId": id})).await["entries"],
        json!([])
    );
}

async fn assert_active(client: &mut Client, id: &str, visible: bool) {
    let active = client.call("threads.active", json!({})).await;
    assert_eq!(
        active["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|thread| thread["id"] == id),
        visible
    );
}
