//! Real ACP process and a gated loopback gateway. No account or model service is needed.
use super::child_tools::{until, words};
use super::*;
use arco_agent_acp::{AcpAgent, SpawnSpec};
use arco_agent_api::Agent;
use axum::{Router, body::Body, routing::post};
use futures_util::{StreamExt, stream};
use tokio::sync::oneshot;

const ANSWER: &str = r#"event: message_start
data: {"type":"message_start","message":{"usage":{"input_tokens":20}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"done"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}

event: message_stop
data: {"type":"message_stop"}

"#;

#[tokio::test]
#[ignore = "requires ARCO_ACP_MAGPIE pointing to a steering-capable Magpie executable"]
async fn magpie_steering_and_queue() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (requests, mut incoming) = mpsc::unbounded_channel();
    let calls = Arc::new(AtomicU64::new(0));
    let server = Router::new().route(
        "/v1/messages",
        post(move || {
            let (release, wait) = oneshot::channel::<()>();
            requests.send(release).unwrap();
            let stop_mid_reply = calls.fetch_add(1, Ordering::Relaxed) == 4;
            async move {
                let body = if stop_mid_reply {
                    let (start, _) = ANSWER.split_once("event: content_block_stop").unwrap();
                    let start = start.replace("done", "visible fragment");
                    let partial = stream::once(async { Ok::<_, std::io::Error>(start) });
                    Body::from_stream(partial.chain(stream::once(async move {
                        let _ = wait.await;
                        Ok(String::new())
                    })))
                } else {
                    let _ = wait.await;
                    Body::from(ANSWER)
                };
                ([("content-type", "text/event-stream")], body)
            }
        }),
    );
    let serving = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join("arco"), root.path().into()).unwrap();
    let mut spec = SpawnSpec::new(std::env::var_os("ARCO_ACP_MAGPIE").unwrap());
    spec.args.push("acp".into());
    spec.cwd = Some(project.path().into());
    for key in [
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "ARCO_HOME",
        "ARCO_MAGPIE_HOME",
        "ARCO_MAGPIE_USAGE_DIR",
    ] {
        spec.env.insert(key.into(), root.path().join(key).into());
    }
    for (key, value) in [
        ("MAGPIE_BASE_URL", base.as_str()),
        ("MAGPIE_API_KEY", "test-only"),
        ("MAGPIE_KEY_FILE", ""),
        ("MAGPIE_MODELS", "claude/claude-opus-5-6"),
        ("MAGPIE_PROTOCOL", "anthropic-messages"),
        ("ARCO_MAGPIE_PROFILE", ""),
    ] {
        spec.env.insert(key.into(), value.into());
    }
    let agent: Arc<dyn Agent> = Arc::new(AcpAgent::new("magpie", "Magpie", spec.clone()));
    let core = Core::new(
        home,
        crate::registry::Registry::new([agent.clone()]).unwrap(),
    );
    let caps = core.agent_info("magpie").await.unwrap().capabilities;
    assert!(caps.mid_turn_input && caps.side_question && caps.fork.whole && caps.fork.at_turn);
    assert!(caps.history_edit.rollback_conversation && caps.history_edit.preview_rewind_files);
    let params = ThreadStartParams {
        agent_id: "magpie".into(),
        parent_id: None,
        cwd: project.path().to_string_lossy().into_owned(),
        content: words("original"),
        options: BTreeMap::new(),
        client_message_id: None,
        recover_only: None,
    };
    let summary = core.start(params).await.unwrap().0;
    let thread = core.sessions.get(&summary.id).unwrap();
    async fn next(
        incoming: &mut mpsc::UnboundedReceiver<oneshot::Sender<()>>,
    ) -> oneshot::Sender<()> {
        tokio::time::timeout(Duration::from_secs(10), incoming.recv())
            .await
            .unwrap()
            .unwrap()
    }
    let first = next(&mut incoming).await;
    use arco_proto::rpc::{SideChatAction, SideChatControlParams, SideChatId, SideChatParams};
    let mut chats = super::super::side_chat::Slot::default();
    let id = SideChatId {
        thread_id: summary.id.clone(),
        chat_id: 1,
    };
    let ask = |question_id, question: &str| SideChatParams {
        id: id.clone(),
        question_id,
        question: question.into(),
        follow: true,
        require_existing: question_id > 1,
        inference: Default::default(),
    };
    let launch = |q: super::super::side_chat::Question| {
        let core = core.clone();
        tokio::spawn(async move { q.run(&core).await })
    };
    let pending = launch(chats.prepare(ask(1, "cancel only this")).unwrap());
    let blocked = next(&mut incoming).await;
    let control = |action| SideChatControlParams {
        id: id.clone(),
        question_id: 1,
        action,
    };
    let steer = chats
        .control(control(SideChatAction::Steer {
            text: "never steer parent".into(),
        }))
        .unwrap();
    assert_eq!(
        steer.await.unwrap().unwrap_err().code,
        ErrorCode::BadRequest
    );
    chats
        .control(control(SideChatAction::Interrupt))
        .unwrap()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err().message,
        arco_proto::rpc::SIDE_INTERRUPTED
    );
    assert!(thread.state.lock().unwrap().active());
    let side = launch(chats.prepare(ask(2, "independent question")).unwrap());
    next(&mut incoming).await.send(()).unwrap();
    assert_eq!(side.await.unwrap().unwrap().answer, "done");
    drop(blocked);
    assert!(thread.state.lock().unwrap().active());
    let queued = || thread.state.lock().unwrap().queue.clone();
    for body in ["later", "discard", "guide"] {
        thread
            .send(words(body), Some(ThreadSendMode::Queue), None)
            .await
            .unwrap();
    }
    let waiting = queued();
    assert_eq!(waiting.len(), 3);
    assert!(thread.cancel_queued(&waiting[1].id).await.unwrap());
    assert!(thread.steer_queued(&waiting[2].id).await.unwrap());
    thread
        .send(words("direct"), Some(ThreadSendMode::Steer), None)
        .await
        .unwrap();
    // This reply is a wire barrier for both writes before we let the first response finish.
    let session = thread.state.lock().unwrap().session.clone().unwrap();
    session.set_option("mode", "read-only").await.unwrap();
    assert_eq!(queued().len(), 1);
    assert_eq!(queued()[0].id, waiting[0].id);
    assert!(incoming.is_empty());
    first.send(()).unwrap();
    let continuation = next(&mut incoming).await;
    assert_eq!(queued().len(), 1);
    continuation.send(()).unwrap();
    let later = next(&mut incoming).await;
    assert!(queued().is_empty());
    until(|| {
        thread.snapshot(None).items.iter().any(|item| matches!(
            &item.kind, ItemKind::AgentMessage { text, streaming:true } if text == "visible fragment"
        ))
    }).await;
    thread
        .send(words("unread"), Some(ThreadSendMode::Steer), None)
        .await
        .unwrap();
    thread.interrupt().await.unwrap();
    until(|| !thread.state.lock().unwrap().active()).await;
    assert_eq!(queued().len(), 1);
    assert_eq!(queued()[0].content.as_ref(), &words("unread"));
    assert!(incoming.is_empty());
    drop(later);
    agent.shutdown().await;
    // Cold replay must not depend on Arco's live timeline or Magpie's original process.
    let reader = AcpAgent::new("magpie", "Magpie", spec);
    let saved = reader
        .read(&summary.native_id, Some(project.path()))
        .await
        .unwrap();
    let mut partial = saved.items.iter().filter(|item| matches!(
        &item.kind, ItemKind::AgentMessage { text, streaming:false } if text == "visible fragment"
    ));
    let turn = partial.next().unwrap().turn_id.as_ref().unwrap();
    assert!(partial.next().is_none());
    let endings: Vec<_> = saved
        .items
        .iter()
        .filter_map(|item| match item.kind {
            ItemKind::TurnEnd { stop_reason, .. } if item.turn_id.as_ref() == Some(turn) => {
                Some(stop_reason)
            }
            _ => None,
        })
        .collect();
    assert_eq!(endings, [StopReason::Cancelled]);
    assert!(incoming.is_empty());
    reader.shutdown().await;
    assert!(!saved.items.iter().any(|item| match &item.kind {
        ItemKind::UserMessage { content, .. } => content == &words("independent question"),
        _ => false,
    }));
    let users = saved
        .items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::UserMessage { .. }))
        .collect::<Vec<_>>();
    let before = users[0].turn_id.as_deref().unwrap();
    let last = users.last().unwrap();
    let (sink, _) = mpsc::unbounded_channel();
    let fork = agent
        .fork(&summary.native_id, Some(project.path()), Some(before), sink)
        .await
        .unwrap();
    let fork_id = fork.native_id().to_owned();
    assert_ne!(fork_id, summary.native_id);
    fork.detach().await;
    let fork_contents = agent.read(&fork_id, Some(project.path())).await.unwrap();
    assert!(
        fork_contents
            .items
            .iter()
            .all(|i| i.turn_id.as_deref() == Some(before))
    );
    assert!(
        agent
            .rollback_conversation(&summary.native_id, Some(project.path()), before, "stale")
            .await
            .is_err()
    );
    agent
        .rollback_conversation(&summary.native_id, Some(project.path()), before, &last.id)
        .await
        .unwrap();
    assert!(
        agent
            .read(&summary.native_id, Some(project.path()))
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        !agent
            .read(&fork_id, Some(project.path()))
            .await
            .unwrap()
            .items
            .is_empty()
    );
    agent.shutdown().await;
    serving.abort();
}
