//! In-thread navigation. Only compact occurrence boundaries survive an RPC reply.
use crate::Conversation;
use serde_json::{Value, json};

/// Exclusive cumulative end of a message in the flat occurrence sequence.
struct MessageRange {
    end: usize,
    ordinal: Option<u64>,
}

#[derive(Default)]
pub(crate) struct FindResults {
    messages: Vec<MessageRange>,
    current: usize,
    /// The query and occurrence for a reveal whose message has not loaded yet.
    pending_part: Option<(String, usize)>,
}

impl FindResults {
    pub(crate) fn from_reply(reply: &Value) -> Self {
        let Some(matches) = reply["matches"].as_array() else {
            return Self::default();
        };
        let mut end = 0usize;
        let messages = matches
            .iter()
            .map(|found| {
                // Older replies omit the count for a single match.
                let count = found["count"].as_u64().unwrap_or(1).max(1);
                end = end.saturating_add(count as usize);
                MessageRange {
                    end,
                    ordinal: found["ordinal"].as_u64(),
                }
            })
            .collect();
        Self {
            messages,
            current: 0,
            pending_part: None,
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.messages.last().map_or(0, |message| message.end)
    }

    pub(crate) fn position(&self) -> usize {
        if self.messages.is_empty() {
            0
        } else {
            self.current + 1
        }
    }

    fn step(&mut self, forward: bool) -> bool {
        let total = self.total();
        if total == 0 {
            return false;
        }
        self.current = if forward {
            (self.current + 1) % total
        } else if self.current == 0 {
            total - 1
        } else {
            self.current - 1
        };
        true
    }

    fn target(&self) -> Option<(u64, usize)> {
        let index = self
            .messages
            .partition_point(|message| message.end <= self.current);
        let ordinal = self.messages.get(index)?.ordinal?;
        let start = if index == 0 {
            0
        } else {
            self.messages[index - 1].end
        };
        Some((ordinal, self.current - start))
    }
}

impl Conversation {
    pub(crate) fn cancel_find_reveal(&mut self) {
        self.product.finder.results.pending_part = None;
        if self.search_jump.take().is_some() {
            self.supersede_fetch("search-item");
        }
        if self.find_reveal.take().is_some() {
            self.restore = None;
        }
    }
    pub(crate) fn close_find(&mut self) {
        self.product.finder.open = false;
        self.cancel_find_reveal();
        *self.product.revisions.entry("find").or_default() += 1;
    }
    pub(crate) fn submit_find(&mut self) {
        self.cancel_find_reveal();
        self.product.finder.results = FindResults::default();
        self.fetch(
            "threads.find",
            json!({"threadId":self.selected,"query":self.product.finder.query}),
            "find",
        );
    }
    /// Drops the results of an older query and any reply still on its way.
    pub(crate) fn forget_find(&mut self) {
        self.cancel_find_reveal();
        self.product.finder.results = FindResults::default();
        *self.product.revisions.entry("find").or_default() += 1;
    }
    pub(crate) fn step_find(&mut self, forward: bool) {
        if self.product.finder.results.step(forward) {
            self.find_target();
        }
    }

    pub(crate) fn find_target(&mut self) {
        self.cancel_find_reveal();
        if let Some((ordinal, occurrence)) = self.product.finder.results.target() {
            self.reveal_match(ordinal, None, occurrence);
        }
    }

    pub(crate) fn reveal_match(&mut self, ordinal: u64, needle: Option<&str>, occurrence: usize) {
        let finder = &mut self.product.finder;
        let query = needle.unwrap_or(&finder.query);
        let part = if self.timeline.projection.contains(ordinal) {
            self.timeline.find_part(ordinal, query, occurrence)
        } else {
            // The ordinal drives paging. The matching block only exists after the page arrives.
            finder.results.pending_part = Some((query.to_owned(), occurrence));
            0
        };
        self.find_reveal = Some(ordinal);
        self.restore = Some(crate::reading::Place::item(ordinal, part, 0.));
    }

    pub(crate) fn resolve_find_part(&mut self, ordinal: u64) {
        if let Some((query, occurrence)) = self.product.finder.results.pending_part.take() {
            let part = self.timeline.find_part(ordinal, &query, occurrence);
            self.restore = Some(crate::reading::Place::item(ordinal, part, 0.));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_or_switching_discards_the_unloaded_match() {
        for switch in [false, true] {
            let mut app = crate::render_tests::conversation_fixture();
            // The shared fixture already has ordinal 0. Start with only the newer page.
            app.timeline = Default::default();
            app.timeline.set(arco_proto::Item {
                id: "tail".into(),
                ordinal: 10,
                ts: None,
                turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: "Newer answer".into(),
                    streaming: false,
                },
            });
            app.has_more = true;
            app.reveal_search_item(0, "later");
            assert!(app.product.finder.results.pending_part.is_some());
            if switch {
                app.open("codex:other".into());
            } else {
                app.cancel_find_reveal();
            }
            assert!(app.product.finder.results.pending_part.is_none());
            assert!(app.find_reveal.is_none() && app.restore.is_none());
        }
    }

    #[test]
    fn wraps_by_occurrence_and_preserves_missing_ordinals() {
        let mut results = FindResults::from_reply(&json!({"matches":[
            {"ordinal":7, "count":2}, {"ordinal":12}, {"count":0}, {"ordinal":29,"count":3}
        ]}));
        assert_eq!(results.total(), 7);
        let targets = [
            Some((7, 0)),
            Some((7, 1)),
            Some((12, 0)),
            None,
            Some((29, 0)),
            Some((29, 1)),
            Some((29, 2)),
        ];
        for (index, expected) in targets.into_iter().enumerate() {
            assert_eq!(results.position(), index + 1);
            assert_eq!(results.target(), expected);
            assert!(results.step(true));
        }
        assert_eq!(results.position(), 1);
        for expected in targets.into_iter().rev() {
            assert!(results.step(false));
            assert_eq!(results.target(), expected);
        }
        assert!(!FindResults::default().step(false));
    }
}
