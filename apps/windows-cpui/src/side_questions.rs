use crate::{Conversation, assets, document::Block};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct State {
    entries: HashMap<String, Vec<Entry>>,
    next: u64,
}
struct Entry {
    id: u64,
    question: String,
    pending: bool,
    error: String,
    blocks: Vec<Block>,
}
impl Conversation {
    pub(crate) fn side_supported(&self) -> bool {
        self.product.thread.as_ref().is_some_and(|thread| {
            thread.resumable
                && self
                    .product
                    .agents
                    .iter()
                    .any(|agent| agent.id == thread.agent_id && agent.capabilities.side_question)
        })
    }
    pub(crate) fn builtin_side_question(&self) -> bool {
        self.side_supported()
            && !self
                .product
                .commands
                .iter()
                .any(|command| command.name == "btw")
    }
    fn ask_side(&mut self, question: String) {
        if !self.product.connected || !self.side_supported() || question.trim().is_empty() {
            return;
        }
        let state = &mut self.product.side_questions;
        state.next += 1;
        let id = state.next;
        let entries = state.entries.entry(self.selected.clone()).or_default();
        let index = entries.len();
        entries.push(Entry {
            id,
            question: question.clone(),
            pending: true,
            error: String::new(),
            blocks: Vec::new(),
        });
        self.rpc(
            "threads.sideQuestion",
            json!({"threadId":self.selected,"question":question.trim()}),
            crate::application::Pending::SideQuestion {
                thread: self.selected.clone(),
                index,
                id,
            },
        );
    }
    pub(crate) fn side_command(
        &mut self,
        message: &str,
        attachments: &[arco_proto::ContentBlock],
    ) -> bool {
        if !self.builtin_side_question() {
            return false;
        }
        let Some(rest) = message.trim().strip_prefix("/btw") else {
            return false;
        };
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return false;
        }
        if attachments
            .iter()
            .any(|part| !matches!(part, arco_proto::ContentBlock::Text { .. }))
        {
            self.status = assets::t("side.textOnly").into();
            return true;
        }
        self.show_workspace("side");
        if !rest.trim().is_empty() {
            self.ask_side(rest.trim().into());
        }
        self.drafts.remove(&self.selected);
        self.product.attachments.remove(&self.selected);
        self.product.reviews.remove(&self.selected);
        self.product.replies.remove(&self.selected);
        self.product.mentioned.remove(&self.selected);
        let thread = self.selected.clone();
        self.mark_draft(&thread);
        true
    }
    pub(crate) fn side_reply(
        &mut self,
        thread: &str,
        index: usize,
        id: u64,
        result: Result<Value, String>,
    ) {
        let Some(entry) = self
            .product
            .side_questions
            .entries
            .get_mut(thread)
            .and_then(|entries| entries.get_mut(index))
            .filter(|entry| entry.id == id)
        else {
            return;
        };
        entry.pending = false;
        match result {
            Ok(value) => {
                match serde_json::from_value::<arco_proto::rpc::ThreadSideQuestionResult>(value) {
                    Ok(result) => entry.blocks = crate::document::markdown(&result.answer),
                    Err(error) => entry.error = error.to_string(),
                }
            }
            Err(error) => entry.error = error,
        }
    }
    pub(crate) fn side_ui(&mut self, ui: &mut Ui<'_>) {
        let thread = self.selected.clone();
        let supported = self.side_supported();
        ui.column().fill().gap(0).children(|ui| {
            ui.row()
                .w_fill()
                .h(48)
                .px(12)
                .gap(4)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("side.title")).font_medium().w_fill();
                    if assets::button(ui, "trash-2", assets::t("side.clear")) {
                        self.product.side_questions.entries.remove(&thread);
                    }
                    if assets::button(ui, "x", assets::t("common.close")) {
                        self.workspace.open = false;
                    }
                });
            let entries = self
                .product
                .side_questions
                .entries
                .remove(&thread)
                .unwrap_or_default();
            let mut retry = None;
            let mut open = None;
            if entries.is_empty() {
                ui.text(assets::t("side.empty")).text_sm().muted().w_fill();
            }
            ui.list(entries.len())
                .estimated_row_height(120)
                .fill()
                .stick_to_end()
                .show(|ui, i| {
                    let entry = &entries[i];
                    ui.key(entry.id, |ui| {
                        ui.column().w_fill().p(16).gap(8).children(|ui| {
                            ui.text(&entry.question).text_sm().w_fill().selectable();
                            if entry.pending {
                                ui.spinner().size(14);
                            }
                            if !entry.error.is_empty() {
                                ui.text(&entry.error).text_sm().w_fill().selectable();
                                if ui
                                    .button(assets::t("common.retry"))
                                    .small()
                                    .disabled(!supported || !self.product.connected)
                                    .clicked()
                                {
                                    retry = Some(entry.question.clone());
                                }
                            }
                            if !entry.blocks.is_empty() {
                                ui.list(entry.blocks.len())
                                    .estimated_row_height(24)
                                    .h((entry.blocks.len() as f32 * 32.).clamp(64., 400.))
                                    .show(|ui, block| {
                                        if let Some(action) = crate::paint_block(
                                            ui,
                                            &entry.blocks[block],
                                            &mut self.math,
                                            &mut self.inline_images,
                                            &self.workspace.cwd,
                                        ) {
                                            open = Some(action);
                                        }
                                    });
                            }
                        })
                    });
                });
            self.product
                .side_questions
                .entries
                .insert(thread.clone(), entries);
            if let Some(question) = retry {
                self.ask_side(question);
            }
            if let Some(action) = open {
                match action {
                    crate::PaintAction::Link(link) => {
                        self.open_link_at(&link, self.workspace.cwd.clone())
                    }
                    crate::PaintAction::Picture(image) => self.viewer.open(ui, image),
                }
            }
            let key = format!("side:{thread}");
            let mut text = self.product.fields.remove(&key).unwrap_or_default();
            ui.row().w_fill().p(12).gap(4).items_end().children(|ui| {
                let input = ui
                    .text_input(&mut text)
                    .multiline(2)
                    .max_rows(6)
                    .w_fill()
                    .disabled(!supported)
                    .placeholder(assets::t("side.placeholder"))
                    .response();
                let send = ui
                    .button(assets::t("side.ask"))
                    .disabled(!supported || !self.product.connected || text.trim().is_empty())
                    .clicked()
                    || input.submitted();
                if send && supported && self.product.connected && !text.trim().is_empty() {
                    self.ask_side(std::mem::take(&mut text));
                }
            });
            self.product.fields.insert(key, text);
        });
    }
}
#[cfg(test)]
mod tests {
    use arco_proto::ContentBlock;
    use serde_json::json;
    #[test]
    fn btw_keeps_a_draft_that_carries_a_file_attachment() {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true,"sideQuestion":true}}])).unwrap();
        let thread = app.selected.clone();
        let file = ContentBlock::File {
            path: "C:/fixture/workspace/notes.md".into(),
            name: Some("notes.md".into()),
        };
        app.drafts
            .insert(thread.clone(), "/btw what is this?".into());
        app.product
            .attachments
            .insert(thread.clone(), vec![file.clone()]);
        assert!(app.side_command("/btw what is this?", std::slice::from_ref(&file)));
        assert_eq!(app.product.attachments.get(&thread), Some(&vec![file]));
        assert!(app.drafts.contains_key(&thread));
        assert_eq!(app.status, crate::assets::t("side.textOnly"));
    }
}
