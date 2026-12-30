//! Lets a reply that arrives in large pieces flow in over a moment. Some agents send a few hundred
//! characters at once, which would add several lines in one frame. Text that arrives word by word
//! shows as it comes.
use super::{Item, ItemKind, Stream, Timeline};
use std::time::{Duration, Instant};

/// About two thirds of what has arrived shows in this time.
const PACE: Duration = Duration::from_millis(90);
/// The rest of a finished reply shows within this time, however long it is.
const REST: Duration = Duration::from_millis(60);
/// The time between two frames of it.
pub(crate) const STEP: Duration = Duration::from_millis(16);
/// So few characters show at once.
const SMALL: usize = 8;
/// Match the unfinished line limit in StreamRows::push_line.
const CATCH_UP_BYTES: usize = 4096;

#[derive(Default)]
pub(super) struct Reveal {
    id: String,
    /// What has arrived. Its first `shown` bytes show already. They stay until they are half of it,
    /// so that a long rest does not move with every frame.
    text: String,
    shown: usize,
    /// Bytes from a cached session still ahead of any live text.
    cached: usize,
    frame: Option<Duration>,
    /// Only live characters follow the typing pace.
    left: usize,
    at: Option<Instant>,
    /// The finished reply, which replaces the streamed one once all of its text shows.
    done: Option<Item>,
    due: Option<Instant>,
    #[cfg(test)]
    scanned: usize,
    #[cfg(test)]
    moved: usize,
}

impl Reveal {
    /// Finishing or replacing the text does not start a new layout frame.
    fn take_pending(&mut self) -> Self {
        let pending = std::mem::take(self);
        self.frame = pending.frame;
        pending
    }

    fn waiting(&self) -> &str {
        &self.text[self.shown..]
    }

    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.left += text.chars().count();
    }

    /// Keep the switch frame's share near STEP / PACE, then use the full byte budget.
    fn cached_cut(&mut self, now: Instant) -> usize {
        let text = &self.waiting()[..self.cached];
        let limit = if self.at.is_none() {
            (text.len() / 6).min(CATCH_UP_BYTES / 4)
        } else {
            CATCH_UP_BYTES
        };
        let end = text.floor_char_boundary(text.len().min(limit));
        let mut cut = 0;
        // Prefer whole lines to avoid parsing previews, but also bound dense blocks of short lines.
        for line in text[..end].split_inclusive('\n').take(512) {
            if cut != 0 && end < text.len() && !line.ends_with('\n') {
                break;
            }
            cut += line.len();
        }
        self.cached -= cut;
        self.at = (self.cached != 0).then_some(now);
        cut
    }

    fn live_cut(&mut self, now: Instant) -> (usize, usize) {
        if self.done.is_some() && self.waiting().len() >= CATCH_UP_BYTES {
            return (self.waiting().len(), self.left);
        }
        let since = self.at.replace(now).map_or(STEP, |at| now - at);
        let share = if self.done.is_some() {
            let due = self.due.get_or_insert(now + REST.saturating_sub(since));
            let left = due.saturating_duration_since(now);
            since.as_secs_f32() / (since + left).as_secs_f32()
        } else {
            share_after(since)
        };
        next_cut(self.waiting(), self.left, share)
    }

    /// Drops what shows. Each move is no longer than what it drops, so all of them together are no
    /// longer than the reply.
    fn compact(&mut self) {
        if self.shown * 2 >= self.text.len() {
            #[cfg(test)]
            {
                self.moved += self.text.len() - self.shown;
            }
            self.text.drain(..self.shown);
            self.shown = 0;
        }
    }
}

impl Stream {
    /// A line can reparse the open paragraph or continue a table, list or highlighted fence.
    fn simple_tail(&self, text: &str) -> bool {
        if self.fence.is_some()
            || self.table.is_some()
            || self.container.is_some()
            || self.buffer.len() >= CATCH_UP_BYTES
        {
            return false;
        }
        [self.buffer.as_str(), &self.tail_raw, text]
            .into_iter()
            .flat_map(str::lines)
            .enumerate()
            .all(|(index, line)| {
                index < 256
                    && line.len() <= CATCH_UP_BYTES
                    && !crate::document::container_prefix(line)
                    && !line.contains(['`', '~', '|', '*', '_', '[', '<', '$'])
            })
    }
}

impl Timeline {
    /// An agent can send the entire first packet as an item rather than a delta.
    pub(super) fn pace_first(&mut self, item: &mut Item) -> bool {
        let ItemKind::AgentMessage {
            text,
            streaming: true,
        } = &mut item.kind
        else {
            return false;
        };
        if !self.paced()
            || text.len() < CATCH_UP_BYTES
            || self.ids.contains_key(&item.id)
            || self.final_messages.contains_key(&item.id)
        {
            return false;
        }
        self.settle();
        let text = std::mem::take(text);
        self.reveal = Reveal {
            id: item.id.clone(),
            left: text.chars().count(),
            text,
            frame: self.reveal.frame,
            ..Default::default()
        };
        true
    }

    /// Tests see each piece at once unless they ask for the pace.
    fn paced(&self) -> bool {
        #[cfg(test)]
        return self.paced;
        #[cfg(not(test))]
        true
    }

    /// Cached sessions were settled on departure. Only the last, still streaming item can grow.
    pub(crate) fn catch_up(&mut self, id: String, text: String) {
        if text.len() < CATCH_UP_BYTES || !self.paced() || self.streaming[&id].simple_tail(&text) {
            self.delta(&id, &text);
            return;
        }
        self.reveal = Reveal {
            id,
            cached: text.len(),
            text,
            frame: self.reveal.frame,
            ..Default::default()
        };
    }

    /// Text that an item of the open conversation gains now.
    pub(crate) fn receive(&mut self, id: &str, delta: &str) {
        if !self.paced() || !self.streaming.contains_key(id) || self.final_messages.contains_key(id)
        {
            self.delta(id, delta);
            return;
        }
        if self.reveal.id != id {
            self.settle();
            self.reveal.id = id.to_owned();
        } else if let Some(Item {
            kind: ItemKind::AgentMessage { text, .. },
            ..
        }) = &mut self.reveal.done
        {
            // A late delta belongs after the waiting text and must survive its final replacement.
            text.push_str(delta);
        }
        self.reveal.push(delta);
    }

    pub(crate) fn reveal_frame(&mut self, frame: Duration) -> bool {
        // CPUI resets repaint requests on each layout pass, even the one after settling.
        if self.reveal.frame == Some(frame) {
            return !self.reveal.text.is_empty() || self.has_pending_final();
        }
        if self.reveal.text.is_empty() {
            return false;
        }
        self.reveal.frame = Some(frame);
        self.reveal(Instant::now())
    }

    /// Shows the next part of what has arrived. Returns whether the next frame has more to do.
    pub(crate) fn reveal(&mut self, now: Instant) -> bool {
        let waiting = &mut self.reveal;
        if waiting.text.is_empty() {
            waiting.at = None;
            return false;
        }
        let (cut, chars) = if waiting.cached != 0 {
            (waiting.cached_cut(now), 0)
        } else {
            waiting.live_cut(now)
        };
        if cut == waiting.waiting().len() {
            self.settle();
            // A long reply is prepared by a worker, which the next frame starts.
            return self.has_pending_final();
        }
        let part = waiting.shown..waiting.shown + cut;
        waiting.shown = part.end;
        waiting.left -= chars;
        #[cfg(test)]
        {
            waiting.scanned += chars + 1;
        }
        // Lent out rather than copied: a delta does not touch what waits.
        let id = std::mem::take(&mut waiting.id);
        let text = std::mem::take(&mut waiting.text);
        self.delta(&id, &text[part]);
        self.reveal.id = id;
        self.reveal.text = text;
        self.reveal.compact();
        true
    }

    /// Shows all that has arrived.
    pub(crate) fn settle(&mut self) {
        let waiting = self.reveal.take_pending();
        // The authoritative final already owns the suffix, including late deltas.
        // Let its background parser handle a large backlog once.
        if !waiting.text.is_empty()
            && (waiting.done.is_none() || waiting.waiting().len() < CATCH_UP_BYTES)
        {
            self.delta(&waiting.id, waiting.waiting());
        }
        if let Some(item) = waiting.done {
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
            self.reveal.take_pending();
            return Some(item);
        };
        // Let the final-message worker prepare the authoritative snapshot just once.
        if !streaming && self.reveal.cached != 0 {
            self.reveal.take_pending();
            return Some(item);
        }
        let rest = self
            .actions
            .streaming_text(item.ordinal, &item.id)
            .filter(|_| {
                self.projection
                    .same_turn(item.ordinal, item.turn_id.as_deref())
            })
            .and_then(|shown| text.strip_prefix(shown))
            .filter(|rest| !rest.is_empty() && rest.starts_with(self.reveal.waiting()));
        let Some(rest) = rest else {
            self.reveal.take_pending();
            return Some(item);
        };
        let known = self.reveal.waiting().len();
        self.reveal.push(&rest[known..]);
        self.reveal.done = (!streaming).then_some(item);
        None
    }

    /// An item that is replaced whole no longer waits for its text.
    pub(super) fn forget(&mut self, id: &str) {
        if self.reveal.id == id {
            self.reveal.take_pending();
        }
    }
}

/// The part of a growing reply that shows after `since`.
fn share_after(since: Duration) -> f32 {
    1. - (-since.as_secs_f32() / PACE.as_secs_f32()).exp()
}

/// How many bytes and characters are about this `share` of `text`, which has `count` characters. It
/// cuts between words, so that a word at the end of a line does not grow there and then jump to the
/// next one.
fn next_cut(text: &str, count: usize, share: f32) -> (usize, usize) {
    if count <= SMALL {
        return (text.len(), count);
    }
    let wanted = (count as f32 * share).ceil().max(2.) as usize;
    let mut before = None;
    let mut lines = 0;
    for (n, (at, next)) in text.char_indices().enumerate() {
        // A delayed frame or a single large agent packet must not turn into
        // an unbounded number of Markdown rows in one layout pass.
        if (n >= wanted || at >= CATCH_UP_BYTES || lines >= 128)
            && before.is_some_and(|prev: char| {
                !joined(prev, next)
                    || at >= CATCH_UP_BYTES
                        && prev.is_ascii_alphanumeric()
                        && next.is_ascii_alphanumeric()
            })
        {
            return (at, n);
        }
        lines += usize::from(next == '\n');
        before = Some(next);
    }
    (text.len(), count)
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
    fn a_large_first_item_uses_the_same_bounded_path_as_a_delta() {
        let mut t = Timeline {
            paced: true,
            ..Default::default()
        };
        let body = format!("```cpp\n{}```\n", "if(x){y++;}\n".repeat(3000));
        let first = message(&body, true);
        let ItemKind::AgentMessage { text, .. } = &first.kind else {
            unreachable!()
        };
        let allocation = text.as_ptr();
        t.set_live(first);
        assert_eq!(t.reveal.text.as_ptr(), allocation);
        assert_eq!(shown(&t), 0);
        let now = Instant::now();
        assert!(t.reveal(now));
        let prefix = t.actions.streaming_text(1, "reply").unwrap();
        assert!(prefix.lines().count() <= 128 && prefix.len() <= CATCH_UP_BYTES);
        assert!(body.starts_with(prefix) && !prefix.is_empty());
        t.set_live(message(&body, true));
        t.receive("reply", "追加");
        for i in 1..150 {
            if !t.reveal(now + STEP * i) {
                break;
            }
        }
        assert_eq!(
            t.actions.streaming_text(1, "reply"),
            Some(format!("{body}追加").as_str())
        );
        assert!(t.reveal.waiting().is_empty());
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
    #[ignore = "compare the first frame of a dense Markdown burst"]
    fn perf_dense_burst() {
        let text = "**line**\n\n".repeat(4096);
        let mut wanted = (text.len() as f32 * share_after(STEP)).ceil() as usize;
        while joined(
            text.as_bytes()[wanted - 1] as char,
            text.as_bytes()[wanted] as char,
        ) {
            wanted += 1;
        }
        for round in 0..7 {
            for bounded in [round % 2 == 0, round % 2 != 0] {
                let mut t = paced();
                t.receive("reply", &text);
                let start = Instant::now();
                if bounded {
                    t.reveal(start);
                } else {
                    // Same first-frame share without the row and byte limits.
                    t.delta("reply", &text[..wanted]);
                }
                let elapsed = start.elapsed();
                let shown = t.actions.streaming_text(1, "reply").unwrap();
                assert!(text.starts_with(shown) && !shown.is_empty());
                if round != 0 {
                    eprintln!(
                        "burst bounded={bounded} shown={} first_us={}",
                        shown.len(),
                        elapsed.as_micros()
                    );
                }
            }
        }
    }

    #[test]
    fn a_dense_burst_is_bounded_and_the_worker_keeps_late_text() {
        let mut timeline = paced();
        let text = "**中文**\n\n".repeat(4000);
        let start = Instant::now();
        timeline.receive("reply", &text);
        assert!(timeline.reveal(start));
        let prefix = timeline
            .actions
            .streaming_text(1, "reply")
            .unwrap()
            .to_owned();
        assert!(prefix.lines().count() <= 128 && prefix.len() <= CATCH_UP_BYTES);
        timeline.set_live(message(&text, false));
        timeline.receive("reply", "late");
        assert!(timeline.reveal(start + STEP));
        assert_eq!(
            timeline.actions.streaming_text(1, "reply"),
            Some(prefix.as_str())
        );
        assert_eq!(
            *timeline.final_messages["reply"].item,
            message(&format!("{text}late"), false)
        );
        let waker = cpui::Waker::new(|| {});
        let deadline = Instant::now() + Duration::from_secs(10);
        while timeline.has_pending_final() {
            assert!(Instant::now() < deadline);
            timeline.poll_final_messages(&waker);
            std::thread::yield_now();
        }
        assert_eq!(timeline.last_text(), "late");
    }

    /// Counting and moving all that waits in every frame would read a long burst about six times.
    #[test]
    fn a_long_burst_is_read_and_moved_at_most_once() {
        let mut timeline = paced();
        let mut text = "字a👍🏽 word ".repeat(4_000);
        let start = Instant::now();
        timeline.receive("reply", &text);
        let (mut frames, mut scanned, mut moved, mut whole) = (0, 0, 0, 0);
        loop {
            frames += 1;
            whole += timeline.reveal.waiting().len();
            let more = timeline.reveal(start + STEP * frames);
            let waiting = &timeline.reveal;
            if waiting.text.is_empty() {
                break;
            }
            assert!(more && frames < 400);
            assert_eq!(waiting.left, waiting.waiting().chars().count());
            // What shows already never outgrows what waits, however long the reply goes on.
            assert!(waiting.shown * 2 < waiting.text.len());
            (scanned, moved) = (waiting.scanned, waiting.moved);
            // More of the reply arrives in the meantime.
            if frames <= 40 {
                let more = "更多 text 👩‍💻 ";
                timeline.receive("reply", more);
                text.push_str(more);
            }
        }
        assert_eq!(
            timeline.actions.streaming_text(1, "reply"),
            Some(text.as_str())
        );
        assert!(scanned <= text.chars().count() + frames as usize);
        assert!(moved <= text.len(), "{moved} of {}", text.len());
        assert!(whole > 4 * text.len(), "{whole} of {}", text.len());
    }

    #[test]
    fn a_frame_advances_live_text_only_once_even_when_more_arrives() {
        let mut timeline = paced();
        assert!(!timeline.reveal_frame(STEP));
        timeline.receive("reply", "短句");
        assert!(!timeline.reveal_frame(STEP));
        timeline.receive("reply", &"字".repeat(200));
        assert!(timeline.reveal_frame(STEP));
        assert_eq!(shown(&timeline), 2);
        assert!(timeline.reveal_frame(2 * STEP));
        let before = shown(&timeline);
        assert!((3..202).contains(&before));
        timeline.receive("reply", "追加");
        assert!(timeline.reveal_frame(2 * STEP));
        assert_eq!(shown(&timeline), before);
        timeline.reveal_frame(3 * STEP);
        assert!(shown(&timeline) > before);
    }

    #[test]
    fn a_second_layout_pass_still_wakes_the_final_worker() {
        let mut timeline = paced();
        // One unbroken word settles in a single cut.
        let text = "x".repeat(4096);
        timeline.receive("reply", &text);
        timeline.set_live(message(&text, false));
        assert!(timeline.reveal_frame(STEP));
        assert!(timeline.reveal.text.is_empty() && timeline.has_pending_final());
        assert!(timeline.reveal_frame(STEP));
        assert!(!timeline.reveal_frame(2 * STEP));
    }

    #[test]
    fn a_second_layout_pass_cannot_consume_the_next_cached_chunk() {
        let mut timeline = paced();
        timeline.catch_up("reply".into(), "| 行 | 值 |\n".repeat(800));
        assert!(timeline.reveal_frame(STEP));
        let remaining = timeline.reveal.cached;
        assert!(timeline.reveal_frame(STEP));
        assert_eq!(timeline.reveal.cached, remaining);
        assert!(timeline.reveal_frame(2 * STEP));
        assert!(timeline.reveal.cached < remaining);
    }

    #[test]
    fn cached_markdown_and_long_lines_are_bounded_before_live_text_flows_in() {
        for text in [
            format!(
                "| A | B |\n|---|---|\n{}\nlast",
                "| 进度 | **done** |\n".repeat(240)
            ),
            "👩‍💻中文".repeat(700),
        ] {
            let mut timeline = paced();
            let expected = text.clone();
            let stored = text.as_ptr();
            timeline.catch_up("reply".into(), text);
            assert_eq!(timeline.reveal.text.as_ptr(), stored);
            assert_eq!(shown(&timeline), 0);
            let live = " 中文 live".repeat(64);
            timeline.receive("reply", &live);
            let mut now = Instant::now();
            for frame in 0..8 {
                let before = timeline.reveal.cached;
                assert!(timeline.reveal(now));
                let added = before - timeline.reveal.cached;
                assert!(added > 0 && added <= if frame == 0 { 2048 } else { 4096 });
                now += STEP;
                if timeline.reveal.cached == 0 {
                    break;
                }
            }
            assert_eq!(
                timeline.actions.streaming_text(1, "reply"),
                Some(expected.as_str())
            );
            assert_eq!(timeline.reveal.waiting(), live);
            assert!(timeline.reveal(now));
            assert!(timeline.reveal.waiting().len() < live.len());
            timeline.settle();
            assert_eq!(
                timeline.actions.streaming_text(1, "reply").unwrap(),
                format!("{expected}{live}")
            );
        }
    }

    #[test]
    fn a_final_snapshot_supersedes_unparsed_cached_text() {
        let mut timeline = paced();
        let fence = "```text\n";
        timeline.delta("reply", fence);
        let text = "This looks like plain text.\n".repeat(180);
        let finished = format!("{fence}{text}```");
        timeline.catch_up("reply".into(), text);
        assert!(timeline.reveal(Instant::now()));
        timeline.set_live(message(&finished, false));
        assert!(timeline.has_pending_final());
        assert!(timeline.reveal.text.is_empty());
        timeline.set(message("replacement", false));
        assert!(!timeline.has_pending_final());
        assert_eq!(timeline.last_text(), "replacement");
    }

    #[test]
    fn late_deltas_follow_the_waiting_final_text_and_survive_settling() {
        let mut timeline = paced();
        timeline.receive("reply", "first");
        timeline.set_live(message("first and last", false));
        timeline.receive("reply", " 中文");
        timeline.receive("reply", "!");
        assert_eq!(shown(&timeline), 0);
        timeline.settle();
        assert!(!timeline.has_stream("reply"));
        assert_eq!(timeline.last_text(), "first and last 中文!");
    }

    #[test]
    fn a_growing_snapshot_in_a_new_turn_replaces_waiting_text() {
        let mut timeline = paced();
        timeline.receive("reply", "first");
        let mut next = message("first and more", true);
        next.turn_id = Some("next".into());
        timeline.set_live(next);
        timeline.settle();
        assert!(timeline.projection.same_turn(1, Some("next")));
        assert_eq!(timeline.last_text(), "first and more");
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
            let share = share_after(Duration::from_millis(wanted));
            let (cut, chars) = next_cut(text, text.chars().count(), share);
            assert_eq!(text[..cut].chars().count(), chars);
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
