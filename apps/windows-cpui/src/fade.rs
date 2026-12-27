//! The little motion the conversation allows itself while the app theme keeps the toolkit's own
//! off: hover reveals and rows that just arrived. None of it runs on a
//! session switch or a history page, and none of it delays content.

use cpui::{Motion, Ui};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The original's `transition-opacity` and the arrival fade.
pub(crate) const SECONDS: f32 = 0.12;

/// Eases toward 1 while `on` and back to 0 over 120 ms, per `key` within the parent. It starts
/// where it is first asked, so a row scrolled into view shows at once.
pub(crate) fn toward(ui: &mut Ui<'_>, key: impl std::hash::Hash, on: bool) -> f32 {
    let mut theme = ui.theme();
    theme.motion = SECONDS;
    ui.with_theme(theme, |ui| {
        ui.animate_with(
            key,
            if on { 1. } else { 0. },
            Motion::new(SECONDS).ease_out(),
        )
    })
}

/// Items that arrived live, by ordinal, fading in over 120 ms. Only live events add to it, and
/// a session switch clears it, so history and restored sessions never fade.
#[derive(Default)]
pub(crate) struct Arrivals {
    by_time: VecDeque<(u64, Instant)>,
    last_late: Option<Instant>,
}

impl Arrivals {
    pub(crate) fn add(&mut self, ordinal: u64) {
        self.add_at(ordinal, Instant::now());
    }

    fn add_at(&mut self, ordinal: u64, now: Instant) {
        let expired = |at| now.duration_since(at).as_secs_f32() >= SECONDS;
        while self.by_time.front().is_some_and(|&(_, at)| expired(at)) {
            self.by_time.pop_front();
        }
        // The core appends in ordinal order. A late item rules out binary search until it expires.
        self.last_late.take_if(|at| expired(*at));
        let late = self.by_time.back().is_some_and(|item| ordinal <= item.0);
        if (late || self.last_late.is_some()) && self.index(ordinal).is_some() {
            return;
        }
        if late {
            self.last_late = Some(now);
        }
        self.by_time.push_back((ordinal, now));
    }

    fn index(&self, ordinal: u64) -> Option<usize> {
        if self.last_late.is_some() {
            return self.by_time.iter().position(|&(known, _)| known == ordinal);
        }
        self.by_time
            .binary_search_by_key(&ordinal, |&(known, _)| known)
            .ok()
    }

    /// Shows `ordinal` at full opacity at once, as when it replaces what was already shown.
    pub(crate) fn settle(&mut self, ordinal: u64) {
        if let Some(index) = self.index(ordinal) {
            self.by_time.remove(index);
        }
    }

    #[cfg(test)]
    pub(crate) fn fading(&self, ordinal: u64) -> bool {
        self.index(ordinal).is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.by_time.clear();
        self.last_late = None;
    }

    /// The opacity of `ordinal`'s rows now, asking for the next frame while they fade.
    pub(crate) fn opacity(&self, ui: &mut Ui<'_>, ordinal: u64) -> f32 {
        let Some(index) = self.index(ordinal) else {
            return 1.;
        };
        let progress = self.by_time[index].1.elapsed().as_secs_f32() / SECONDS;
        if progress >= 1. {
            return 1.;
        }
        ui.request_repaint_after(Duration::from_millis(16));
        1. - (1. - progress) * (1. - progress)
    }
}

#[test]
fn arrivals_expire_in_time_order_without_restarting_or_losing_other_fades() {
    let start = Instant::now();
    let mut arrivals = Arrivals::default();
    for ordinal in 1..=64 {
        arrivals.add_at(ordinal, start);
    }
    arrivals.settle(32);
    assert!(!arrivals.fading(32));
    assert!(arrivals.fading(31) && arrivals.fading(33));
    let later = start + Duration::from_millis(60);
    arrivals.add_at(63, later);
    arrivals.add_at(32, later);
    arrivals.add_at(64, later);
    arrivals.add_at(65, start + Duration::from_millis(120));
    assert!(!arrivals.fading(63) && !arrivals.fading(64));
    assert!(arrivals.fading(32) && arrivals.fading(65));
    arrivals.add_at(66, start + Duration::from_millis(180));
    assert!(arrivals.last_late.is_none());
    assert!(!arrivals.fading(32) && arrivals.fading(65));
    arrivals.clear();
    assert!(!arrivals.fading(65) && !arrivals.fading(66));
}
