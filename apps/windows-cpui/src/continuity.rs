//! Presentation-only logical routes. Never merge native IDs, drafts or approvals.
use crate::{Conversation, application::Pending};
use arco_proto::conversation::{Binding, TimelinePage};
use serde_json::json;
use std::{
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
    pub rows: Vec<(String, String)>,
    bytes: usize,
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
        if page.page.rows.is_empty() {
            self.rows.push((
                String::new(),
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
            let role = match row.role.as_str() {
                "User" if zh => "你".into(),
                "Assistant" | "Assistant · unverified" => page.model.clone().unwrap_or(row.role),
                _ => row.role,
            };
            self.rows.push((role, row.text));
        }
        let agent = page.page.thread_id.split(':').next().unwrap_or("");
        let model = page.model.as_deref().unwrap_or("");
        self.rows
            .push((String::new(), format!("{agent} · {model}")));
        if self.rows.len() >= 2048 || self.bytes >= 4 * 1024 * 1024 {
            self.next = None;
            self.rows.push((
                String::new(),
                if zh {
                    "可在用量中按会话继续查阅"
                } else {
                    "Browse earlier segments in Usage"
                }
                .into(),
            ));
        }
    }

    pub fn paint(&self, ui: &mut cpui::Ui<'_>, index: usize, inset: f32, zh: bool) -> bool {
        let Some((role, text)) = self.rows.get(index) else {
            return ui.row().w_fill().justify_center().children(|ui| {
                if self.pending {
                    ui.spinner().size(14.);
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
            });
        };
        ui.column().w_fill().px(inset).py(8).gap(5).children(|ui| {
            if role.is_empty() {
                ui.row().items_center().w_fill().gap(10).children(|ui| {
                    ui.text(text).muted().text_size(12.).truncate();
                    ui.separator();
                });
            } else {
                ui.text(role).text_size(12.).font_medium().muted().w_fill();
                ui.text(text).w_fill();
            }
        });
        false
    }
}

impl Conversation {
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
