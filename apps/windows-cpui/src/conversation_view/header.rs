use super::*;

impl Conversation {
    pub(super) fn conversation_header(&mut self, ui: &mut Ui<'_>, width: f32) {
        let title = self.product.thread.as_ref().map_or_else(
            || "Arco".into(),
            |t| single_line(&self.title_owner(t).title),
        );
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let horizontal = if self.side_open() {
            ui.window_size().0 - sidebar >= side_questions::SPLIT_MIN
        } else {
            self.workspace.open && ui.window_size().0 - sidebar >= 768.
                || self.child.visible() && ui.window_size().0 >= 768.
        };
        #[cfg(windows)]
        let horizontal = horizontal || self.panel_picker || self.browser_open();
        let place = self.header_place();
        // The original hides the project below a 30rem header.
        let roomy = width >= 480.;
        ui.row()
            .w_fill()
            .h(48)
            .items_center()
            .px(18)
            .pr(if horizontal {
                8.
            } else {
                chrome::CAPTION_WIDTH
            })
            .drag_window()
            .children(|ui| {
                // The original's breadcrumb: the agent's mark and the project, then the title.
                if let Some((agent, project)) = &place {
                    Self::breadcrumb(ui, agent, project.as_deref(), roomy);
                }
                Self::conversation_title(ui, &title);
                self.header_controls(ui);
            });
    }
    fn breadcrumb(ui: &mut Ui<'_>, agent: &str, project: Option<&str>, roomy: bool) {
        ui.row().gap(6).pr(6).items_center().children(|ui| {
            let icon = assets::icon(ui, agent, true);
            ui.image(&icon).size(18, 18);
            if let Some(project) = project.filter(|_| roomy) {
                let font = cpui::Font::ui(ui.theme().text_size(14.));
                const PROJECT_MAX: f32 = 104.;
                let clipped = ui.font_system().measure(font, project) > PROJECT_MAX + 0.5;
                ui.row().max_w(PROJECT_MAX).children(|ui| {
                    let text = ui.text(project).text_size(14.).muted().truncate();
                    // Only a name cut short repeats itself in a tooltip.
                    if clipped {
                        text.tooltip(project);
                    }
                });
                let chevron = assets::icon_color_at(
                    ui,
                    "chevron-right",
                    false,
                    ui.theme().muted_foreground.alpha(0.45),
                    16.,
                );
                ui.image(&chevron).size(16, 16);
            }
        });
    }
    fn conversation_title(ui: &mut Ui<'_>, title: &str) {
        // A title is often the whole first prompt; wrapped, it overflows the 48-pixel
        // header and paints under the timeline, which has no background of its own.
        // Leave the last third of the title slot clear. The project and window
        // actions keep their intrinsic widths even as the pane is resized.
        let shown = ui.row().w_fill().gap(0).items_center().children(|ui| {
            ui.text(title)
                .font_medium()
                .w(cpui::Sizing::Percent(2. / 3.))
                .truncate()
                .response()
        });
        // Only a title cut short repeats itself in a tooltip.
        let font = cpui::Font::ui(ui.theme().font_size).weight(cpui::FontWeight::MEDIUM);
        assets::tooltip_if_clipped(ui, &shown, title, font, shown.rect().w);
    }
    fn header_controls(&mut self, ui: &mut Ui<'_>) {
        if header_button(ui, "git-diff", crate::assets::t("changes.title")) {
            self.show_workspace("changes");
        }
        if header_button(ui, "file-search", crate::assets::t("files.title")) {
            self.show_workspace("files");
        }
        if header_button(ui, "search", crate::assets::t("find.placeholder")) {
            if self.product.finder.open {
                self.close_find();
            } else {
                self.product.finder.open = true;
            }
        }
        let more_icon = assets::icon(ui, "ellipsis", false);
        let more = ui
            .button(crate::assets::t("thread.more"))
            .icon(&more_icon)
            .icon_size(HEADER_ICON)
            .icon_only()
            .tooltip(crate::assets::t("thread.more"))
            .ghost()
            .response();
        ui.dropdown_menu(&more).children(|ui| {
            self.thread_menu(ui);
        });
        #[cfg(windows)]
        self.side_panel_button(ui);
    }
    fn thread_menu(&mut self, ui: &mut Ui<'_>) {
        let children = assets::icon(ui, "layers", false);
        let log = assets::icon(ui, "file-text", false);
        let side = assets::icon(ui, "message-square", false);
        let fork = assets::icon(ui, "git-fork", false);
        if ui
            .menu_item(
                assets::t("drawer.children").replace(
                    "{n}",
                    &self
                        .product
                        .thread
                        .as_ref()
                        .map_or(0, |t| t.child_count)
                        .to_string(),
                ),
            )
            .icon(&children)
            .disabled(
                self.product
                    .thread
                    .as_ref()
                    .is_none_or(|t| t.child_count == 0),
            )
            .clicked()
        {
            self.open_children(self.selected.clone());
        }
        if ui
            .menu_item(crate::assets::t("thread.rawLog"))
            .icon(&log)
            .clicked()
        {
            self.product.tools.raw_open = true;
        }
        if self.side_supported() && ui.menu_item(assets::t("side.title")).icon(&side).clicked() {
            self.open_side_chat();
        }
        let caps = self.history_caps();
        if ui
            .menu_item(assets::t("thread.fork"))
            .icon(&fork)
            .disabled(!caps.idle || !caps.fork.whole)
            .clicked()
        {
            self.action(
                "threads.fork",
                serde_json::json!({"threadId":self.selected}),
            );
        }
    }
}
