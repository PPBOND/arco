use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc;
use std::thread::JoinHandle;

#[derive(Clone, Default)]
struct Observed {
    cancelled: Arc<AtomicBool>,
    dropped: Arc<AtomicUsize>,
    dropped_running: Arc<AtomicBool>,
}

struct BlockedCapture {
    cancel: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
    observed: Observed,
}

impl Capture for BlockedCapture {
    fn cancel(&self) {
        self.observed.cancelled.store(true, Ordering::Release);
        let _ = self.cancel.send(());
    }

    fn stop(&self) {
        self.cancel();
    }

    fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for BlockedCapture {
    fn drop(&mut self) {
        if !self.is_finished() {
            self.observed.dropped_running.store(true, Ordering::Release);
        }
        self.cancel();
        self.worker.take().unwrap().join().unwrap();
        self.observed.dropped.fetch_add(1, Ordering::AcqRel);
    }
}

fn blocked_capture() -> (Box<dyn Capture>, mpsc::Sender<()>, Observed) {
    let (cancel, cancelled) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let observed = Observed::default();
    let worker = std::thread::spawn(move || {
        // A failed assertion must still allow the joining owner to unwind.
        let _ = cancelled.recv_timeout(Duration::from_secs(10));
        let _ = released.recv_timeout(Duration::from_secs(10));
    });
    (
        Box::new(BlockedCapture {
            cancel,
            worker: Some(worker),
            observed: observed.clone(),
        }),
        release,
        observed,
    )
}

fn attach(app: &mut Conversation, recorder: Box<dyn Capture>) {
    app.voice.epoch += 1;
    app.voice.session = Some(Session {
        epoch: app.voice.epoch,
        operation: 0,
        target: app.voice_target(),
        recorder: Some(recorder),
        audio: capture::channel().1,
        stopping: false,
        stage: None,
        insert: Some("cancelled voice text".into()),
        inserted: false,
        had_error: false,
        caret: None,
    });
}

/// A microphone that takes a second to stop.
pub(crate) struct SlowMicrophone(Observed);

impl SlowMicrophone {
    /// Records for the conversation in the view.
    pub(crate) fn of(app: &mut Conversation) -> Self {
        let (recorder, release, observed) = blocked_capture();
        attach(app, recorder);
        let cancelled = observed.cancelled.clone();
        std::thread::spawn(move || {
            let begun = Instant::now();
            while !cancelled.load(Ordering::Acquire) && begun.elapsed().as_secs() < 10 {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_secs(1));
            let _ = release.send(());
        });
        Self(observed)
    }

    /// Whether somebody let go of it too early, and so stood still until it had stopped.
    pub(crate) fn held_up(&self) -> bool {
        self.0.dropped_running.load(Ordering::Acquire)
    }

    pub(crate) fn gone(&self) -> bool {
        self.0.dropped.load(Ordering::Acquire) == 1
    }
}

fn app() -> Conversation {
    let mut app = Conversation::default();
    app.backend = Some(crate::backend::Backend::with_updates(std::iter::empty()));
    app.product.connected = true;
    app
}

#[test]
fn active_capture_shutdown_keeps_frames_responsive_until_the_join_is_finished() {
    let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    let mut app = app();
    let (recorder, release, observed) = blocked_capture();
    attach(&mut app, recorder);
    let epoch = app.voice.epoch;
    let requested = Instant::now();
    app.request_shutdown();
    assert!(!context.frame(&mut target, &mut app).quit);
    assert!(requested.elapsed() < Duration::from_millis(250));
    assert!(observed.cancelled.load(Ordering::Acquire));
    assert_eq!(observed.dropped.load(Ordering::Acquire), 0);
    assert!(app.voice.session.is_none());
    assert_eq!(app.voice.retired.len(), 1);
    app.voice_reply(epoch, 0, false, Ok(json!({"text":"late cancelled result"})));
    assert!(app.product.pending.is_empty());
    assert!(app.drafts.is_empty());
    for _ in 0..4 {
        assert!(!context.frame(&mut target, &mut app).quit);
    }
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !context.frame(&mut target, &mut app).quit {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(observed.dropped.load(Ordering::Acquire), 1);
    assert!(!observed.dropped_running.load(Ordering::Acquire));
    assert!(app.voice.retired.is_empty());
}

#[test]
fn shutdown_retains_active_and_older_retired_capture_owners_until_each_finishes() {
    let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    let mut app = app();
    let (older, release_older, older_observed) = blocked_capture();
    attach(&mut app, older);
    app.cancel_voice();
    let (active, release_active, active_observed) = blocked_capture();
    attach(&mut app, active);
    app.request_shutdown();
    assert!(!context.frame(&mut target, &mut app).quit);
    assert_eq!(app.voice.retired.len(), 2);
    assert_eq!(older_observed.dropped.load(Ordering::Acquire), 0);
    assert_eq!(active_observed.dropped.load(Ordering::Acquire), 0);
    release_older.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while older_observed.dropped.load(Ordering::Acquire) == 0 {
        assert!(!context.frame(&mut target, &mut app).quit);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(active_observed.dropped.load(Ordering::Acquire), 0);
    release_active.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !context.frame(&mut target, &mut app).quit {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    for observed in [older_observed, active_observed] {
        assert_eq!(observed.dropped.load(Ordering::Acquire), 1);
        assert!(!observed.dropped_running.load(Ordering::Acquire));
    }
}

/// The user goes on in another conversation while one records, and then minimizes the window.
#[test]
fn a_hidden_window_records_in_no_conversation() {
    let mut app = app();
    app.open("codex:a".into());
    app.open_beside("codex:b".into());
    let (recorder, release, observed) = blocked_capture();
    let _ = release.send(());
    attach(&mut app, recorder);
    app.go_to_open("codex:a");
    let records = |app: &Conversation| app.split.others().any(|pane| pane.voice.in_use());
    assert!(records(&app));
    app.leave_screen();
    assert!(!records(&app) && observed.cancelled.load(Ordering::Acquire));
}

#[test]
fn a_hidden_window_stops_the_microphone_of_the_computer_that_it_shows() {
    let home = tempfile::tempdir().unwrap();
    let mut computer = app();
    computer.product.host.visible = true;
    let (recorder, release, observed) = blocked_capture();
    let _ = release.send(());
    attach(&mut computer, recorder);
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let computer = Conversation::sample_computer(card, "Studio", home.path(), computer);
    let mut window = Conversation::sample_window(home.path());
    window.relay.sample_computer(computer);
    window.product.host.visible = false;
    window.update_computers(cpui::Waker::new(|| {}));
    assert!(observed.cancelled.load(Ordering::Acquire));
}

#[test]
fn a_pane_that_records_closes_without_waiting_for_the_microphone() {
    let mut app = app();
    app.open("codex:a".into());
    app.open_beside("codex:b".into());
    let (recorder, release, observed) = blocked_capture();
    attach(&mut app, recorder);
    let device = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        let _ = release.send(());
    });
    app.close_split_of("codex:b");
    assert!(observed.cancelled.load(Ordering::Acquire));
    let waited = observed.dropped_running.load(Ordering::Acquire);
    device.join().unwrap();
    assert!(
        !waited,
        "the window stood still until the device had stopped"
    );
}

/// What was said in a pane is still being written down when it closes and another one records.
#[test]
fn words_said_in_a_closed_pane_stay_out_of_the_other_draft() {
    let mut app = app();
    app.open("codex:a".into());
    app.open_beside("codex:b".into());
    let transcribe = |app: &mut Conversation| {
        let (recorder, release, _) = blocked_capture();
        attach(app, recorder);
        let _ = release.send(());
        let session = app.voice.session.as_mut().unwrap();
        (session.insert, session.operation) = (None, 1);
        session.stage = Some(Stage::Transcribe);
        let voice = crate::application::SettingsRequest::Voice {
            epoch: session.epoch,
            operation: 1,
            cleanup: false,
        };
        app.rpc("voice.transcribe", json!({}), Pending::Settings(voice));
        app.product.next
    };
    let asked = transcribe(&mut app);
    app.close_split_of("codex:b");
    transcribe(&mut app);
    app.deliver(crate::backend::Update::Reply(
        asked,
        json!({"text":"said in b"}),
    ));
    assert_eq!(app.voice.session.as_ref().unwrap().insert, None);
}

/// The user disconnects a computer from the list, or quits while one is open.
#[test]
fn a_computer_that_records_is_let_go_without_waiting_for_its_microphone() {
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let held_up = [false, true].map(|quits| {
        let home = tempfile::tempdir().unwrap();
        let mut computer = app();
        let microphone = SlowMicrophone::of(&mut computer);
        let computer = Conversation::sample_computer(card, "Studio", home.path(), computer);
        let mut window = Conversation::sample_window(home.path());
        window.relay.sample_computer(computer);
        if quits {
            window.request_shutdown();
            // The window still closes only once every microphone has stopped.
            assert_eq!(window.poll_voice_shutdown(), microphone.gone());
        } else {
            window.relay.sample_disconnect(card);
        }
        microphone.held_up()
    });
    assert_eq!(held_up, [false, false]);
}
