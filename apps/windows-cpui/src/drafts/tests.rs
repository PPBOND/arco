use super::*;

fn exit_send() -> Pending {
    Pending::Sent {
        thread: "owner".into(),
        text: "send intent".into(),
        cleared_text: false,
        attachments: 0,
        reviews: Vec::new(),
        replies: Vec::new(),
        method: "threads.send",
        params: serde_json::json!({"threadId":"owner","clientMessageId":"exit-receipt","content":[{"type":"text","text":"send intent"}]}).into(),
        generation: 0,
    }
}

fn written_patch(commands: &mpsc::Receiver<Command>, revision: u64) -> Saved {
    for command in commands.try_iter() {
        if let Command::Write(writes) = command {
            for (_, patch) in writes {
                if patch.revision == revision {
                    return patch.draft;
                }
            }
        }
    }
    panic!("missing draft revision {revision}");
}

#[test]
fn deferred_send_crosses_the_shared_quit_and_update_draft_gate_without_being_lost() {
    let mut app = Conversation::default();
    let (backend, mut outbound) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.drafts.insert("owner".into(), "send intent".into());
    app.product.pending_sends.insert("owner".into());
    let commands = recording_writer(&mut app);
    let params = serde_json::json!({"threadId":"owner","clientMessageId":"exit-receipt","content":[{"type":"text","text":"send intent"}]});
    app.rpc("threads.send", params.clone(), exit_send());
    let id = app.product.next;
    let revision = app.product.composer.drafts.latest["owner"];
    assert!(written_patch(&commands, revision).attempt.is_some());
    app.request_shutdown();
    assert!(app.native_has_work());
    assert!(!app.poll_shutdown());
    assert!(
        !app.product
            .composer
            .drafts
            .worker
            .as_ref()
            .unwrap()
            .stopping
    );
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision,
    });
    assert!(
        matches!(outbound.try_recv(), Ok(crate::backend::Command::Rpc(sent, "threads.send", value)) if sent == id && value == params)
    );
    assert!(!app.has_deferred_draft_rpcs());
    assert!(app.pending_delivery());
    assert!(!app.poll_shutdown());
    app.receive_reply(id, serde_json::json!({}));
    assert!(!app.pending_delivery());
    assert!(!app.poll_shutdown());
    let cleared = app.product.composer.drafts.latest["owner"];
    assert!(written_patch(&commands, cleared).attempt.is_none());
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision: cleared,
    });
    assert!(!app.poll_shutdown());
    assert!(matches!(app.shutdown, crate::Shutdown::FinalDrafts(_)));
    assert!(!app.poll_shutdown());
    let barrier = app.product.composer.drafts.shutdown_barrier.unwrap().0;
    app.draft_reply(Reply::Barrier(barrier));
    assert!(app.poll_shutdown());
    assert!(app.product.pending_sends.is_empty());
}

#[test]
fn final_receipts_are_drained_and_saved_before_the_writer_can_stop() {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.drafts.insert("owner".into(), "send intent".into());
    app.product.pending_sends.insert("owner".into());
    app.product.pending.insert(7, exit_send());
    let commands = recording_writer(&mut app);
    app.backend = Some(crate::backend::Backend::with_updates([
        crate::backend::Update::Reply(7, serde_json::json!({})),
    ]));
    app.shutdown = crate::Shutdown::Backend(crate::ExitAction::Quit);
    assert!(
        !app.poll_shutdown(),
        "the completed worker still has an unread receipt"
    );
    assert!(!writer_stopping(&app));
    app.pump_backend();
    assert!(!app.pending_delivery());
    assert!(app.product.composer.drafts.dirty.contains("owner"));
    assert!(!app.poll_shutdown());
    assert!(matches!(app.shutdown, crate::Shutdown::FinalDrafts(_)));
    let cleared = app.product.composer.drafts.latest["owner"];
    assert!(written_patch(&commands, cleared).attempt.is_none());
    assert!(!writer_stopping(&app));
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision: cleared,
    });
    assert!(!app.poll_shutdown());
    let old_barrier = app.product.composer.drafts.shutdown_barrier.unwrap().0;
    app.mark_draft("owner");
    assert!(
        !app.poll_shutdown(),
        "a reply after an earlier barrier must be saved again"
    );
    assert!(!writer_stopping(&app));
    app.draft_reply(Reply::Barrier(old_barrier));
    let final_revision = app.product.composer.drafts.latest["owner"];
    written_patch(&commands, final_revision);
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision: final_revision,
    });
    assert!(!app.poll_shutdown());
    let final_barrier = app.product.composer.drafts.shutdown_barrier.unwrap().0;
    assert_ne!(old_barrier, final_barrier);
    app.draft_reply(Reply::Barrier(final_barrier));
    assert!(app.poll_shutdown());
    assert!(writer_stopping(&app));
}

#[test]
fn shutdown_saves_a_recent_reading_place_before_the_barrier_without_typing() {
    use crate::reading::{Place, Spot};
    let mut app = Conversation::default();
    let writes = recording_writer(&mut app);
    app.open("codex:a".into());
    let place = Place {
        spot: Spot::Past(1, 2, 0),
        above: 4.,
    };
    app.bookmarks.insert("codex:a".into(), place);
    app.remember_places(false);
    assert!(app.product.composer.drafts.moved.is_some());
    app.request_shutdown();
    assert!(!app.poll_shutdown());
    assert!(!app.poll_shutdown());
    assert!(matches!(writes.try_recv(), Ok(Command::RememberPlaces(p)) if p["codex:a"] == place));
    assert!(matches!(writes.try_recv(), Ok(Command::Barrier(_))));
}

#[test]
fn shutdown_waits_for_the_latest_draft_write_acknowledgement() {
    let mut app = Conversation::default();
    app.product.composer.drafts.latest.insert("owner".into(), 7);
    app.request_shutdown();
    assert!(!app.poll_shutdown());
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision: 6,
    });
    assert!(!app.poll_shutdown());
    app.draft_reply(Reply::Written {
        key: "owner".into(),
        revision: 7,
    });
    assert!(!app.poll_shutdown());
    assert!(app.poll_shutdown());
}
fn loaded(drafts: HashMap<String, Saved>) -> Reply {
    Reply::Loaded(Load {
        drafts,
        ..Default::default()
    })
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!(
            "arco-native-drafts-{}",
            uuid::Uuid::new_v4().simple()
        )))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("arco-native-drafts-")
        );
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn startup(
    root: &Path,
) -> (
    Conversation,
    tokio::sync::mpsc::UnboundedReceiver<crate::backend::Command>,
) {
    let (backend, commands) = crate::backend::Backend::recording();
    let mut app = Conversation::default();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.ready = true;
    app.product.host.visible = true;
    let worker = Worker::start(root.to_owned(), cpui::Waker::new(|| {}));
    let reply = worker.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(reply, Reply::Loaded(_)));
    app.product.composer.drafts.worker = Some(worker);
    app.draft_reply(reply);
    (app, commands)
}

fn opened(app: &mut Conversation, id: &str) {
    assert_eq!(app.selected, id);
    let (agent, native) = id.split_once(':').unwrap();
    let thread = serde_json::from_value(serde_json::json!({
        "id":id, "agentId":agent, "nativeId":native, "title":"Fixture",
        "updatedAt":1, "source":"cli", "status":"idle", "live":false,
        "resumable":false, "childCount":0, "archived":false
    }))
    .unwrap();
    let result = arco_proto::rpc::ThreadOpenResult {
        thread,
        items: vec![],
        has_more: false,
        seq: 1,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
        pending_requests: vec![],
    };
    app.update_model(crate::backend::Update::opened(app.generation, result));
    app.finish_history_for_test();
    app.poll_drafts(cpui::Waker::new(|| {}));
}

fn recording_writer(app: &mut Conversation) -> mpsc::Receiver<Command> {
    let (tx, commands) = mpsc::channel();
    let (_replies, rx) = mpsc::channel();
    app.product.composer.drafts.worker = Some(Worker {
        tx,
        rx,
        join: None,
        stopping: false,
    });
    app.product.composer.drafts.loaded = true;
    commands
}

fn snapshot(app: &mut Conversation, commands: &mpsc::Receiver<Command>, thread: &str) -> Saved {
    app.mark_draft(thread);
    app.flush_drafts(true);
    let patches = loop {
        match commands.recv_timeout(Duration::from_secs(5)).unwrap() {
            Command::Write(patches) => break patches,
            Command::Claim(_) => {}
            _ => panic!("draft write expected"),
        }
    };
    patches
        .into_iter()
        .find(|(key, _)| key == thread)
        .unwrap()
        .1
        .draft
}

fn attempt(thread: &str, receipt: &str) -> Attempt {
    Attempt {
        image_slots: vec![],
        method: if thread.is_empty() {
            "threads.start"
        } else {
            "threads.send"
        }
        .into(),
        params: serde_json::json!({"threadId":thread,"clientMessageId":receipt,"content":[]}),
        text: "earlier send".into(),
        reviews: Vec::new(),
        replies: vec![crate::replies::Reply {
            id: "quoted".into(),
            quote: "source".into(),
            text: "reply".into(),
        }],
    }
}

fn png(data: &str) -> ContentBlock {
    ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(data.into()),
        uri: None,
    }
}

#[path = "tests/closing.rs"]
mod closing;
#[path = "tests/delivery.rs"]
mod delivery;
#[path = "tests/files.rs"]
mod files;
#[path = "tests/images.rs"]
mod images;
#[path = "tests/queue.rs"]
mod queue;
#[path = "tests/recovery.rs"]
mod recovery;
#[path = "tests/repair.rs"]
mod repair;
#[path = "tests/restart.rs"]
mod restart;

fn writer_stopping(app: &Conversation) -> bool {
    app.product
        .composer
        .drafts
        .worker
        .as_ref()
        .unwrap()
        .stopping
}
