//! Notices when the user goes on with a child that an agent started. From then on the conversation
//! is theirs as well, and its parent leaves it in place.
use super::super::{Arc, Thread, Timeline};

/// What a conversation was doing when the user wrote to it.
pub(in crate::sessions) struct Before {
    active: bool,
    queued: u64,
}

impl Timeline {
    /// How many messages of the parent, and of the user, the child has not got.
    pub(super) fn undelivered(&self) -> (usize, usize) {
        (self.inbox.words(), self.queue.len())
    }
}

impl Thread {
    /// The user is about to write here.
    pub(in crate::sessions) fn before_words(&self) -> Before {
        let state = self.state.lock().unwrap();
        Before {
            active: state.active(),
            queued: state.queue_seq,
        }
    }

    /// The user has written here, so what they queued before a stop goes on. A message that begins a
    /// turn of its own, and does not only guide the one that runs, makes a child theirs.
    pub(in crate::sessions) fn user_wrote(self: &Arc<Self>, before: &Before) {
        let (taken_up, ended) = {
            let mut state = self.state.lock().unwrap();
            state.inbox.attended();
            let ended = state.wake_queue();
            let own_turn = !before.active || state.queue_seq != before.queued;
            let taken_up = own_turn
                && state.family.parent.is_some()
                && !std::mem::replace(&mut state.family.taken_up, true);
            (taken_up, ended)
        };
        if taken_up {
            self.save_family();
        }
        if ended {
            // The turn of this message is over already, so no event of it comes any more.
            let thread = Arc::clone(self);
            tokio::spawn(async move { thread.send_queued().await });
        }
    }
}
