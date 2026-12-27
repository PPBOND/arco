use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const CHANGED: u8 = 1;
const LOST: u8 = 2;
const COALESCE: Duration = Duration::from_millis(800);
const RETRY: Duration = Duration::from_secs(30);

/// More paths than this between two looks count as a change of everything.
const PATHS: usize = 1024;

/// What changed below the watched folder since the last look.
#[derive(Default)]
pub(super) struct Changed {
    everything: bool,
    /// Path keys, and whether the change also moves what is below the path. A save only touches
    /// the time of its folder, but a renamed folder takes its files along.
    paths: HashMap<String, bool>,
}

// Windows can report either spelling of a name. A short name does not tell the long one.
fn has_short_name(path: &str) -> bool {
    path.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

impl Changed {
    pub(super) fn everything() -> Self {
        Self {
            everything: true,
            ..Default::default()
        }
    }

    pub(super) fn note(&mut self, root: &Path, path: &Path, tree: bool) {
        if self.everything {
            return;
        }
        let below = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
        if has_short_name(&below) {
            *self = Self::everything();
            return;
        }
        let key = crate::sidebar::path_key(&path.to_string_lossy());
        *self.paths.entry(key).or_default() |= tree;
        if self.paths.len() > PATHS {
            *self = Self::everything();
        }
    }

    /// Whether the file at `path` may read differently now. Nothing tells about a file outside
    /// the watched `root`, so it counts as changed each time.
    pub(super) fn touches(&self, root: &str, path: &str) -> bool {
        if self.everything {
            return true;
        }
        let (root, path) = (
            crate::sidebar::path_key(root),
            crate::sidebar::path_key(path),
        );
        let Some(below) = path
            .strip_prefix(&root)
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            return true;
        };
        has_short_name(below)
            || below
                .split('/')
                .any(|part| matches!(part, "" | "." | ".." | "~"))
            || self.paths.contains_key(&path)
            || path
                .match_indices('/')
                .any(|(at, _)| self.paths.get(&path[..at]) == Some(&true))
    }

    /// Whether Git may compare or blame differently now, also for a file that did not change.
    pub(super) fn repository(&self) -> bool {
        self.everything
            || self.paths.keys().any(|path| {
                path.split('/')
                    .any(|part| matches!(part, ".git" | ".gitattributes"))
            })
    }
}

struct Subscription {
    _watcher: RecommendedWatcher,
    events: Arc<AtomicU8>,
    changed: Arc<Mutex<Changed>>,
}

impl Subscription {
    fn open(path: &Path, waker: cpui::Waker) -> notify::Result<Self> {
        let events = Arc::new(AtomicU8::new(0));
        let pending = events.clone();
        let changed = Arc::new(Mutex::new(Changed::default()));
        let noted = changed.clone();
        let root = path.to_owned();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let flags = match &result {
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
                // Publish and drain each batch under the same lock. Wake outside it.
                let wake = {
                    let mut noted = noted.lock().unwrap_or_else(|e| e.into_inner());
                    match &result {
                        Ok(event) if flags & LOST == 0 && !event.paths.is_empty() => {
                            let tree = match event.kind {
                                EventKind::Modify(kind) => {
                                    matches!(kind, notify::event::ModifyKind::Name(_))
                                }
                                _ => true,
                            };
                            for path in &event.paths {
                                noted.note(&root, path, tree);
                            }
                        }
                        _ => *noted = Changed::everything(),
                    }
                    pending.fetch_or(flags, Ordering::AcqRel) == 0
                };
                if wake {
                    waker.wake();
                }
            })?;
        watcher.watch(path, RecursiveMode::Recursive)?;
        Ok(Self {
            _watcher: watcher,
            events,
            changed,
        })
    }

    /// The flags and paths since the last call.
    fn take(&self) -> (u8, Changed) {
        let mut changed = self.changed.lock().unwrap_or_else(|e| e.into_inner());
        let flags = self.events.swap(0, Ordering::AcqRel);
        (flags, std::mem::take(&mut *changed))
    }
}

#[derive(Default)]
pub(super) struct Watch {
    path: String,
    remote: bool,
    subscription: Option<Subscription>,
    opening: Option<mpsc::Receiver<Option<Subscription>>>,
    next_refresh: Option<Instant>,
    retry: Option<Instant>,
}

impl Watch {
    fn retry_after(&mut self, ui: &mut cpui::Ui<'_>, delay: Duration) {
        self.retry = Some(Instant::now() + delay);
        ui.request_repaint_after(delay);
    }

    /// What changed, at most once per [`COALESCE`].
    pub fn poll(&mut self, path: &str, remote: bool, ui: &mut cpui::Ui<'_>) -> Option<Changed> {
        if self.path != path || self.remote != remote {
            *self = Self {
                path: path.to_owned(),
                remote,
                ..Default::default()
            };
        }
        if path.is_empty() {
            return None;
        }
        let now = Instant::now();
        if let Some(receiver) = &self.opening {
            match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                result => {
                    self.subscription = result.ok().flatten();
                    self.opening = None;
                    if self.subscription.is_none() {
                        self.retry_after(ui, RETRY);
                    }
                    // Catch changes racing registration, including after returning from a side pane.
                    return Some(Changed::everything());
                }
            }
        }
        if let Some(subscription) = &self.subscription {
            if subscription.events.load(Ordering::Acquire) == 0 {
                return None;
            }
            if let Some(delay) = self
                .next_refresh
                .and_then(|at| at.checked_duration_since(now))
            {
                ui.request_repaint_after(delay);
                return None;
            }
            self.next_refresh = Some(now + COALESCE);
            let (flags, changed) = subscription.take();
            if flags & LOST == 0 {
                return Some(changed);
            }
            self.subscription = None;
            self.retry = None;
        }
        if let Some(delay) = self.retry.and_then(|at| at.checked_duration_since(now)) {
            ui.request_repaint_after(delay);
            return None;
        }
        // A paired Windows host may have the exact same absolute path as this computer.
        if remote || !Path::new(path).is_absolute() {
            self.retry_after(ui, RETRY);
            return Some(Changed::everything());
        }
        let (send, receive) = mpsc::channel();
        let target = self.path.clone();
        let waker = ui.waker();
        if crate::history_load::try_background(move || {
            let result = Subscription::open(Path::new(&target), waker.clone()).ok();
            if send.send(result).is_ok() {
                waker.wake();
            }
        })
        .is_ok()
        {
            self.opening = Some(receive);
            None
        } else if self.retry.is_some() {
            // Repeated rejection also covers a pool with no workers.
            self.retry_after(ui, RETRY);
            Some(Changed::everything())
        } else {
            self.retry_after(ui, COALESCE);
            None
        }
    }
}

#[test]
fn posix_and_remote_windows_roots_do_not_watch_the_local_drive() {
    struct Frame(Watch);
    impl cpui::App for Frame {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            for (root, remote) in [("/srv/project", false), ("C:/project", true)] {
                let changed = self.0.poll(root, remote, ui).unwrap();
                assert!(changed.everything);
                assert!(self.0.opening.is_none() && self.0.subscription.is_none());
                assert!(self.0.poll(root, remote, ui).is_none());
            }
            assert!(self.0.poll("", false, ui).is_none() && self.0.retry.is_none());
        }
    }
    crate::test_driver::Driver::new(Frame(Watch::default()));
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
    let (flags, changed) = watcher.take();
    assert_eq!(flags, CHANGED);
    assert!(!changed.paths.is_empty() || changed.everything);
    std::fs::remove_file(path).unwrap();
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(watcher.events.load(Ordering::Acquire), CHANGED);
}

#[test]
fn external_saves_name_their_file_and_a_folder_rename_reaches_the_files_in_it() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("dir");
    std::fs::create_dir(&folder).unwrap();
    for name in ["shown.rs", "other.rs"] {
        std::fs::write(folder.join(name), "old").unwrap();
    }
    let (wake, rx) = mpsc::channel();
    let watcher = Subscription::open(
        root.path(),
        cpui::Waker::new(move || {
            let _ = wake.send(());
        }),
    )
    .unwrap();
    let base = root.path().to_string_lossy().into_owned();
    let shown = folder.join("shown.rs").to_string_lossy().into_owned();
    let other = folder.join("other.rs").to_string_lossy().into_owned();
    // Collects until the change is in, as one save can come as several events.
    let settle = |file: &str| {
        let mut touched = (false, false);
        while !touched.0 {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let (flags, changed) = watcher.take();
            assert_eq!(flags & LOST, 0);
            touched.0 |= changed.touches(&base, file);
            touched.1 |= changed.touches(&base, &shown);
        }
        touched.1
    };
    std::fs::write(folder.join("other.rs"), "changed").unwrap();
    assert!(
        !settle(&other),
        "another file's save must not touch this one"
    );
    // Editors often replace a file by renaming a finished copy over it.
    std::fs::write(root.path().join("copy"), "new").unwrap();
    std::fs::rename(root.path().join("copy"), folder.join("shown.rs")).unwrap();
    assert!(settle(&shown));
    std::fs::rename(&folder, root.path().join("moved")).unwrap();
    assert!(settle(&shown));
}

#[test]
fn changes_match_by_place_and_unknown_ones_match_everything() {
    let root = Path::new(r"C:\Repo");
    let changed = |paths: &[(&str, bool)]| {
        let mut changed = Changed::default();
        for (path, tree) in paths {
            changed.note(root, &root.join(path), *tree);
        }
        changed
    };
    let touches = |changed: &Changed, path: &str| changed.touches("C:/Repo", path);
    let save = changed(&[(r"src\b.rs", false), ("src", false)]);
    assert!(touches(&save, "c:/repo/SRC/b.rs"));
    assert!(!touches(&save, "C:/Repo/src/a.rs"));
    assert!(!save.repository());
    let moved = changed(&[("src", false), ("src", true), ("src", false)]);
    assert_eq!(moved.paths.len(), 1);
    assert!(touches(&moved, "C:/Repo/src/a.rs"));
    assert!(!touches(&moved, "C:/Repo/src2/a.rs"));
    // Outside the watched folder there are no events to go by.
    assert!(touches(&save, "D:/notes.md"));
    assert!(touches(&save, r"C:\Repo\~\notes.md"));
    assert!(touches(&save, r"C:\Repo\SRC~1\b.rs"));
    assert!(touches(&save, r"C:\Repo\src\\b.rs"));
    assert!(changed(&[(r".git\index", false)]).repository());
    assert!(touches(&changed(&[(r"SRC~1\b.rs", false)]), "C:/Repo/a.rs"));
    assert!(touches(&Changed::everything(), "C:/Repo/a.rs"));
    let mut many = Changed::default();
    for i in 0..PATHS {
        many.note(root, &root.join(i.to_string()), false);
    }
    many.note(root, &root.join("0"), false);
    many.note(root, &root.join("0"), true);
    assert!(!many.everything && !touches(&many, "C:/Repo/other.rs"));
    assert!(touches(&many, "C:/Repo/0/a.rs"));
    many.note(root, &root.join("one-more"), false);
    assert!(many.everything && many.paths.is_empty());
}
