use super::*;

#[tokio::test]
async fn chooses_a_stable_default_and_skips_bound_ports() {
    let first = bind_loopback(None).await.unwrap();
    let second = bind_loopback(None).await.unwrap();
    let first_port = first.local_addr().unwrap().port();
    assert!(first_port >= DEFAULT_PORT);
    assert!(second.local_addr().unwrap().port() > first_port);
}

#[tokio::test]
async fn lagging_websocket_requests_resynchronization_without_closing() {
    use arco_proto::rpc::ServerEvent;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{connect_async, tungstenite};

    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let session = home.new_local_session().unwrap();
    let core = Core::new(home, crate::registry::Registry::default());
    let server = Server::bind(core.clone(), Some(0)).await.unwrap();
    let request = format!("ws://{}/api/ws", server.address());
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let serving = tokio::spawn(server.serve(async {
        let _ = stopping.await;
    }));
    let (mut socket, _) = connect_async(request).await.unwrap();
    socket.send(tungstenite::Message::Text(json!({
            "id": 1, "method": "app.hello", "params": {"protocolVersion": 1, "clientName": "test", "session": session},
        }).to_string().into())).await.unwrap();
    let frame = socket.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(frame.to_text().unwrap()).unwrap()["id"],
        1
    );
    for _ in 0..2048 {
        core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
    }
    let frame = socket.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(frame.to_text().unwrap()).unwrap()["event"],
        "app.resync"
    );
    socket
        .send(tungstenite::Message::Text(
            json!({
                "id": 2, "method": "projects.list", "params": {},
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value["id"] == 2 {
                assert_eq!(value["result"]["projects"], json!([]));
                break;
            }
        }
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
}
