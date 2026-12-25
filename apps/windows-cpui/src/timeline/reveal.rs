//! Lets a reply that arrives in large pieces flow in over a moment. Some agents send a few hundred
//! characters at once, which would add several lines in one frame. Text that arrives word by word
//! shows as it comes.
use super::{Item, ItemKind, Timeline};
use std::time::{Duration, Instant};

/// About two thirds of what has arrived shows in this time.
const PACE: Duration = Duration::from_millis(90);
/// The rest of a finished reply shows within this time, however long it is.
const REST: Duration = Duration::from_millis(60);
/// The time between two frames of it.
pub(crate) const STEP: Duration = Duration::from_millis(16);
/// So few characters show at once.
const SMALL: usize = 8;

#[derive(Default)]
pub(super) struct Reveal {
    id: String,
    /// What has arrived and does not show yet.
    text: String,
    at: Option<Instant>,
    /// The finished reply, which replaces the streamed one once all of its text shows.
    done: Option<Item>,
    due: Option<Instant>,
}

impl Timeline {
    /// Tests see each piece at once unless they ask for the pace.
    fn paced(&self) -> bool {
        #[cfg(test)]
        return self.paced;
        #[cfg(not(test))]
        true
    }

    /// Text that an item of the open conversation gains now.
    pub(crate) fn receive(&mut self, id: &str, delta: &str) {
        if !self.paced()
            || !self.streaming.contains_key(id)
            || self.final_messages.contains_key(id)
            || self.reveal.done.as_ref().is_some_and(|item| item.id == id)
        {
            self.delta(id, delta);
            return;
        }
        if self.reveal.id != id {
            self.settle();
            self.reveal.id = id.to_owned();
        }
        self.reveal.text.push_str(delta);
    }

    /// Shows the next part of what has arrived. Returns whether the next frame has more to do.
    pub(crate) fn reveal(&mut self, now: Instant) -> bool {
        let waiting = &mut self.reveal;
        if waiting.text.is_empty() {
            waiting.at = None;
            return false;
        }
        let since = waiting.at.replace(now).map_or(STEP, |at| now - at);
        let share = if waiting.done.is_some() {
            let due = waiting.due.get_or_insert(now + REST.saturating_sub(since));
            let left = due.saturating_duration_since(now);
            since.as_secs_f32() / (since + left).as_secs_f32()
        } else {
            share_after(since)
        };
        let cut = next_cut(&waiting.text, share);
        if cut == waiting.text.len() {
            self.settle();
            // A long reply is prepared by a worker, which the next frame starts.
            return self.has_pending_final();
        }
        let part: String = waiting.text.drain(..cut).collect();
        let id = std::mem::take(&mut waiting.id);
        self.delta(&id, &part);
        self.reveal.id = id;
        true
    }

    /// Shows all that has arrived.
    pub(crate) fn settle(&mut self) {
        let Reveal { id, text, done, .. } = std::mem::take(&mut self.reveal);
        if !text.is_empty() {
            self.delta(&id, &text);
        }
        if let Some(item) = done {
            self.set_live(item);
        }
    }

    /// The new state of an item, unless it only adds text to the end of the one flowing in. That
    /// text then flows in too, and the finished item follows it.
    pub(super) fn hold(&mut self, item: Item) -> Option<Item> {
        if self.reveal.id != item.id {
            return Some(item);
        }
        let ItemKind::AgentMessage { text, streaming } = &item.kind else {
            return Some(item);
        };
        let rest = self
            .actions
            .streaming_text(item.ordinal, &item.id)
            .and_then(|shown| text.strip_prefix(shown))
            .filter(|rest| !rest.is_empty() && rest.starts_with(self.reveal.text.as_str()));
        let Some(rest) = rest else {
            self.reveal = Reveal::default();
            return Some(item);
        };
        self.reveal.text = rest.to_owned();
        self.reveal.done = (!streaming).then_some(item);
        None
    }

    /// An item that is replaced whole no longer waits for its text.
    pub(super) fn forget(&mut self, id: &str) {
        if self.reveal.id == id {
            self.reveal = Reveal::default();
        }
    }
}

/// The part of a growing reply that shows after `since`.
fn share_after(since: Duration) -> f32 {
    1. - (-since.as_secs_f32() / PACE.as_secs_f32()).exp()
}

/// How many bytes are about this `share` of `text`. It cuts between words, so that a word at the end
/// of a line does not grow there and then jump to the next one.
fn next_cut(text: &str, share: f32) -> usize {
    let count = text.chars().count();
    if count <= SMALL {
        return text.len();
    }
    let wanted = (count as f32 * share).ceil().max(2.) as usize;
    let mut before = None;
    for (n, (at, next)) in text.char_indices().enumerate() {
        if n >= wanted && before.is_some_and(|before| !joined(before, next)) {
            return at;
        }
        before = Some(next);
    }
    text.len()
}

/// Whether two characters belong together: in a word, a mark such as `**` or one emoji.
fn joined(before: char, next: char) -> bool {
    // Chinese, Japanese and Korean lines break between any two characters.
    let word = |c: char| (c.is_alphanumeric() || c == '_') && c < '\u{2e80}';
    word(before) && word(next)
        || before == next && "*`_~#-=|".contains(before)
        || before == '\u{200d}'
        || matches!(next, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(text: &str, streaming: bool) -> Item {
        Item {
            id: "reply".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: text.into(),
                streaming,
            },
        }
    }
    fn paced() -> Timeline {
        let mut timeline = Timeline {
            paced: true,
            ..Default::default()
        };
        timeline.set_live(message("", true));
        timeline
    }
    fn shown(timeline: &Timeline) -> usize {
        timeline
            .actions
            .streaming_text(1, "reply")
            .map_or(0, |text| text.chars().count())
    }

    #[test]
    fn a_large_piece_flows_in_within_a_moment_and_a_small_one_shows_at_once() {
        let mut timeline = paced();
        let start = Instant::now();
        timeline.receive("reply", "短句");
        assert!(!timeline.reveal(start));
        assert_eq!(shown(&timeline), 2);

        let text = "一段较长的回复，".repeat(40);
        timeline.receive("reply", &text);
        let (mut last, mut frames) = (shown(&timeline), 0);
        while timeline.reveal(start + STEP * (frames + 1)) {
            frames += 1;
            let now = shown(&timeline);
            assert!(now > last, "frame {frames}");
            assert!(now - last < 80, "{} in one frame", now - last);
            last = now;
        }
        assert_eq!(shown(&timeline), 2 + 320);
        assert!((10..40).contains(&frames), "{frames} frames");
        // A window that did not draw for a while shows all of it.
        timeline.receive("reply", &text);
        timeline.reveal(start + Duration::from_secs(2));
        assert!(!timeline.reveal(start + Duration::from_secs(9)));
    }

    #[test]
    fn the_finished_reply_waits_for_its_text_and_a_different_one_does_not() {
        let mut timeline = paced();
        let start = Instant::now();
        let text = "The reply goes on for a while. ".repeat(8);
        timeline.receive("reply", &text);
        assert!(timeline.reveal(start));
        let last = format!("{text}It ends.");
        timeline.set_live(message(&last, false));
        assert!(timeline.has_stream("reply"));
        for n in 1..80 {
            if !timeline.reveal(start + STEP * n) {
                break;
            }
        }
        assert!(!timeline.has_stream("reply"));
        assert!(timeline.last_text().ends_with("It ends."));

        let mut timeline = paced();
        timeline.receive("reply", &text);
        assert!(timeline.reveal(start));
        timeline.set_live(message("Another reply", false));
        assert_eq!(timeline.last_text(), "Another reply");
        assert!(!timeline.reveal(start + STEP));
        assert_eq!(timeline.last_text(), "Another reply");
    }

    /// However much is left when the agent has written its last word, the reader sees all of it at
    /// once, and nothing else has to wake the window for the finished reply to take its place.
    #[test]
    fn a_finished_reply_of_any_length_is_complete_within_a_moment() {
        for count in [2, 40, 4_000] {
            let mut timeline = paced();
            let text = "一段较长的回复，".repeat(count);
            let start = Instant::now();
            timeline.receive("reply", &text);
            assert!(timeline.reveal(start));
            timeline.set_live(message(&text, false));
            let (mut now, mut last) = (start, shown(&timeline));
            loop {
                now += STEP;
                let more = timeline.reveal(now);
                if timeline.reveal.text.is_empty() {
                    // The worker for a long one starts with the next frame, so there has to be one.
                    assert_eq!(more, timeline.has_pending_final(), "{count}");
                    assert_eq!(timeline.has_pending_final(), text.len() >= 4096, "{count}");
                    break;
                }
                assert!(more && shown(&timeline) > last, "{count}");
                last = shown(&timeline);
            }
            assert!(now - start <= REST + STEP, "{count}: {:?}", now - start);
            let waker = cpui::Waker::new(|| {});
            while timeline.has_pending_final() {
                timeline.poll_final_messages(&waker);
                std::thread::yield_now();
            }
            assert!(!timeline.has_stream("reply"));
        }
    }

    #[test]
    fn an_answer_repeated_whole_flows_in_like_added_text() {
        let mut timeline = paced();
        let text = "The reply goes on for a while. ".repeat(8);
        timeline.set_live(message(&text, true));
        assert_eq!(shown(&timeline), 0);
        assert!(timeline.reveal(Instant::now()));
        assert!(shown(&timeline) > 0 && shown(&timeline) < text.len());
        timeline.set_live(message(&format!("{text}{text}"), true));
        timeline.settle();
        assert_eq!(shown(&timeline), 2 * text.len());
    }

    #[test]
    fn text_is_cut_between_words_marks_and_emoji() {
        let text = "international **bold** 👩‍💻👍🏽 中文字";
        for wanted in 1..200 {
            let cut = next_cut(text, share_after(Duration::from_millis(wanted)));
            let (before, next) = (&text[..cut], &text[cut..]);
            assert!(!before.ends_with("intern") && !before.ends_with("bol"));
            assert!(
                !(before.ends_with('*') && next.starts_with('*')),
                "{before}|{next}"
            );
            assert!(
                !next.starts_with(['\u{200d}', '\u{1f3fd}']),
                "{before}|{next}"
            );
            assert!(!before.ends_with('\u{200d}'), "{before}|{next}");
        }
    }
}
