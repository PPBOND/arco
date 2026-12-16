use super::{Conversation, Key, Pending, Ui, assets, json};

impl Conversation {
    pub(crate) fn find_bar(&mut self, ui: &mut Ui<'_>) {
        if !self.product.finder.open {
            return;
        }
        ui.row()
            .w_fill()
            .px(16)
            .h(36)
            .gap(8)
            .items_center()
            .children(|ui| {
                let response = ui
                    .text_input(&mut self.product.finder.query)
                    .placeholder(crate::assets::t("find.placeholder"))
                    .w_fill()
                    .autofocus()
                    .response();
                if response.changed() {
                    self.forget_find();
                }
                if response.submitted() {
                    if self.product.finder.results.total() == 0 {
                        self.submit_find();
                    } else {
                        self.step_find(!ui.input().shift);
                    }
                }
                if ui.key_pressed_on(&response, Key::Escape) {
                    self.close_find();
                    return;
                }
                let results = &self.product.finder.results;
                ui.text(format!("{}/{}", results.position(), results.total()))
                    .text_sm()
                    .muted();
                if assets::button(ui, "arrow-up", crate::assets::t("find.previous")) {
                    self.step_find(false);
                }
                if assets::button(ui, "arrow-down", crate::assets::t("find.next")) {
                    self.step_find(true);
                }
                if assets::button(ui, "x", crate::assets::t("find.close")) {
                    self.close_find();
                }
            });
    }
    fn load_raw(&mut self) {
        if !self.product.connected || self.selected.is_empty() || self.product.tools.raw.loading {
            return;
        }
        self.product.tools.raw.loading = true;
        self.product.tools.raw.dirty = false;
        self.product.tools.raw.last_fetch = Some(std::time::Instant::now());
        self.fetch("threads.raw", json!({"threadId":self.selected,"limit":crate::tool_log::RAW_LIMIT,"cursor":self.product.tools.raw.cursor}), "raw");
    }
    pub(crate) fn raw_dialog(&mut self, ui: &mut Ui<'_>) {
        self.poll_raw_dialog(ui);
        let mut navigate = None;
        let mut editor_path = None;
        ui.dialog("raw")
            .title(crate::assets::t("raw.title"))
            .children(|ui| {
                self.raw_events(ui, &mut navigate, &mut editor_path);
                if ui
                    .button(assets::t("raw.refresh"))
                    .ghost()
                    .disabled(self.product.tools.raw.loading || !self.product.connected)
                    .clicked()
                {
                    self.load_raw();
                }
            });
        if let Some(id) = navigate {
            self.open(id);
            ui.close_dialog("raw");
        }
        if let Some(path) = editor_path {
            let cwd = self
                .product
                .thread
                .as_ref()
                .and_then(|t| t.cwd.as_deref())
                .unwrap_or(&self.product.cwd)
                .to_owned();
            self.action(
                "workspace.openExternal",
                json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
    }

    fn poll_raw_dialog(&mut self, ui: &mut Ui<'_>) {
        if self.product.tools.raw_open {
            ui.open_dialog("raw");
            self.product.tools.raw_open = false;
            self.product.tools.raw.dirty = true;
        }
        if ui.is_dialog_open("raw")
            && self.product.host.visible
            && self.product.connected
            && self.product.tools.raw.dirty
            && !self.product.tools.raw.loading
        {
            let wait = std::time::Duration::from_millis(150).saturating_sub(
                self.product
                    .tools
                    .raw
                    .last_fetch
                    .map_or(std::time::Duration::MAX, |at| at.elapsed()),
            );
            if wait.is_zero() {
                self.load_raw();
            } else {
                ui.request_repaint_after(wait);
            }
        }
    }

    fn raw_events(
        &mut self,
        ui: &mut Ui<'_>,
        navigate: &mut Option<String>,
        editor_path: &mut Option<String>,
    ) {
        let tools = self.timeline.tool_rows.clone();
        let mut raw = std::mem::take(&mut self.product.tools.raw);
        raw.controls(ui);
        ui.list(tools.len() + raw.shown.len())
            .estimated_row_height(36)
            .h(500)
            .row_key(|i| {
                if i < tools.len() {
                    (0, tools[i].0)
                } else {
                    (1, raw.entries[raw.shown[i - tools.len()]].key)
                }
            })
            .show(|ui, i| {
                ui.column().w_fill().gap(8).children(|ui| {
                    if i >= tools.len() {
                        let entry = &raw.entries[raw.shown[i - tools.len()]];
                        entry.show(ui, (&self.selected, "raw", entry.key));
                        return;
                    }
                    let (ordinal, id) = &tools[i];
                    self.raw_tool(ui, *ordinal, id, navigate, editor_path);
                });
            });
        self.product.tools.raw = raw;
    }

    fn raw_tool(
        &mut self,
        ui: &mut Ui<'_>,
        ordinal: u64,
        id: &str,
        navigate: &mut Option<String>,
        editor_path: &mut Option<String>,
    ) {
        let Some(mut tool) = self.timeline.tools.remove(id) else {
            return;
        };
        ui.collapsible(&tool.call.title).children(|ui| {
            let cwd = self
                .product
                .thread
                .as_ref()
                .and_then(|t| t.cwd.as_deref())
                .unwrap_or(&self.product.cwd);
            let running = crate::work_log::is_running(
                tool.call.status,
                ordinal,
                crate::work_log::cutoff(self.product.thread.as_ref(), self.timeline.last_end),
            );
            let result = crate::work_log::body(
                ui,
                &mut tool,
                (&self.selected, id, "raw"),
                self.product.tools.loads.get(id),
                crate::tool_log::Options {
                    cwd,
                    wrap: self.product.prefs["codeWrap"] != false,
                    connected: self.product.connected,
                    running,
                    surface: crate::tool_log::Surface::Raw,
                },
                true,
            );
            if result.load {
                self.load_raw_tool(id, ordinal, tool.revision);
            }
            if let Some(picture) = result.picture {
                self.viewer.open(ui, picture);
            }
            if result.open_file.is_some() {
                *editor_path = result.open_file;
            }
            for id in &tool.call.child_thread_ids {
                if ui.button(id).ghost().clicked() {
                    *navigate = Some(id.clone());
                }
            }
        });
        self.timeline.tools.insert(id.to_owned(), tool);
    }
    fn load_raw_tool(&mut self, id: &str, ordinal: u64, revision: u64) {
        self.product
            .tools
            .loads
            .insert(id.to_owned(), crate::application::ToolLoad::Loading);
        self.rpc(
            "threads.items",
            json!({"threadId":self.selected,"before":ordinal+1,"limit":1}),
            Pending::Tool {
                generation: self.generation,
                id: id.to_owned(),
                ordinal,
                revision,
            },
        );
    }
}
