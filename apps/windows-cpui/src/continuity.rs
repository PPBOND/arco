//! Presentation-only logical routes. Never merge native IDs, drafts or approvals.
use crate::{Conversation, application::Pending};
use arco_proto::conversation::{Binding, TimelinePage};
use serde_json::json;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Routes {
    pub by_id: HashMap<String, Arc<Binding>>,
    pub requested: HashSet<String>,
}

impl Routes {
    pub fn apply(&mut self, group: Binding) {
        if self
            .by_id
            .get(&group.active)
            .is_some_and(|old| old.root == group.root && old.revision > group.revision)
        {
            return;
        }
        if let Some(old) = self.by_id.get(&group.active).cloned() {
            for id in &old.members {
                self.by_id.remove(id);
            }
        }
        let group = Arc::new(group);
        for id in &group.members {
            self.by_id.insert(id.clone(), group.clone());
        }
    }

    pub fn active<'a>(&'a self, id: &'a str) -> &'a str {
        self.by_id.get(id).map_or(id, |group| group.active.as_str())
    }

    pub fn root<'a>(&'a self, id: &'a str) -> &'a str {
        self.by_id.get(id).map_or(id, |group| group.root.as_str())
    }
}

#[derive(Default)]
pub(crate) struct Past {
    pub first: u64,
    pub revision: Option<u64>,
    pub next: Option<i64>,
    pub before: Option<u64>,
    pub pending: bool,
    pub failed: bool,
    pub(crate) rebuilding: bool,
    pub rows: Vec<PastRow>,
    bytes: usize,
}

pub(crate) enum PastRow {
    Segment(i64, String),
    User(String),
    Answer {
        text: String,
        blocks: OnceCell<Vec<crate::document::Block>>,
        unverified: bool,
    },
    Note(String),
}

impl Past {
    pub fn extend(&mut self, page: TimelinePage, zh: bool) {
        if self.rebuilding {
            *self = Self::default();
        }
        self.pending = false;
        if self.revision.is_some_and(|r| r != page.revision) {
            self.failed = true;
            return;
        }
        self.revision = Some(page.revision);
        self.first = page.first;
        self.next = page.next;
        self.before = page.page.before;
        // Rows are stored newest first. Keep one heading per segment, even
        // when loading a second page from the same native conversation.
        if matches!(self.rows.last(), Some(PastRow::Segment(seq, _)) if *seq == page.page.segment) {
            self.rows.pop();
        }
        if page.page.rows.is_empty() {
            self.rows.push(PastRow::Note(
                if zh {
                    "这段历史暂无可读内容"
                } else {
                    "No readable messages in this segment"
                }
                .into(),
            ));
        }
        for row in page.page.rows.into_iter().rev() {
            self.bytes += row.text.len();
            self.rows.push(match row.role.as_str() {
                "User" => PastRow::User(row.text),
                "Assistant" | "Assistant · unverified" => PastRow::Answer {
                    text: row.text,
                    blocks: OnceCell::new(),
                    unverified: row.role != "Assistant",
                },
                _ => PastRow::Note(format!("{} · {}", row.role, row.text)),
            });
        }
        let agent = page.page.thread_id.split(':').next().unwrap_or("");
        let label = match page.model.as_deref().filter(|m| !m.is_empty()) {
            Some(model) => format!("{agent} · {model}"),
            None => agent.to_owned(),
        };
        self.rows.push(PastRow::Segment(page.page.segment, label));
        if self.rows.len() >= 2048 || self.bytes >= 4 * 1024 * 1024 {
            self.next = None;
            self.rows.push(PastRow::Note(
                if zh {
                    "可在用量中按会话继续查阅"
                } else {
                    "Browse earlier segments in Usage"
                }
                .into(),
            ));
        }
    }

    pub fn load_button(&self, ui: &mut cpui::Ui<'_>, zh: bool) -> bool {
        ui.row().w_fill().justify_center().children(|ui| {
            if self.pending {
                crate::activity::loading(ui, 14.);
                false
            } else {
                ui.button(if zh {
                    "查看更早的消息"
                } else {
                    "Load earlier messages"
                })
                .small()
                .ghost()
                .clicked()
            }
        })
    }
}

impl Conversation {
    pub(crate) fn title_owner<'a>(
        &'a self,
        thread: &'a arco_proto::ThreadSummary,
    ) -> &'a arco_proto::ThreadSummary {
        let root = self.product.continuity.logical.root(&thread.id);
        if root == thread.id {
            return thread;
        }
        self.product
            .catalogue
            .ids
            .get(root)
            .and_then(|&index| self.catalog.get(index))
            .filter(|row| row.id == root)
            .unwrap_or(thread)
    }

    pub(crate) fn request_bindings(&mut self, ids: Vec<String>) {
        for chunk in ids.chunks(500) {
            self.rpc(
                "conversations.bindings",
                json!({"threadIds":chunk}),
                Pending::Bindings(chunk.to_vec()),
            );
        }
    }
    pub(crate) fn request_past(&mut self) {
        let past = &mut self.product.continuity.past;
        if past.pending || self.selected.is_empty() {
            return;
        }
        past.pending = true;
        past.failed = false;
        let params = if past.rebuilding {
            json!({"threadId":self.selected})
        } else {
            json!({"threadId":self.selected,"revision":past.revision,"segment":past.next,"before":past.before})
        };
        self.rpc(
            "conversations.timeline",
            params,
            Pending::Past(self.selected.clone(), self.generation),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_member_keeps_the_root_title_without_changing_the_active_session() {
        let mut app = crate::render_tests::conversation_fixture();
        let mut root = app.product.thread.clone().unwrap();
        root.id = "codex:original".into();
        root.title = "Original topic".into();
        app.product.continuity.logical.apply(Binding {
            root: root.id.clone(),
            active: app.selected.clone(),
            revision: 1,
            members: vec![root.id.clone(), app.selected.clone()],
        });
        assert_eq!(
            app.title_owner(app.product.thread.as_ref().unwrap()).title,
            "Parity fixture"
        );
        app.upsert(vec![root]);
        let member = app.product.thread.as_ref().unwrap();
        let owner = app.title_owner(member);
        assert_eq!(owner.id, "codex:original");
        assert_eq!(owner.title, "Original topic");
        assert_eq!(app.selected, member.id);
    }

    #[test]
    fn paging_one_segment_keeps_a_single_model_heading_and_source_order() {
        let mut past = Past::default();
        for (text, before) in [("later", Some(5)), ("earlier", None)] {
            let page = serde_json::from_value(json!({
                "root":"first", "revision":1, "first":0, "model":"example", "next":null,
                "page":{"threadId":"codex:first","segment":7,"before":before,
                    "rows":[{"role":"Assistant","text":text}]}
            }))
            .unwrap();
            past.extend(page, true);
        }
        assert!(matches!(&past.rows[..], [
            PastRow::Answer {text: a, blocks, ..}, PastRow::Answer {text: b, ..},
            PastRow::Segment(7,label)
        ] if a=="later" && b=="earlier" && label=="codex · example" && blocks.get().is_none()));
    }
}
