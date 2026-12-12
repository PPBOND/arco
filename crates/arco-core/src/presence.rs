//! Which connected clients are on screen, so background refreshes can wait for one.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use tokio::time::Instant;

use crate::Core;

#[derive(Default)]
pub(crate) struct Presence {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    clients: HashMap<u64, bool>,
    visible: usize,
    returned_at: Option<Instant>,
}

pub(crate) struct PresenceGuard {
    core: Arc<Core>,
    id: u64,
}

impl Drop for PresenceGuard {
    fn drop(&mut self) {
        self.core.presence.leave(self.id);
    }
}

impl PresenceGuard {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
}

impl Presence {
    /// Returns true when this makes the first client visible after none were.
    pub(crate) fn set(&self, id: u64, visible: bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(entry) = inner.clients.get_mut(&id) else {
            return false;
        };
        if *entry == visible {
            return false;
        }
        *entry = visible;
        if !visible {
            inner.visible -= 1;
            return false;
        }
        inner.visible += 1;
        if inner.visible == 1 {
            inner.returned_at = Some(Instant::now());
            return true;
        }
        false
    }

    fn leave(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        if inner.clients.remove(&id) == Some(true) {
            inner.visible -= 1;
        }
    }

    /// Whether anyone is on screen and when that last became true.
    pub(crate) fn snapshot(&self) -> (bool, Option<Instant>) {
        let inner = self.inner.lock().unwrap();
        (inner.visible != 0, inner.returned_at)
    }
}

impl Core {
    pub(crate) fn presence_join(self: &Arc<Self>) -> PresenceGuard {
        let mut inner = self.presence.inner.lock().unwrap();
        inner.next += 1;
        let id = inner.next;
        inner.clients.insert(id, false);
        drop(inner);
        PresenceGuard {
            core: self.clone(),
            id,
        }
    }

    pub(crate) fn set_presence(&self, id: u64, visible: bool) {
        if self.presence.set(id, visible) {
            self.history_requested.notify_waiters();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_visibility_until_the_last_client_hides_or_leaves() {
        let presence = Presence::default();
        {
            let mut inner = presence.inner.lock().unwrap();
            inner.clients.insert(1, false);
            inner.clients.insert(2, false);
        }
        assert_eq!(presence.snapshot(), (false, None));
        assert!(presence.set(2, true));
        let (visible, returned) = presence.snapshot();
        assert!(visible);
        assert!(returned.is_some());
        assert!(
            !presence.set(1, true),
            "another visible client is no return"
        );
        assert_eq!(presence.snapshot(), (true, returned));
        assert!(!presence.set(2, false));
        assert_eq!(presence.snapshot(), (true, returned));
        presence.leave(1);
        assert_eq!(presence.snapshot(), (false, returned));
        assert!(!presence.set(9, true), "unknown clients are ignored");
    }
}
