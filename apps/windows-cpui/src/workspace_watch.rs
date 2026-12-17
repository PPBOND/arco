use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const CHANGED: u8 = 1;
const LOST: u8 = 2;
const COALESCE: Duration = Duration::from_millis(800);
const RETRY: Duration = Duration::from_secs(30);

struct Subscription {
    _watcher: RecommendedWatcher,
    events: Arc<AtomicU8>,
}

impl Subscription {
    fn open(path: &Path, waker: cpui::Waker) -> notify::Result<Self> {
        let events = Arc::new(AtomicU8::new(0));
        let pending = events.clone();
        let root = path.to_owned();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let flags = match result {
                    Ok(event) if event.need_rescan() => CHANGED | LOST,
                    Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                    Ok(event)
                        if event.paths.contains(&root)
                            && matches!(
                                event.kind,
                                EventKind::Remove(_)
                                    | EventKind::Modify(notify::event::ModifyKind::Name(_))
                            ) =>
                    {
                        CHANGED | LOST
                    }
                    Ok(_) => CHANGED,
                    Err(_) => CHANGED | LOST,
                };
                if pending.fetch_or(flags, Ordering::AcqRel) == 0 {
                    waker.wake();
                }
            })?;
        watcher.watch(path, RecursiveMode::Recursive)?;
        Ok(Self {
            _watcher: watcher,
            events,
        })
    }
}

#[derive(Default)]
pub(super) struct Watch {
    path: String,
    subscription: Option<Subscription>,
    opening: Option<mpsc::Receiver<Option<Subscription>>>,
    next_refresh: Option<Instant>,
    retry: Option<Instant>,
}

impl Watch {
    pub fn poll(&mut self, path: &str, ui: &mut cpui::Ui<'_>) -> bool {
        if self.path != path {
            *self = Self {
                path: path.to_owned(),
                ..Default::default()
            };
        }
        if path.is_empty() {
            return false;
        }
        let now = Instant::now();
        if let Some(receiver) = &self.opening {
            match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return false,
                result => {
                    self.subscription = result.ok().flatten();
                    self.opening = None;
                    if self.subscription.is_none() {
                        self.retry = Some(now + RETRY);
                        ui.request_repaint_after(RETRY);
                    }
                    // Catch changes racing registration, including after returning from a side pane.
                    return true;
                }
            }
        }
        if let Some(subscription) = &self.subscription {
            if subscription.events.load(Ordering::Acquire) == 0 {
                return false;
            }
            if let Some(delay) = self
                .next_refresh
                .and_then(|at| at.checked_duration_since(now))
            {
                ui.request_repaint_after(delay);
                return false;
            }
            self.next_refresh = Some(now + COALESCE);
            if subscription.events.swap(0, Ordering::AcqRel) & LOST == 0 {
                return true;
            }
            self.subscription = None;
            self.retry = None;
        }
        if let Some(delay) = self.retry.and_then(|at| at.checked_duration_since(now)) {
            ui.request_repaint_after(delay);
            return false;
        }
        let (send, receive) = mpsc::channel();
        let target = self.path.clone();
        let waker = ui.waker();
        if crate::history_load::background(move || {
            let result = Subscription::open(Path::new(&target), waker.clone()).ok();
            if send.send(result).is_ok() {
                waker.wake();
            }
        })
        .is_ok()
        {
            self.opening = Some(receive);
        } else {
            ui.request_repaint_after(COALESCE);
        }
        false
    }
}

#[test]
fn directory_signal_observes_external_nested_edits_and_rearms() {
    let root = tempfile::tempdir().unwrap();
    let nested = root.path().join("dir");
    std::fs::create_dir(&nested).unwrap();
    let path = nested.join("file.rs");
    std::fs::write(&path, "old").unwrap();
    let (wake, rx) = mpsc::channel();
    let watcher = Subscription::open(
        root.path(),
        cpui::Waker::new(move || {
            let _ = wake.send(());
        }),
    )
    .unwrap();
    std::fs::write(&path, "changed").unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(watcher.events.swap(0, Ordering::AcqRel), CHANGED);
    std::fs::remove_file(path).unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(watcher.events.load(Ordering::Acquire), CHANGED);
}
