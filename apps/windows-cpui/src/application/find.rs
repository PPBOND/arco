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
            let part = self
                .timeline
                .find_part(ordinal, &self.product.finder.query, occurrence);
            self.find_reveal = Some(ordinal);
            self.restore = Some((ordinal, part, 0.));
            self.pinned = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
