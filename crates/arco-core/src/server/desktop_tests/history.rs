use super::*;

#[tokio::test]
async fn lagging_desktop_connection_resynchronizes_without_tcp_or_closing() {
    let (_root, state, _stop) = fixture();
    let connector = DesktopConnector::new(state.clone()).unwrap();
    let mut connection = connector.connect();
    hello(&mut connection).await;
    for _ in 0..2048 {
        state.core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
    }
    let event = tokio::time::timeout(Duration::from_secs(5), connection.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(event, DesktopFrame::Event(event) if matches!(*event, ServerEvent::AppResync {}))
    );
    let projects = request(&mut connection, 2, "projects.list", json!({})).await;
    assert_eq!(projects["result"]["projects"], json!([]));
}

#[tokio::test]
async fn removal_supersedes_an_inflight_open_before_it_can_resubscribe() {
    let (started, mut starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(0),
        transcript: Transcript::default(),
    });
    let registry = crate::registry::Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
    hello(&mut connection).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        let params = json!({"threadId":"blocked:a"});
        connection
            .send(json!({"id":2, "method":"threads.open", "params":params}).to_string())
            .await
            .unwrap();
        assert_eq!(starts.recv().await.as_deref(), Some("a"));
        state.core.publish(ServerEvent::ThreadsRemoved {
            thread_ids: vec!["blocked:a".into()],
        });
        let removed = json_of(connection.recv().await.unwrap());
        assert_eq!(removed["event"], "threads.removed");
        let cancelled = json_of(connection.recv().await.unwrap());
        assert_eq!(cancelled["id"], 2);
        assert_eq!(cancelled["error"]["code"], "busy");
        agent.gate.add_permits(1);
        let reopened = request(&mut connection, 3, "threads.open", params).await;
        assert_eq!(reopened["result"]["thread"]["id"], "blocked:a");
        assert_eq!(
            state
                .core
                .sessions
                .get("blocked:a")
                .unwrap()
                .subscriber_count(),
            1
        );
    })
    .await
    .expect("removal cancels the open even while the provider is blocked");
}

#[tokio::test]
async fn desktop_replies_keep_their_batch_order_without_json() {
    let (started, mut starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(0),
        transcript: Transcript::default(),
    });
    let registry = crate::registry::Registry::new([agent as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state).unwrap().connect();
    hello(&mut connection).await;
    for (id, method) in [(2, "threads.open"), (3, "threads.close")] {
        connection
            .send(json!({"id":id,"method":method,"params":{"threadId":"blocked:a"}}).to_string())
            .await
            .unwrap();
        if id == 2 {
            tokio::time::timeout(Duration::from_secs(5), starts.recv())
                .await
                .unwrap()
                .unwrap();
        }
    }
    let mut replies = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while replies.len() < 2 {
            match connection.recv().await.unwrap() {
                DesktopFrame::Reply(DesktopReply::Json(reply)) => replies.push(reply),
                DesktopFrame::Reply(_) => {
                    panic!("the superseded read must not deliver history")
                }
                DesktopFrame::Event(_) => {}
            }
        }
    })
    .await
    .expect("closing the thread answers the superseded read and the close");
    assert_eq!(replies[0].id(), 2);
    assert_eq!(
        replies[0].error().map(|error| error.code),
        Some(ErrorCode::Busy)
    );
    assert_eq!(replies[1].id(), 3);
    assert!(replies[1].error().is_none());
    assert!(replies[1].result().is_some());
}

#[tokio::test]
async fn desktop_history_replies_are_typed_and_match_the_websocket_json() {
    let (started, _starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(64),
        transcript: history_transcript(),
    });
    let registry = crate::registry::Registry::new([agent as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
    hello(&mut connection).await;
    let client = state
        .auth
        .client(&state, connection.session(), &RequestHost::Local)
        .unwrap();

    let open = json!({"threadId":"blocked:history","limit":3,"deferTerminalOutput":true});
    connection
        .send(json!({"id":2,"method":"threads.open","params":open}).to_string())
        .await
        .unwrap();
    let reply = desktop_reply(&mut connection, 2).await;
    let browser = browser_reply(&state, &client, 2, "threads.open", &open).await;
    let frame = DesktopFrame::Reply(reply);
    assert_eq!(frame.text().unwrap(), browser);
    let DesktopFrame::Reply(DesktopReply::Opened(2, snapshot)) = frame else {
        panic!("the desktop receives the open snapshot as a value");
    };
    assert!(snapshot.has_more);
    assert!(!snapshot.items.is_empty());
    assert!(snapshot.items.iter().any(|item| matches!(
        &item.kind,
        arco_proto::ItemKind::ToolCall(tool) if matches!(
            &tool.content[..],
            [arco_proto::ToolContent::Terminal { output, output_deferred: Some(true), .. }]
                if output.is_empty()
        )
    )));
    let browser: Value = serde_json::from_str(&browser).unwrap();
    assert_eq!(browser["result"]["thread"]["id"], "blocked:history");

    assert_earlier_page(&state, &client, &mut connection, &snapshot).await;
    assert_invalid_page(&state, &client, &mut connection).await;
}

#[tokio::test]
async fn events_leave_out_the_images_that_the_client_reads_on_request() {
    let image = "A".repeat(64 * 1024);
    let (started, _starts) = mpsc::unbounded_channel();
    let agent = Arc::new(BlockedHistory {
        started,
        gate: tokio::sync::Semaphore::new(64),
        transcript: history_transcript(),
    });
    let registry = crate::registry::Registry::new([agent as Arc<dyn Agent>]).unwrap();
    let (_root, state, _stop) = fixture_with_registry(registry);
    let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
    hello(&mut connection).await;
    // Both another pane and a fresh open can request full images on the same connection.
    for (id, thread, deferred) in [
        (2, "blocked:history", true),
        (3, "blocked:other", false),
        (4, "blocked:history", false),
    ] {
        let open = json!({"threadId":thread,"limit":3,"deferImages":deferred});
        connection
            .send(json!({"id":id,"method":"threads.open","params":open}).to_string())
            .await
            .unwrap();
        let DesktopReply::Opened(_, snapshot) = desktop_reply(&mut connection, id).await else {
            panic!("the desktop receives the open snapshot as a value");
        };
        let item = serde_json::from_value(json!({
            "id": "shot", "ordinal": 90, "type": "tool_call", "callId": "c", "kind": "mcp",
            "title": "shot", "status": "completed", "locations": [], "childThreadIds": [],
            "content": [{"type": "image", "mimeType": "image/png", "data": image}],
            "output": {"content": [{"mimeType": "image/png", "data": image}]}
        }))
        .unwrap();
        state.core.publish(ServerEvent::Thread {
            thread_id: thread.into(),
            seq: snapshot.seq + 1,
            event: arco_proto::ThreadEvent::ItemAdded { item },
        });
        // The connection hears of other things as well, such as the state of the agent.
        let (text, event) = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let text = connection.recv().await.unwrap().text().unwrap();
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["data"]["event"]["item"]["id"] == "shot" {
                    return (text, event);
                }
            }
        })
        .await
        .unwrap();
        let item = &event["data"]["event"]["item"];
        if deferred {
            assert_eq!(item["content"][0]["data"], "");
            assert_eq!(item["content"][0]["mimeType"], "image/png");
            assert!(text.len() < 1024, "{} bytes", text.len());
        } else {
            assert_eq!(item["content"][0]["data"], image);
            assert_eq!(item["output"]["content"][0]["data"], image);
        }
    }
}

async fn browser_reply(
    state: &Arc<HttpState>,
    client: &auth::Client,
    id: u64,
    method: &str,
    params: &Value,
) -> String {
    let request = RpcRequest {
        id,
        method: method.into(),
        params: params.clone(),
    };
    let mut request_connection = rpc::Connection::default();
    request_connection.hello = true;
    let response = rpc::dispatch(state, client, &mut request_connection, request).await;
    serde_json::to_string(&response).unwrap()
}
async fn assert_earlier_page(
    state: &Arc<HttpState>,
    client: &auth::Client,
    connection: &mut DesktopConnection,
    snapshot: &arco_proto::rpc::ThreadOpenResult,
) {
    let before = snapshot
        .items
        .iter()
        .map(|item| item.ordinal)
        .min()
        .unwrap();
    let items = json!({
        "threadId":"blocked:history","before":before,"limit":2,
        "snapshotSeq":snapshot.seq,"deferTerminalOutput":true
    });
    connection
        .send(json!({"id":3,"method":"threads.items","params":items}).to_string())
        .await
        .unwrap();
    let reply = desktop_reply(connection, 3).await;
    let browser = browser_reply(state, client, 3, "threads.items", &items).await;
    let frame = DesktopFrame::Reply(reply);
    assert_eq!(frame.text().unwrap(), browser);
    let DesktopFrame::Reply(DesktopReply::Items(3, page)) = frame else {
        panic!("the desktop receives the older page as a value");
    };
    assert_eq!(page.items.len(), 2);
    assert!(page.items.iter().all(|item| item.ordinal < before));
    assert!(page.has_more);
}
async fn assert_invalid_page(
    state: &Arc<HttpState>,
    client: &auth::Client,
    connection: &mut DesktopConnection,
) {
    let missing = json!({"threadId":"blocked:history","before":"not a number"});
    connection
        .send(json!({"id":4,"method":"threads.items","params":missing}).to_string())
        .await
        .unwrap();
    let reply = desktop_reply(connection, 4).await;
    let browser = browser_reply(state, client, 4, "threads.items", &missing).await;
    let frame = DesktopFrame::Reply(reply);
    assert_eq!(frame.text().unwrap(), browser);
    let DesktopFrame::Reply(DesktopReply::Json(reply)) = frame else {
        panic!("history errors keep the JSON error reply");
    };
    assert_eq!(
        reply.error().map(|error| error.code),
        Some(ErrorCode::BadRequest)
    );
}

#[test]
fn websocket_frames_keep_their_json_text() {
    assert_eq!(
        DesktopFrame::resync().text().unwrap(),
        r#"{"event":"app.resync","data":{}}"#
    );
    assert_eq!(
        DesktopFrame::busy(7, "Too many concurrent requests")
            .text()
            .unwrap(),
        r#"{"id":7,"error":{"code":"busy","message":"Too many concurrent requests"}}"#
    );
}
