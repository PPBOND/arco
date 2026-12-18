//! One-time startup marks for `CPUI_TRACE`, timed from process creation so a launcher's clock is
//! not needed: entering `run`, handing over to the event loop, and the first frames that show
//! the app ready, sidebar rows and the agent list.
use crate::Conversation;
use std::sync::{
    OnceLock,
    atomic::{AtomicU8, Ordering},
};

static SEEN: AtomicU8 = AtomicU8::new(0);

pub(crate) fn enabled() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("CPUI_TRACE").is_some())
}

#[cfg(windows)]
fn since_process_ms() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime(u32, u32);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            process: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn GetSystemTimePreciseAsFileTime(now: *mut FileTime);
    }
    let value = |time: &FileTime| (u64::from(time.1) << 32) | u64::from(time.0);
    let [mut creation, mut exit, mut kernel, mut user, mut now] =
        std::array::from_fn::<FileTime, 5, _>(|_| FileTime::default());
    unsafe {
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return -1.;
        }
        GetSystemTimePreciseAsFileTime(&mut now);
    }
    value(&now).saturating_sub(value(&creation)) as f64 / 10_000.
}

#[cfg(not(windows))]
fn since_process_ms() -> f64 {
    -1.
}

pub(crate) fn process_mark(phase: &str) {
    if enabled() {
        eprintln!(
            "arco-native: startup phase={phase} since_process_ms={:.1}",
            since_process_ms()
        );
    }
}

/// A step on the way to the first rows and agents, such as a reply arriving or being applied.
pub(crate) fn step(what: std::fmt::Arguments<'_>) {
    if enabled() && SEEN.load(Ordering::Relaxed) != 7 {
        eprintln!(
            "arco-native: startup step={what} since_process_ms={:.1}",
            since_process_ms()
        );
    }
}

fn frame_mark(bit: u8, frame: &str) {
    if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        eprintln!(
            "arco-native: startup frame={frame} since_process_ms={:.1}",
            since_process_ms()
        );
    }
}

impl Conversation {
    /// Marks the first frames built with the app ready, sidebar rows and agents.
    pub(crate) fn trace_startup_frame(&self) {
        if !enabled() {
            return;
        }
        static CONTENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if self.timeline.oldest.is_some() && !CONTENT.swap(true, Ordering::Relaxed) {
            process_mark("first-conversation-frame");
        }
        if SEEN.load(Ordering::Relaxed) == 7 {
            return;
        }
        if self.product.ready {
            frame_mark(1, "ready");
        }
        if self.product.ready && !self.catalog.is_empty() {
            frame_mark(2, "rows");
        }
        if self.product.ready && !self.product.agents.is_empty() {
            frame_mark(4, "agents");
        }
    }
}
