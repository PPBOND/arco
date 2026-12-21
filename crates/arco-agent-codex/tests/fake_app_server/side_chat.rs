use super::*;
use arco_agent_api::{SUBMISSION_TRACE, SideChatSource, SubmissionTrace};
use std::{fs, future::Future};

pub(super) async fn exercise() {
    tokio::time::timeout(Duration::from_secs(15), regressions())
        .await
        .expect("side chat lifecycle fixture completed");
}

async fn regressions() {
    let temp = env::temp_dir().join(format!(
        "arco-side-lifecycle-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&temp).unwrap();
    fs::create_dir(temp.join("codex")).unwrap();
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push("side-chat-lifecycle".into());
    spec.env
        .insert("CODEX_HOME".into(), temp.join("codex").into());
    spec.env
        .insert("ARCO_SIDE_MARKERS".into(), temp.clone().into_os_string());
    let agent = CodexAgent::from_spec(Some(spec.clone()));
    let (sink, mut events) = mpsc::unbounded_channel();
    let parent = agent
        .start(
            StartRequest {
                cwd: temp.clone(),
                options: BTreeMap::new(),
                content: vec![text("parent")],
            },
            sink,
        )
        .await
        .unwrap();
    let source = || SideChatSource {
        native_id: "parent",
        cwd: Some(temp.as_path()),
        last_turn_id: None,
    };

    let side = parent
        .fork_side_chat(source())
        .await
        .unwrap_or_else(|error| {
            let wire = parent
                .wire_log()
                .snapshot()
                .into_iter()
                .map(|entry| entry.text)
                .collect::<Vec<_>>()
                .join("\n");
            let failure = fs::read_to_string(temp.join("fixture-panic")).unwrap_or_default();
            panic!("{error:?}\n{failure}\n{wire}");
        });
    assert!(
        side.ask("fail", "", &Default::default())
            .await
            .unwrap_err()
            .message
            .contains("explicit failure")
    );
    assert!(!side.can_continue());
    drop(side);

    let side = parent.fork_side_chat(source()).await.unwrap();
    let rejected = Arc::new(SubmissionTrace::default());
    let error = SUBMISSION_TRACE
        .scope(
            rejected.clone(),
            side.ask("reject", "reference", &Default::default()),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, arco_proto::rpc::ErrorCode::BadRequest);
    assert!(rejected.turn.get().is_none());
    assert!(side.can_continue());
    assert_eq!(
        side.ask("retry", "", &Default::default()).await.unwrap(),
        "answer"
    );
    let trace = Arc::new(SubmissionTrace::default());
    assert!(
        SUBMISSION_TRACE
            .scope(
                trace.clone(),
                side.ask("failed completion", "reference", &Default::default())
            )
            .await
            .is_err()
    );
    assert_eq!(
        trace.turn.get().map(String::as_str),
        Some("failed completion")
    );
    assert!(side.can_continue());
    assert_eq!(
        side.ask("follow-up", "", &Default::default())
            .await
            .unwrap(),
        "answer"
    );
    drop(side);

    // No start ID, start reply or unsubscribe reply: only thread/closed confirms release.
    for _ in 0..17 {
        let side = parent.fork_side_chat(source()).await.unwrap();
        let pending = tokio::spawn({
            let side = side.clone();
            async move { side.ask("hold", "", &Default::default()).await }
        });
        let started = temp.join("started");
        while !started.is_file() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let child = fs::read_to_string(&started).unwrap();
        fs::remove_file(started).unwrap();
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        drop(side);
        let released = temp.join("released");
        while fs::read_to_string(&released).ok().as_deref() != Some(child.as_str()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        fs::remove_file(released).unwrap();
    }

    let side = parent.fork_side_chat(source()).await.unwrap();
    let options = Default::default();
    let answer = side.ask("eof", "", &options);
    tokio::pin!(answer);
    std::future::poll_fn(|cx| {
        assert!(answer.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    // Do not poll the caller again until both its completion and EOF are ready.
    loop {
        if matches!(
            events.recv().await.expect("parent event"),
            SessionEvent::Closed { .. }
        ) {
            break;
        }
    }
    assert_eq!(answer.await.unwrap(), "answer");
    assert!(!side.can_continue());
    agent.shutdown().await;
    completed_cleanup_error_drops_runtime(spec, &temp).await;
    fs::remove_dir_all(temp).unwrap();
}

async fn completed_cleanup_error_drops_runtime(mut spec: SpawnSpec, root: &std::path::Path) {
    use std::{io::Read, net::TcpListener};
    let markers = root.join("cleanup-error");
    fs::create_dir(&markers).unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    spec.env
        .insert("ARCO_SIDE_MARKERS".into(), markers.clone().into_os_string());
    spec.env.insert(
        "ARCO_SIDE_PROBE".into(),
        listener.local_addr().unwrap().to_string().into(),
    );
    let agent = CodexAgent::from_spec(Some(spec));
    let (sink, _) = mpsc::unbounded_channel();
    let parent = agent
        .start(
            StartRequest {
                cwd: markers.clone(),
                options: BTreeMap::new(),
                content: vec![text("parent")],
            },
            sink,
        )
        .await
        .unwrap();
    let (mut probe, _) = listener.accept().unwrap();
    probe.set_nonblocking(true).unwrap();
    let side = parent
        .fork_side_chat(SideChatSource {
            native_id: "parent",
            cwd: Some(markers.as_path()),
            last_turn_id: None,
        })
        .await
        .unwrap();
    let child = side
        .ask("cleanup failure", "", &Default::default())
        .await
        .unwrap();
    drop(side);
    while fs::read_to_string(markers.join("released")).ok().as_deref() != Some(child.as_str()) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(parent);
    drop(agent);
    // The socket closes only when the fake process exits. A leaked cleanup task retains App.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match probe.read(&mut [0]) {
                Ok(0) => break,
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                result => panic!("unexpected process lifetime probe: {result:?}"),
            }
        }
    })
    .await
    .expect("completed side cleanup released its runtime after an error");
}

pub(super) fn fake() {
    let markers = PathBuf::from(env::var_os("ARCO_SIDE_MARKERS").unwrap());
    let failure = markers.join("fixture-panic");
    std::panic::set_hook(Box::new(move |info| {
        let _ = fs::write(&failure, info.to_string());
    }));
    let mut forks = 0;
    let mut delayed = None;
    let mut refuse_unsubscribe = None;
    let _probe = env::var("ARCO_SIDE_PROBE")
        .ok()
        .map(|addr| std::net::TcpStream::connect(addr).unwrap());
    let emit = |message: Value| {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{message}").unwrap();
        stdout.flush().unwrap();
    };
    for line in io::stdin().lock().lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let p = &row["params"];
        let result = match row["method"].as_str().unwrap() {
            "initialize" => json!({"userAgent":"arco/0.177.4"}),
            "initialized" => continue,
            "model/list" => json!({"data":[fake_model("fixture", true, "high")]}),
            "collaborationMode/list" | "permissionProfile/list" => json!({"data":[]}),
            "config/read" => json!({"config":{}}),
            "configRequirements/read" => json!({"requirements":null}),
            "account/rateLimits/read" => json!({}),
            "thread/start" => {
                json!({"thread":{"id":"parent","status":{"type":"idle"}},"model":"fixture","reasoningEffort":"high","serviceTier":null})
            }
            "thread/read" => {
                if let Some(reply) = delayed.take() {
                    emit(reply);
                }
                json!({"thread":{"id":"parent","model":"fixture","reasoningEffort":"high","modelProvider":"fixture","cwd":markers}})
            }
            "thread/fork" => {
                forks += 1;
                json!({"thread":{"id":format!("side-{forks}"),"ephemeral":true,"forkedFromId":"parent","status":{"type":"idle"}},
                    "model":"fixture","modelProvider":"fixture","reasoningEffort":"high","serviceTier":null,"approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":false}})
            }
            "turn/start" => {
                let thread = &p["threadId"];
                let question = p["input"].as_array().unwrap().last().unwrap()["text"]
                    .as_str()
                    .unwrap();
                if question == "reject" {
                    emit(
                        json!({"id":row["id"],"error":{"code":-32602,"message":"Rejected before acceptance"}}),
                    );
                    continue;
                }
                if question == "hold" {
                    fs::write(markers.join("started"), thread.as_str().unwrap()).unwrap();
                    continue;
                }
                if question == "cleanup failure" {
                    refuse_unsubscribe = thread.as_str().map(str::to_owned);
                }
                if question == "fail" || question == "retry" {
                    emit(event(
                        "error",
                        json!({"threadId":thread,"turnId":question,"willRetry":question=="retry","error":{"message":"explicit failure"}}),
                    ));
                    if question == "fail" {
                        continue;
                    }
                }
                emit(event(
                    "turn/completed",
                    json!({"threadId":thread,"turn":{"id":question,
                    "status":if question=="failed completion" {"failed"} else {"completed"},
                    "items":[{"type":"agentMessage","id":"answer","text":if question=="cleanup failure" {thread.clone()} else {json!("answer")}}]}}),
                ));
                if question == "eof" {
                    return;
                }
                let reply = json!({"id":row["id"],"result":{"turn":{"id":question}}});
                if question == "failed completion" {
                    delayed = Some(reply);
                } else {
                    emit(reply);
                }
                continue;
            }
            "turn/interrupt" => json!({}),
            "thread/unsubscribe" => {
                if p["threadId"].as_str() == refuse_unsubscribe.as_deref() {
                    emit(
                        json!({"id":row["id"],"error":{"code":-32602,"message":"Cleanup refused"}}),
                    );
                } else {
                    emit(event("thread/closed", json!({"threadId":p["threadId"]})));
                }
                // Also omit the release acknowledgement, exercising the native event path.
                fs::write(markers.join("released"), p["threadId"].as_str().unwrap()).unwrap();
                continue;
            }
            other => panic!("unexpected lifecycle request {other}"),
        };
        emit(json!({"id":row["id"],"result":result}));
    }
}
