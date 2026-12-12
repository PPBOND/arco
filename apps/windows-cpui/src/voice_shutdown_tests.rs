use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};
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
    let (_, segments) = mpsc::sync_channel(4);
    app.voice.epoch += 1;
    app.voice.session = Some(Session {
        epoch: app.voice.epoch,
        operation: 0,
        target: app.voice_target(),
        recorder: Some(recorder),
        state: Arc::default(),
        level: Arc::default(),
        segments,
        stopping: false,
        stage: None,
        insert: Some("cancelled voice text".into()),
        inserted: false,
        had_error: false,
        caret: None,
    });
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
