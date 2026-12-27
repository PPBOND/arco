use crate::{
    Conversation,
    application::Pending,
    assets,
    voice_audio::{Segmenter, wav},
};
use cpui::{Key, KeyCode, Shortcut, Ui};
use serde_json::{Value, json};
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    generation: u64,
    thread: String,
    agent: String,
    cwd: String,
}
#[path = "voice/capture.rs"]
mod capture;
enum Stage {
    Transcribe,
    Cleanup(String),
}
trait Capture {
    fn cancel(&self);
    fn stop(&self);
    fn is_finished(&self) -> bool;
}
impl Capture for cpui::audio::Recorder {
    fn cancel(&self) {
        cpui::audio::Recorder::cancel(self);
    }
    fn stop(&self) {
        cpui::audio::Recorder::stop(self);
    }
    fn is_finished(&self) -> bool {
        cpui::audio::Recorder::is_finished(self)
    }
}
struct Session {
    epoch: u64,
    operation: u64,
    target: Target,
    recorder: Option<Box<dyn Capture>>,
    audio: capture::Inbox,
    stopping: bool,
    stage: Option<Stage>,
    insert: Option<String>,
    inserted: bool,
    had_error: bool,
    caret: Option<Range<usize>>,
}
#[derive(Default)]
pub(crate) struct Voice {
    epoch: u64,
    session: Option<Session>,
    retired: Vec<Box<dyn Capture>>,
    hold: Option<(Instant, bool)>,
    pointer_held: bool,
}

fn insertion(draft: &str, range: Range<usize>, text: &str) -> (Range<usize>, String) {
    let floor = |mut at: usize| {
        at = at.min(draft.len());
        while !draft.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let start = floor(range.start);
    let end = floor(range.end).max(start);
    let before = draft[..start].chars().next_back();
    let after = draft[end..].chars().next();
    let mut text = text.trim().to_owned();
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || ".,!?;:".contains(c))
        && text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        text.insert(0, ' ');
    }
    if text
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && after.is_some_and(|c| c.is_ascii_alphanumeric())
    {
        text.push(' ');
    }
    (start..end, text)
}

impl Voice {
    pub(crate) fn in_use(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn cancel(&mut self) {
        self.epoch += 1;
        self.hold = None;
        self.pointer_held = false;
        if let Some(mut s) = self.session.take()
            && let Some(r) = s.recorder.take()
        {
            self.retired.push(r);
        }
        for recorder in &self.retired {
            recorder.cancel();
        }
    }

    /// Starts to count at `first`, so that no answer for another conversation fits.
    pub(crate) fn count_from(&mut self, first: u64) {
        self.epoch = first;
    }

    /// Takes over the recorders of a conversation that closes. One that is dropped before its
    /// device has stopped holds up the window until then.
    pub(crate) fn take_over(&mut self, closed: &mut Self) {
        self.retired.append(&mut closed.retired);
    }

    fn reap_recorders(&mut self) {
        self.retired.retain(|recorder| !recorder.is_finished());
    }

    /// Lets go of the recorders that have stopped, and looks for the others again soon.
    pub(crate) fn reap(&mut self, ui: &mut Ui<'_>) {
        self.reap_recorders();
        if !self.retired.is_empty() {
            ui.request_repaint_after(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
#[path = "voice_shutdown_tests.rs"]
pub(crate) mod shutdown_tests;

#[path = "voice/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "voice/recording.rs"]
mod recording;
