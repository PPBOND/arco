//! The little motion the conversation allows itself while the app theme keeps the toolkit's own
//! off: hover reveals, the streaming caret, and rows that just arrived. None of it runs on a
//! session switch or a history page, and none of it delays content.

use cpui::{Motion, Ui};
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

/// Whether the streaming caret shows now, as the original's `steps(1)` blink: on for the first
/// half of each second. The frame wakes only at the next change.
pub(crate) fn caret(ui: &mut Ui<'_>) -> bool {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let (shown, wait) = caret_phase(START.get_or_init(Instant::now).elapsed());
    ui.request_repaint_after(wait);
    shown
}

fn caret_phase(elapsed: Duration) -> (bool, Duration) {
    let millis = (elapsed.as_millis() % 1000) as u64;
    (millis < 500, Duration::from_millis(500 - millis % 500))
}

/// Items that arrived live, by ordinal, fading in over 120 ms. Only live events add to it, and
/// a session switch clears it, so history and restored sessions never fade.
#[derive(Default)]
pub(crate) struct Arrivals(Vec<(u64, Instant)>);

impl Arrivals {
    pub(crate) fn add(&mut self, ordinal: u64) {
        let now = Instant::now();
        self.0
            .retain(|(_, at)| now.duration_since(*at).as_secs_f32() < SECONDS);
        if !self.0.iter().any(|(known, _)| *known == ordinal) {
            self.0.push((ordinal, now));
        }
    }

    /// Shows `ordinal` at full opacity at once, as when it replaces what was already shown.
    pub(crate) fn settle(&mut self, ordinal: u64) {
        self.0.retain(|(known, _)| *known != ordinal);
    }

    #[cfg(test)]
    pub(crate) fn fading(&self, ordinal: u64) -> bool {
        self.0.iter().any(|(known, _)| *known == ordinal)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// The opacity of `ordinal`'s rows now, asking for the next frame while they fade.
    pub(crate) fn opacity(&self, ui: &mut Ui<'_>, ordinal: u64) -> f32 {
        let Some((_, at)) = self.0.iter().find(|(known, _)| *known == ordinal) else {
            return 1.;
        };
        let progress = at.elapsed().as_secs_f32() / SECONDS;
        if progress >= 1. {
            return 1.;
        }
        ui.request_repaint_after(Duration::from_millis(16));
        1. - (1. - progress) * (1. - progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_blinks_each_half_second_and_wakes_only_at_the_change() {
        assert_eq!(
            caret_phase(Duration::ZERO),
            (true, Duration::from_millis(500))
        );
        assert_eq!(
            caret_phase(Duration::from_millis(1_499)),
            (true, Duration::from_millis(1))
        );
        assert_eq!(
            caret_phase(Duration::from_millis(1_500)),
            (false, Duration::from_millis(500))
        );
    }
}
