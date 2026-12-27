use super::*;

const THREAD: &str = "codex:a";
const WORDS: &str = "latest words";

fn wake() -> cpui::Waker {
    cpui::Waker::new(|| {})
}

fn type_words(app: &mut Conversation) {
    app.drafts.insert(THREAD.into(), WORDS.into());
    app.mark_draft(THREAD);
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_window_on_a_separate_core_quits_without_a_drafts_directory() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let core = |drafts| {
        crate::backend::Update::Core(std::sync::Weak::new(), runtime.handle().clone(), drafts)
    };
    let mut app = Conversation::default();
    type_words(&mut app);
    app.request_shutdown();
    assert!(
        !app.poll_shutdown(),
        "a core that still starts can bring a directory"
    );
    app.update_model(core(None));
    assert!((0..4).any(|_| app.poll_shutdown()));

    // With a directory, the window still waits for the write.
    let home = Fixture::new();
    let mut app = Conversation::default();
    let worker = Worker::start(home.0.clone(), wake());
    app.update_model(core(Some(Box::new(worker))));
    type_words(&mut app);
    app.request_shutdown();
    until("the embedded window never quit", || {
        app.poll_drafts(wake());
        app.poll_shutdown()
    });
    assert_eq!(load(&home.0).unwrap().drafts[THREAD].text, WORDS);
}

#[cfg(windows)]
const CARD: &str = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";

/// The window after the user disconnected the paired computer of `view`.
#[cfg(windows)]
fn disconnected(home: &Path, view: Conversation) -> Conversation {
    let mut window = Conversation::sample_window(home);
    let computer = Conversation::sample_computer(CARD, "Studio", home, view);
    window.relay.sample_computer(computer);
    window.relay.sample_disconnect(CARD);
    assert!(window.relay.sample_opened().is_empty());
    window
}

#[cfg(windows)]
#[test]
fn a_disconnected_computer_saves_on_a_slow_disk_while_the_window_goes_on() {
    let home = Fixture::new();
    let (tx, commands) = mpsc::channel();
    let (replies, rx) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let join = thread::spawn(move || {
        let _ = released.recv_timeout(Duration::from_secs(20));
    });
    let mut view = Conversation::default();
    view.product.composer.drafts.worker = Some(Worker {
        tx,
        rx,
        join: Some(join),
        stopping: false,
    });
    view.product.composer.drafts.loaded = true;
    type_words(&mut view);
    let mut window = disconnected(&home.0, view);
    let mut written = None;
    for command in commands.try_iter() {
        match command {
            Command::Write(patches) => {
                assert_eq!(patches.len(), 1);
                written = patches.into_iter().next();
            }
            Command::Stop | Command::StopQuiet => panic!("the writer has not answered yet"),
            _ => {}
        }
    }
    let (key, patch) = written.expect("the last words go to the writer at once");
    assert_eq!((key.as_str(), patch.draft.text.as_str()), (THREAD, WORDS));
    for _ in 0..3 {
        window.update_computers(wake());
        assert_eq!(window.relay.sample_closing(), [CARD]);
    }
    let early = |command| {
        matches!(
            command,
            Command::Write(_) | Command::Stop | Command::StopQuiet
        )
    };
    assert!(!commands.try_iter().any(early));

    let revision = patch.revision;
    replies.send(Reply::Written { key, revision }).unwrap();
    window.update_computers(wake());
    let barrier = commands.try_iter().find_map(|command| match command {
        Command::Barrier(id) => Some(id),
        _ => None,
    });
    replies.send(Reply::Barrier(barrier.unwrap())).unwrap();
    window.update_computers(wake());
    let stopped = |command| matches!(command, Command::StopQuiet);
    assert!(commands.try_iter().any(stopped));
    assert_eq!(window.relay.sample_closing(), [CARD]);
    let running = release.send(()).is_ok();
    assert!(running, "the window stood still until the writer had ended");
    until("the saved view stayed", || {
        window.update_computers(wake());
        window.relay.sample_closing().is_empty()
    });
    assert!(window.status.is_empty());
}

#[cfg(windows)]
#[test]
fn a_disconnected_computer_that_cannot_save_holds_the_exit_until_a_retry_succeeds() {
    let home = Fixture::new();
    let root = home.0.join("computer-drafts-v1").join(CARD);
    let (mut view, _requests) = startup(&root);
    type_words(&mut view);
    // A file has the name of the directory, so every write fails.
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::write(&root, "in the way").unwrap();
    let mut window = disconnected(&home.0, view);
    until("the failure never showed", || {
        window.update_computers(wake());
        window.closed_computer_error().is_some()
    });
    assert!(window.status.starts_with("Studio · "));
    let told = window.status_serial;
    window.request_shutdown();
    for _ in 0..5 {
        window.poll_closed_computers(wake());
        assert!(!window.poll_shutdown());
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(window.status_serial, told, "one failure is told once");
    assert_eq!(window.relay.sample_closing(), [CARD]);

    fs::remove_file(&root).unwrap();
    window.retry_closed_computers();
    until("the window never quit", || {
        window.poll_closed_computers(wake());
        window.poll_shutdown()
    });
    assert_eq!(load(&root).unwrap().drafts[THREAD].text, WORDS);
}
