use super::{Entry, HashSet, Panel, SIDE_CHAT_LIMIT, State};

// Keep only text. A restored pane gets a new handle, no native fork or overrides.
pub(super) struct SavedChat {
    thread: String,
    pub(super) entries: Vec<Entry>,
    queue: std::collections::VecDeque<super::Queued>,
}

impl State {
    pub(crate) fn forget(&mut self, removed: &HashSet<String>) {
        self.recent.retain(|chat| !removed.contains(&chat.thread));
        self.drafts.retain(|id, _| !removed.contains(id));
    }

    pub(super) fn retain_text(&mut self, mut panel: Panel) {
        if !panel.draft.is_empty() {
            self.drafts
                .insert(panel.thread.clone(), std::mem::take(&mut panel.draft));
        }
        if panel.entries.is_empty() {
            return;
        }
        panel.archive();
        for entry in &mut panel.entries {
            entry.blocks = None;
            entry.preparing = None;
        }
        self.recent.retain(|chat| chat.thread != panel.thread);
        self.recent.push_back(SavedChat {
            thread: panel.thread,
            entries: panel.entries,
            queue: panel.queue,
        });
        // Saved text owns no native handle, even when every background slot is busy.
        if self.recent.len() > SIDE_CHAT_LIMIT {
            self.recent.pop_front();
        }
    }

    pub(super) fn restore_panel(&mut self, thread: &str) -> Panel {
        let chat = self.next_chat();
        let saved = self
            .recent
            .iter()
            .position(|c| c.thread == thread)
            .and_then(|at| self.recent.remove(at));
        let mut panel = Panel::new(chat, thread.to_owned(), Vec::new());
        if let Some(saved) = saved {
            panel.entries = saved.entries;
            panel.queue = saved.queue;
            panel.paused = !panel.queue.is_empty();
        }
        panel.draft = self.drafts.remove(thread).unwrap_or_default();
        panel.layout();
        panel
    }
}
