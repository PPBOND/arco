//! One-time startup marks for `CPUI_TRACE`, timed from process creation so a launcher's clock is
//! not needed: entering `run`, handing over to the event loop, and the first frames that show
//! the app ready, sidebar rows and the agent list.
use crate::Conversation;
use std::sync::{
    OnceLock,
    atomic::{AtomicU8, Ordering},
};

const READY: u8 = 1;
const ROWS: u8 = 2;
const AGENTS: u8 = 4;
const CONTENT: u8 = 8;
const STEPS_DONE: u8 = 16;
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

/// A step on the way to the first catalogue and agents, such as a reply arriving or being applied.
pub(crate) fn step(what: std::fmt::Arguments<'_>) {
    if enabled() && SEEN.load(Ordering::Relaxed) & STEPS_DONE == 0 {
        eprintln!(
            "arco-native: startup step={what} since_process_ms={:.1}",
            since_process_ms()
        );
    }
}

impl Conversation {
    fn startup_marks(&self) -> u8 {
        let mut marks = 0;
        if self.timeline.oldest.is_some() {
            marks |= CONTENT;
        }
        if self.product.ready {
            marks |= READY;
            if !self.catalog.is_empty() {
                marks |= ROWS;
            }
            if !self.product.agents.is_empty() {
                marks |= AGENTS;
            }
            // A core with no agents can finish startup without ever showing an agent row.
            if (marks & ROWS != 0 || self.product.catalogue.loaded)
                && (marks & AGENTS != 0 || self.product.pending.is_empty())
            {
                marks |= STEPS_DONE;
            }
        }
        marks
    }

    /// Marks the first frames built with the app ready, sidebar rows and agents.
    pub(crate) fn trace_startup_frame(&self) {
        if !enabled() {
            return;
        }
        let marks = self.startup_marks();
        if marks & !SEEN.load(Ordering::Relaxed) == 0 {
            return;
        }
        let first = marks & !SEEN.fetch_or(marks, Ordering::Relaxed);
        if first & CONTENT != 0 {
            process_mark("first-conversation-frame");
        }
        for (bit, frame) in [(READY, "ready"), (ROWS, "rows"), (AGENTS, "agents")] {
            if first & bit != 0 {
                eprintln!(
                    "arco-native: startup frame={frame} since_process_ms={:.1}",
                    since_process_ms()
                );
            }
        }
    }
}

#[test]
fn empty_startup_lists_end_steps_without_marking_rows_or_agents() {
    let mut app = Conversation::default();
    app.product.ready = true;
    assert_eq!(app.startup_marks() & STEPS_DONE, 0);
    app.fetch("agents.list", serde_json::json!({}), "agents");
    app.update_model(crate::Update::More(Vec::new(), None, true));
    assert_eq!(app.startup_marks() & STEPS_DONE, 0);
    app.receive_reply(app.product.next, serde_json::json!({"agents":[]}));
    let seen = app.startup_marks();
    assert_eq!(seen, READY | STEPS_DONE);
    let mut fixture = crate::render_tests::conversation_fixture();
    app.upsert(std::mem::take(&mut fixture.catalog));
    assert_eq!(app.startup_marks() & !seen, ROWS);
}
