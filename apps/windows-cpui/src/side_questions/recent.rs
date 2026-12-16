use super::{Entry, HashSet, Panel, State, THREADS_TO_KEEP};

// Keep only text. A restored pane gets a new handle, no native fork or overrides.
pub(super) struct SavedChat {
    thread: String,
    draft: String,
    pub(super) entries: Vec<Entry>,
}

impl State {
    pub(crate) fn forget(&mut self, removed: &HashSet<String>) {
        self.recent.retain(|chat| !removed.contains(&chat.thread));
    }

    pub(super) fn retain_text(&mut self, mut panel: Panel) {
        if panel.entries.is_empty() && panel.draft.is_empty() {
            return;
        }
        panel.archive();
        for entry in &mut panel.entries {
            entry.blocks = None;
        }
        self.recent.retain(|chat| chat.thread != panel.thread);
        if self.recent.len() == THREADS_TO_KEEP {
            self.recent.pop_front();
        }
        self.recent.push_back(SavedChat {
            thread: panel.thread,
            draft: panel.draft,
            entries: panel.entries,
        });
    }

    pub(super) fn restore_panel(&mut self, thread: &str) -> Panel {
        let chat = self.next_chat();
        let saved = self
            .recent
            .iter()
            .position(|c| c.thread == thread)
            .and_then(|at| self.recent.remove(at));
        let Some(saved) = saved else {
            return Panel::new(chat, thread.to_owned(), Vec::new());
        };
        let mut panel = Panel::new(chat, saved.thread, saved.entries);
        panel.draft = saved.draft;
        panel.layout();
        panel
    }
}
