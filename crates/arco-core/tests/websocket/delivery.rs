use super::*;

pub(super) async fn exercise_send_modes(
    fake: &Fake,
    first: &mut Client,
    second: &mut Client,
    id: &str,
) {
    let before = fake.prompts.lock().unwrap().len();
    let send = |mode, text| {
        json!({
            "threadId": id,
            "content": [{"type": "text", "text": text}],
            "mode": mode,
        })
    };
    for text in [
        "First queued",
        "Promote this",
        "Reject queued steering",
        "Last queued",
        "Return this to the composer",
    ] {
        first.call("threads.send", send("queue", text)).await;
    }
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    let queue = snapshot["queue"].as_array().unwrap();
    assert_eq!(queue.len(), 5);
    assert_eq!(fake.prompts.lock().unwrap().len(), before);
    race_queue_edits(fake, first, second, id, queue, before).await;
    let promoted = json!({"threadId": id, "queueId": queue[1]["id"]});
    let rejected = json!({"threadId": id, "queueId": queue[2]["id"]});
    check_steering_conflict(fake, first, second, id, &rejected, &queue[..4]).await;
    tokio::join!(
        first.call("threads.steerQueued", promoted.clone()),
        second.call("threads.steerQueued", promoted),
    );
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(snapshot["queue"], json!([queue[0], queue[2], queue[3]]));
    assert_eq!(fake.prompts.lock().unwrap().len(), before + 1);
    first.call("threads.cancelQueued", rejected).await;
    first
        .call("threads.send", send("steer", "Finish queue fixture turn"))
        .await;
    second
        .until_event(id, |event| {
            event["item"]["content"][0]["text"] == "First queued"
        })
        .await;
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(snapshot["queue"], json!([queue[3]]));
    assert_prompt_order(fake, before);
    first
        .call("threads.interrupt", json!({"threadId": id}))
        .await;
    println!("Queue ordering, editing, rejection retention and deduplicated steering passed");
}

async fn race_queue_edits(
    fake: &Fake,
    first: &mut Client,
    second: &mut Client,
    id: &str,
    queue: &[Value],
    before: usize,
) {
    let editable = json!({"threadId": id, "queueId": queue[4]["id"]});
    let (left, right) = tokio::join!(
        first.request("threads.editQueued", editable.clone()),
        second.request("threads.editQueued", editable),
    );
    assert_eq!(
        [&left, &right]
            .iter()
            .filter(|reply| reply.get("result").is_some())
            .count(),
        1
    );
    let rejected_edit = if left.get("error").is_some() {
        left
    } else {
        right
    };
    assert_eq!(rejected_edit["error"]["code"], "not_found");
    let snapshot = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(snapshot["queue"], json!(queue[..4]));
    assert_eq!(fake.prompts.lock().unwrap().len(), before);
}

fn assert_prompt_order(fake: &Fake, before: usize) {
    let received = serde_json::to_value(&fake.prompts.lock().unwrap()[before..]).unwrap();
    assert_eq!(
        received,
        json!([
            [{"type":"text", "text":"Promote this"}],
            [{"type":"text", "text":"Finish queue fixture turn"}],
            [{"type":"text", "text":"First queued"}],
        ])
    );
}

async fn check_steering_conflict(
    fake: &Fake,
    first: &mut Client,
    second: &mut Client,
    id: &str,
    rejected: &Value,
    queue: &[Value],
) {
    // Keep a real WebSocket request in flight while a second client edits.
    let steering = second
        .send_request("threads.steerQueued", rejected.clone())
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        fake.steering.notified().await;
        for method in ["threads.editQueued", "threads.cancelQueued"] {
            let response = first.request(method, rejected.clone()).await;
            assert_eq!(response["error"]["code"], "busy", "{response}");
        }
    })
    .await
    .expect("editing a steering entry must not wait for the agent");
    fake.finish_steer.notify_one();
    assert_eq!(
        second.recv_response(steering).await["error"]["code"],
        "bad_request"
    );
    assert_eq!(
        second.call("threads.open", json!({"threadId": id})).await["queue"],
        json!(queue)
    );
}

pub(super) fn hello() -> Value {
    json!({"clientName": "e2e", "protocolVersion": 1, "futureField": true})
}
