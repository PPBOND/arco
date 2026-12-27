use super::*;

impl Conversation {
    pub(super) fn conversation_header(&mut self, ui: &mut Ui<'_>, width: f32, right: f32) {
        // Budget the icon buttons before the breadcrumb and title. A truncated
        // title still has a minimum width, so omit it in the smallest slot.
        let room = width - right;
        // In a split window there is a button more, and the title says which conversation it is.
        let split = self.split.many();
        let compact = room < if split { 330. } else { 236. };
        ui.row()
            .w_fill()
            .h(48)
            .items_center()
            .pl(if compact { 8. } else { 18. })
            .pr(right)
            .gap(0)
            .when(!self.split.below, |row| row.drag_window())
            .children(|ui| {
                if room >= 136. {
                    if let Some(parent) = self
                        .product
                        .thread
                        .as_ref()
                        .and_then(crate::child::parent_session)
                        && header_button(ui, "arrow-left", assets::t("thread.openParent"))
                    {
                        self.open_from(ui, parent.to_owned());
                        return;
                    }
                    if let Some(thread) = &self.product.thread {
                        const PROJECT_MAX: f32 = 104.;
                        const PARENT_MAX: f32 = 176.;
                        let min_room = if split { 500. } else { 380. };
                        let place = if room < min_room {
                            None
                        } else if let Some(parent) = self.header_parent() {
                            Some((parent, PARENT_MAX))
                        } else {
                            self.header_place()
                                .and_then(|(_, project)| project)
                                .map(|project| (project, PROJECT_MAX))
                        };
                        Self::breadcrumb(ui, &thread.agent_id, place);
                    }
                    let title = self.product.thread.as_ref().map_or_else(
                        || self.untitled().into(),
                        |t| single_line(&self.title_owner(t).title),
                    );
                    let quiet = split && !self.has_focus();
                    Self::conversation_title(ui, &title, quiet);
                } else {
                    ui.spacer();
                }
                if room >= 345. {
                    self.worktree_button(ui, room >= 560.);
                }
                self.children_button(ui, room);
                self.header_controls(ui, compact);
            });
    }
    /// Leads to the children, and tells what they need. The card of such a child can be far up in the
    /// conversation, so that shows in a narrow window as well.
    fn children_button(&mut self, ui: &mut Ui<'_>, room: f32) {
        use crate::sidebar::model::{Mark, mark};
        let count = self.product.thread.as_ref().map_or(0, |t| t.child_count);
        if count == 0 {
            return;
        }
        let first = self.child_in_hand();
        let urgent = match first.and_then(|child| mark(child, &self.product.prefs)) {
            Some(Mark::Input) => Some(("hand", "warningForeground", "status.awaiting_input")),
            Some(Mark::Error) => Some(("circle-alert", "error", "item.failed")),
            _ => None,
        };
        if room < 345. && urgent.is_none() {
            return;
        }
        let label = assets::t("thread.subSessions").replace("{n}", &count.to_string());
        let (icon, label) = match urgent {
            Some((icon, token, state)) => {
                let ink = crate::work_header::token(token);
                let icon = assets::icon_color_at(ui, icon, false, ink, 16.);
                (icon, format!("{label} · {}", assets::t(state)))
            }
            None => (assets::icon(ui, "layers", false), label),
        };
        let button = ui.button(count.to_string()).small().icon(&icon).ghost();
        if button.tooltip(label).clicked() {
            self.open_children(self.selected.clone());
        }
    }

    /// Says in which folder of its own a child works, and opens that.
    fn worktree_button(&mut self, ui: &mut Ui<'_>, named: bool) {
        let child = self.product.thread.as_ref();
        let Some(folder) = child.and_then(|child| self.worktree_of(child)) else {
            return;
        };
        let folder = folder.to_owned();
        let badge = assets::t("worktree.badge");
        let label = match crate::child::directory::worktree_name(&folder) {
            Some(name) => [badge, " ", name].concat(),
            None => badge.to_owned(),
        };
        let icon = assets::icon(ui, "folder-git-2", false);
        let button = ui.button(&label).small().icon(&icon).ghost();
        let button = if named { button } else { button.icon_only() };
        if button.tooltip(&folder).clicked() {
            let place = serde_json::json!({"cwd":folder,"target":"folder"});
            self.action("workspace.openExternal", place);
        }
    }

    /// What the header says without a conversation, or before anything is known of it.
    fn untitled(&self) -> &'static str {
        if !self.selected.is_empty() {
            "Arco"
        } else if self.product.new_parent().is_some() {
            assets::t("thread.newChild")
        } else {
            assets::t("sidebar.newThread")
        }
    }

    /// The conversation that a control is for, when others beside it have the same control. A
    /// screen reader says it after the name of the control.
    pub(crate) fn told_apart(&self) -> &str {
        if !self.split.many() {
            return "";
        }
        let thread = self.product.thread.as_ref();
        thread.map_or(self.untitled(), |thread| &*self.title_owner(thread).title)
    }

    fn breadcrumb(ui: &mut Ui<'_>, agent: &str, place: Option<(String, f32)>) {
        ui.row().gap(6).pr(6).items_center().children(|ui| {
            let icon = assets::icon(ui, agent, true);
            ui.image(&icon).size(18, 18);
            if let Some((name, widest)) = place {
                let font = cpui::Font::ui(ui.theme().text_size(14.));
                let clipped = ui.font_system().measure(font, &name) > widest + 0.5;
                ui.row().max_w(widest).children(|ui| {
                    let text = ui.text(&name).text_size(14.).muted().truncate();
                    // Only a name cut short repeats itself in a tooltip.
                    if clipped {
                        text.tooltip(&name);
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
    /// `quiet` for the conversations of a split window that do not have the focus.
    fn conversation_title(ui: &mut Ui<'_>, title: &str, quiet: bool) {
        // A title is often the whole first prompt; wrapped, it overflows the 48-pixel
        // header and paints under the timeline, which has no background of its own.
        // Leave the last third of the title slot clear. The project and window
        // actions keep their intrinsic widths even as the pane is resized.
        let shown = ui.row().w_fill().gap(0).items_center().children(|ui| {
            let text = ui.text(title).font_medium();
            let text = text.w(cpui::Sizing::Percent(2. / 3.)).truncate();
            let text = if quiet { text.muted() } else { text };
            text.response()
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
        let theme = ui.theme();
        let share = if theme.is_dark() { 0.055 } else { 0.04 };
        ui.row()
            .h(32)
            .px(2)
            .gap(0)
            .items_center()
            .rounded(10)
            .bg(theme.foreground.alpha(share))
            .children(|ui| self.header_group(ui, compact));
    }

    fn header_group(&mut self, ui: &mut Ui<'_>, compact: bool) {
        if !compact {
            self.header_actions(ui, false);
        }
        let mut theme = ui.theme();
        theme.control_height = HEADER_BUTTON;
        theme.radius = 8.;
        ui.with_theme(theme, |ui| self.header_more(ui, compact));
        #[cfg(windows)]
        self.side_panel_button(ui);
        self.close_split_button(ui);
    }

    fn header_more(&mut self, ui: &mut Ui<'_>, compact: bool) {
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
    }
    fn thread_menu(&mut self, ui: &mut Ui<'_>) {
        let split = assets::icon(ui, "columns-2", false);
        let full = self.split.full();
        if ui
            .menu_item(assets::t("split.new"))
            .icon(&split)
            .disabled(full)
            .clicked()
        {
            self.start_beside();
            return;
        }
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
