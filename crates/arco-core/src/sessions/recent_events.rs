//! The latest events of a conversation, for a client that subscribes a little behind them.
use super::{Arc, RETAINED_EVENT_BYTES, RETAINED_EVENTS, ServerEvent, VecDeque};
use crate::transcript::budget::event_heap;

/// Each change of the queue holds the whole queue with its pictures. The events share those, but also
/// keep the ones that have left the queue, so their number alone does not bound their size. A client
/// whose events are gone opens the conversation again.
#[derive(Default)]
pub(super) struct RecentEvents {
    /// Without gaps up to the latest one, each with its size.
    events: VecDeque<(Arc<ServerEvent>, usize)>,
    bytes: usize,
}

impl RecentEvents {
    /// An event that is too large on its own does not stay, nor does anything before it.
    pub fn push(&mut self, event: Arc<ServerEvent>) {
        let size = event_heap(&event);
        self.bytes += size;
        self.events.push_back((event, size));
        while self.events.len() > RETAINED_EVENTS || self.bytes > RETAINED_EVENT_BYTES {
            let Some((_, size)) = self.events.pop_front() else {
                break;
            };
            self.bytes -= size;
        }
    }

    /// The last `count` events, if they are all still here.
    pub fn last(&self, count: usize) -> Option<Vec<Arc<ServerEvent>>> {
        let start = self.events.len().checked_sub(count)?;
        let events = self.events.iter().skip(start);
        Some(events.map(|(event, _)| event.clone()).collect())
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}
