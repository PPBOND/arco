mod history;
mod relay;
mod transport;

use super::*;
use std::sync::mpsc;

#[test]
fn coalesced_deltas_skip_a_snapshot_prefix_and_reopen_only_on_a_real_gap() {
    let mut app = crate::render_tests::conversation_fixture();
    app.timeline = crate::timeline::Timeline::default();
    app.timeline.set(arco_proto::Item {
        id: "message".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::AgentMessage {
            text: "先".into(),
            streaming: true,
        },
    });
    let thread = app.selected.clone();
    let delta = |first| {
        Update::Deltas(mail::Deltas {
            thread: thread.clone(),
            item: "message".into(),
            first,
            text: "先后!".into(),
            ends: vec![3, 6, 7],
        })
    };
    app.seq = 10;
    let generation = app.generation;
    app.update_model(delta(10));
    app.update_model(delta(10));
    assert_eq!(app.seq, 12);
    assert_eq!(app.generation, generation);
    assert!(
        matches!(app.timeline.rows.back().unwrap().block.content(),crate::document::Block::Live(text) if text=="先后!")
    );
    app.update_model(delta(14));
    assert!(app.opening);
    assert_ne!(app.generation, generation);
}

#[test]
fn shutdown_keeps_rendering_until_the_blocking_pool_and_worker_finish() {
    use crate::Conversation;
    use std::time::Duration;

    let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    let (release, blocked) = mpsc::channel::<()>();
    let (release_now, release_requested) = mpsc::channel::<()>();
    let release_guard = std::thread::spawn(move || {
        let _ = release_requested.recv_timeout(Duration::from_secs(10));
        let _ = release.send(());
    });
    let (started, running) = mpsc::channel::<()>();
    let (wakes, completed) = mpsc::channel::<()>();
    let waker = Waker::new(move || {
        let _ = wakes.send(());
    });
    let (stop, stopping) = oneshot::channel();
    let worker = std::thread::spawn(move || {
        blocked_worker(started, blocked, stopping);
        waker.wake();
    });
    running.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut backend = Backend::with_updates(std::iter::empty());
    backend.worker = Some(worker);
    backend.stop = Some(stop);
    let mut app = Conversation::default();
    app.backend = Some(backend);
    let requested = Instant::now();
    app.request_shutdown();
    assert!(!context.frame(&mut target, &mut app).quit);
    assert!(requested.elapsed() < Duration::from_millis(250));
    assert!(!app.backend.as_ref().unwrap().shutdown_finished());
    for _ in 0..4 {
        assert!(!context.frame(&mut target, &mut app).quit);
        assert!(!app.backend.as_ref().unwrap().shutdown_finished());
    }
    assert_eq!(target.snapshot().width, 640);
    release_now.send(()).unwrap();
    completed.recv_timeout(Duration::from_secs(5)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !context.frame(&mut target, &mut app).quit {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(
        app.backend
            .as_ref()
            .unwrap()
            .worker
            .as_ref()
            .unwrap()
            .is_finished()
    );
    drop(app);
    release_guard.join().unwrap();
}

fn blocked_worker(
    started: std::sync::mpsc::Sender<()>,
    blocked: std::sync::mpsc::Receiver<()>,
    stopping: tokio::sync::oneshot::Receiver<()>,
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::task::spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = blocked.recv();
        });
        let _ = stopping.await;
    });
    shutdown_runtime(runtime);
}

#[test]
fn shutdown_finishes_with_an_open_agent_pipe() {
    use std::io::Read;
    use std::time::Duration;

    let (mut stdout, inherited_writer) = std::io::pipe().unwrap();
    let (started, reading) = mpsc::channel();
    let (finished, stopped) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = stdout.read(&mut [0]);
        });
        reading.recv_timeout(Duration::from_secs(5)).unwrap();
        shutdown_runtime(runtime);
        finished.send(()).unwrap();
    });
    // A descendant can keep the write end open after the session has closed.
    let result = stopped.recv_timeout(Duration::from_secs(5));
    drop(inherited_writer);
    worker.join().unwrap();
    result.expect("backend shutdown waited for pipe EOF");
}

#[test]
fn final_draft_writer_completes_with_frames_without_app_updates() {
    use crate::Conversation;
    use std::time::Duration;

    let directory = std::env::temp_dir().join(format!(
        "arco-native-frame-close-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let home = arco_core::home::Home::open(directory.join(".arco"), directory.clone()).unwrap();
    let core = Core::new(home, arco_core::registry::Registry::default());
    let mut app = Conversation::default();
    app.core = Arc::downgrade(&core);
    app.backend = Some(Backend::with_updates(std::iter::empty()));
    app.shutdown = crate::Shutdown::FinalDrafts(crate::ExitAction::Quit);
    let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !context.frame(&mut target, &mut app).quit {
        assert!(
            Instant::now() < deadline,
            "frame-only close must consume the draft barrier and notice the writer's completed epilogue"
        );
        std::thread::yield_now();
    }
    drop(app);
    drop(core);
    std::fs::remove_dir_all(directory).unwrap();
}

struct ChannelDriver {
    commands: queue::UnboundedSender<Command>,
    requests: queue::UnboundedReceiver<Message>,
    replies: queue::UnboundedSender<Message>,
    updates: mail::Receiver,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl ChannelDriver {
    fn new() -> Self {
        Self::transport(false)
    }

    /// A client whose transport is a relay circuit to a paired computer.
    fn relay() -> Self {
        Self::transport(true)
    }

    fn transport(relay: bool) -> Self {
        let (commands, mut command_rx) = queue::unbounded_channel();
        let (outgoing, requests) = queue::unbounded_channel();
        let (replies, incoming) = queue::unbounded_channel();
        let (tx, updates) = mail::channel();
        let mailbox = Mailbox {
            tx,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let task = tokio::spawn(async move {
            let mut client = Client::new(Socket::Channel { incoming, outgoing }, &mailbox);
            client.relay =
                relay.then(|| Box::new(super::relay_guards::Relay::new("device-1".to_owned())));
            client.serve(&mut command_rx).await
        });
        Self {
            commands,
            requests,
            replies,
            updates,
            task,
        }
    }

    async fn request(&mut self) -> Value {
        let packet = tokio::time::timeout(std::time::Duration::from_secs(5), self.requests.recv())
            .await
            .expect("Expected the foreground request to reach the transport")
            .expect("Client transport ended");
        serde_json::from_str(packet.to_text().unwrap()).unwrap()
    }

    fn subscriptions(&self, ids: &[&str]) {
        self.commands
            .send(Command::Subscriptions(
                ids.iter().map(|id| (*id).to_owned()).collect(),
            ))
            .unwrap();
    }

    fn reply(&self, id: u64, result: Value) {
        self.replies
            .send(Message::Text(
                json!({"id":id,"result":result}).to_string().into(),
            ))
            .unwrap();
    }

    async fn update(&self) -> Update {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match self.updates.try_recv() {
                    Ok(update) => return update,
                    Err(mpsc::TryRecvError::Empty) => {
                        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => panic!("Client mailbox ended"),
                }
            }
        })
        .await
        .expect("Expected a transport update")
    }

    async fn finish(self) {
        drop(self.commands);
        self.task.await.unwrap().unwrap();
    }
}

fn open_snapshot(id: &str) -> Value {
    json!({
        "thread": {
            "id": id, "nativeId": id, "agentId": "fixture", "title": "Latest",
            "source": "cli", "status": "idle", "updatedAt": 0,
            "live": false, "resumable": true, "childCount": 0, "archived": false
        },
        "items": [arco_proto::Item {
            id: "body".into(), ordinal: 1, ts: None, turn_id: None,
            kind: arco_proto::ItemKind::AgentMessage {
                text: "Latest body".into(), streaming: false
            }
        }],
        "hasMore": false, "seq": 7, "options": [], "commands": [],
        "usage": arco_proto::ThreadUsage::default(), "queue": []
    })
}
