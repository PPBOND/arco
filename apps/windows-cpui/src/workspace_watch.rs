use std::{
    os::windows::ffi::OsStrExt,
    sync::mpsc,
    time::{Duration, Instant},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FindFirstChangeNotificationW(path: *const u16, recursive: i32, filter: u32) -> isize;
    fn FindNextChangeNotification(handle: isize) -> i32;
    fn FindCloseChangeNotification(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
}

struct Signal(isize);
impl Signal {
    fn open(path: &str) -> Option<Self> {
        let wide: Vec<_> = std::ffi::OsStr::new(path)
            .encode_wide()
            .chain(Some(0))
            .collect();
        // File and directory names, size and last write. Watching last access would also observe our reads.
        let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 1, 1 | 2 | 8 | 16) };
        (handle != -1 && handle != 0).then(|| Self(handle))
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}

#[test]
fn directory_signal_observes_external_nested_edits_and_rearms() {
    let root = std::env::temp_dir().join(format!("arco-watch-{}", std::process::id()));
    let nested = root.join("dir");
    std::fs::create_dir_all(&nested).unwrap();
    let path = nested.join("file.rs");
    std::fs::write(&path, "old").unwrap();
    let signal = Signal::open(root.to_str().unwrap()).unwrap();
    std::fs::write(&path, "changed").unwrap();
    assert_eq!(unsafe { WaitForSingleObject(signal.0, 2000) }, 0);
    assert_ne!(unsafe { FindNextChangeNotification(signal.0) }, 0);
    std::fs::remove_file(path).unwrap();
    assert_eq!(unsafe { WaitForSingleObject(signal.0, 2000) }, 0);
    drop(signal);
    std::fs::remove_dir(nested).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[derive(Default)]
pub(super) struct Watch {
    path: String,
    signal: Option<Signal>,
    opening: Option<mpsc::Receiver<Option<Signal>>>,
    check: Option<Instant>,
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
        let Some(registered) = self.poll_registration(now) else {
            return false;
        };
        let interval = Duration::from_millis(800);
        if let Some(signal) = &self.signal {
            let next = self.check.unwrap_or(now);
            if next > now {
                ui.request_repaint_after(next - now);
                return false;
            }
            self.check = Some(now + interval);
            ui.request_repaint_after(interval);
            match unsafe { WaitForSingleObject(signal.0, 0) } {
                0 => {
                    if unsafe { FindNextChangeNotification(signal.0) } == 0 {
                        self.signal = None;
                    }
                    return true;
                }
                // Recheck once after installing the watch, covering changes
                // between the first read and registration on the worker.
                258 => return registered,
                _ => {
                    self.signal = None;
                }
            }
        }
        if let Some(retry) = self.retry
            && retry > now
        {
            ui.request_repaint_after(retry - now);
            return registered;
        }
        let (send, receive) = mpsc::channel();
        let target = self.path.clone();
        let waker = ui.waker();
        if crate::history_load::background(move || {
            let _ = send.send(Signal::open(&target));
            waker.wake();
        })
        .is_ok()
        {
            self.opening = Some(receive);
        } else {
            ui.request_repaint_after(interval);
        }
        false
    }

    fn poll_registration(&mut self, now: Instant) -> Option<bool> {
        let mut registered = false;
        if let Some(receiver) = &self.opening {
            match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                result => {
                    self.signal = result.ok().flatten();
                    self.opening = None;
                    self.retry = Some(now + Duration::from_secs(30));
                    registered = true;
                }
            }
        }
        Some(registered)
    }
}
