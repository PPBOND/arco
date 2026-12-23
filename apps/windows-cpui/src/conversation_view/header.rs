use super::*;

impl Conversation {
    pub(super) fn conversation_header(&mut self, ui: &mut Ui<'_>, width: f32, right: f32) {
        // Budget the icon buttons before the breadcrumb and title. A truncated
        // title still has a minimum width, so omit it in the smallest slot.
        let room = width - right;
        let compact = room < 236.;
        ui.row()
            .w_fill()
            .h(48)
            .items_center()
            .pl(if compact { 8. } else { 18. })
            .pr(right)
            .gap(0)
            .drag_window()
            .children(|ui| {
                if room >= 136. {
                    if let Some(parent) = self
                        .product
                        .thread
                        .as_ref()
                        .and_then(|t| t.parent.as_ref())
                        .filter(|p| {
                            !p.thread_id.starts_with("workflow:") && p.thread_id != self.selected
                        })
                        && header_button(ui, "arrow-left", assets::t("thread.openParent"))
                    {
                        self.open(parent.thread_id.clone());
                        return;
                    }
                    if let Some((agent, project)) = self.header_place() {
                        Self::breadcrumb(ui, &agent, project.as_deref(), room >= 380.);
                    }
                    let title = self.product.thread.as_ref().map_or_else(
                        || "Arco".into(),
                        |t| single_line(&self.title_owner(t).title),
                    );
                    Self::conversation_title(ui, &title);
                } else {
                    ui.spacer();
                }
                if room >= 345.
                    && let Some(count) = self
                        .product
                        .thread
                        .as_ref()
                        .map(|t| t.child_count)
                        .filter(|n| *n > 0)
                {
                    let icon = assets::icon(ui, "layers", false);
                    let label = assets::t("thread.subSessions").replace("{n}", &count.to_string());
                    if ui
                        .button(count.to_string())
                        .small()
                        .icon(&icon)
                        .ghost()
                        .tooltip(label)
                        .clicked()
                    {
                        self.open_children(self.selected.clone());
                    }
                }
                self.header_controls(ui, compact);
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
    fn header_actions(&mut self, ui: &mut Ui<'_>, menu: bool) {
        let mut action = |name: &str, key| {
            let label = assets::t(key);
            if menu {
                let icon = assets::icon(ui, name, false);
                ui.menu_item(label).icon(&icon).clicked()
            } else {
                header_button(ui, name, label)
            }
        };
        if action("git-diff", "changes.title") {
            self.show_workspace("changes");
        }
        if action("file-search", "files.title") {
            self.show_workspace("files");
        }
        if action("search", "find.placeholder") {
            if self.product.finder.open {
                self.close_find();
            } else {
                self.product.finder.open = true;
            }
        }
    }
    fn header_controls(&mut self, ui: &mut Ui<'_>, compact: bool) {
        if !compact {
            self.header_actions(ui, false);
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
            if compact {
                self.header_actions(ui, true);
                ui.menu_separator();
            }
            self.thread_menu(ui);
        });
        #[cfg(windows)]
        self.side_panel_button(ui);
    }
    fn thread_menu(&mut self, ui: &mut Ui<'_>) {
        let children = assets::icon(ui, "layers", false);
        if let Some(thread) = &self.product.thread
            && let Some(cwd) = &thread.cwd
            && ui
                .menu_item(assets::t("thread.newChild"))
                .icon(&children)
                .clicked()
        {
            let parent = thread.id.clone();
            self.new_child(&parent, cwd.clone());
            return;
        }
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
        ui.menu_separator();
        let copy = assets::icon(ui, "copy", false);
        if ui
            .menu_item(assets::t("thread.copyId"))
            .icon(&copy)
            .disabled(self.product.thread.is_none())
            .clicked()
        {
            self.copy_session_id(ui, &self.selected);
        }
    }
}
