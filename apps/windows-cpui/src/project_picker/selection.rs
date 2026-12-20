use super::*;

impl Conversation {
    pub(super) fn project_home(&self) -> &str {
        self.product
            .host
            .app_info
            .as_ref()
            .map(|info| info.home_dir.as_str())
            .unwrap_or("")
    }

    /// Starts the new conversation in `next`, a project folder or `""` for quick chat.
    pub(crate) fn select_new_cwd(&mut self, next: String) {
        if next == self.product.cwd {
            return;
        }
        #[cfg(windows)]
        self.cancel_voice();
        self.product.cwd = next;
        self.product.composer.request_focus = true;
        self.product.worktrees.draft.project_changed();
        self.pref("lastProject", json!(self.product.cwd));
        let cwd = self.product.cwd.clone();
        if !cwd.is_empty() {
            self.request_worktrees(&cwd);
        }
        self.load_options(false);
    }

    pub(super) fn open_project_picker(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_millis() as i64)
            .unwrap_or_default();
        let days = model::activity_days(&self.product.prefs);
        let state = &mut self.product.worktrees.project_picker;
        state.candidates = candidates(
            &self.product.catalogue.projects,
            self.product.host.app_info.as_ref(),
            &self.product.cwd,
            days,
            now,
        );
        state.query.clear();
        state.input = None;
        state.built = None;
        state.active = None;
        state.focus = true;
        state.pointer = None;
        state.open = true;
    }

    /// The tray's left side: a new conversation picks its project and worktree, an open one
    /// shows where it runs.
    pub(crate) fn place_controls(&mut self, ui: &mut Ui<'_>, new: bool, max_width: f32) {
        let creating = new && self.product.worktrees.draft.creating;
        ui.row()
            .w_fill()
            .max_w(max_width)
            .gap(4)
            .flex_wrap()
            .items_center()
            .disabled(creating)
            .children(|ui| {
                if new && self.product.new_parent().is_some() {
                    self.agent_picker(ui);
                    ui.text(&self.product.cwd)
                        .muted()
                        .text_size(12.)
                        .truncate()
                        .w_fill();
                } else if new {
                    let available = ui.available_width();
                    let used = self.project_picker(ui, available);
                    self.worktree_controls(ui, (available - used - 4.).max(0.), available);
                    self.agent_picker(ui);
                } else {
                    self.thread_place(ui, max_width);
                }
            });
    }

    /// The open conversation's project and branch, drawn as a new conversation's triggers. The
    /// project's menu shows its files or hands the folder to outside tools; the branch's shows
    /// its history and changes. Neither moves the conversation: its agent runs in that folder.
    fn thread_place(&mut self, ui: &mut Ui<'_>, max_width: f32) {
        let Some(cwd) = self.product.thread.as_ref().and_then(|t| t.cwd.clone()) else {
            return;
        };
        if cwd.is_empty() {
            return;
        }
        self.ensure_worktrees(&cwd);
        let key = path_key(&cwd);
        let branch = self
            .product
            .worktrees
            .cache
            .current(&key)
            .and_then(|worktree| worktree.branch.clone());
        let name = self
            .project_by_key(&key)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| basename(&cwd).to_owned());
        let look = look(ui);
        let size = ui.theme().text_size(13.);
        let medium = Font::ui(size).weight(FontWeight::MEDIUM);
        let label_room = (ui.available_width().min(max_width) - PLACE_CHROME).max(0.);
        let fonts = ui.font_system();
        let name_width = (fonts.measure(medium, &name).ceil() + 1.)
            .min(PROJECT_NAME_MAX)
            .min(label_room);
        let branch_width = branch.as_deref().map(|branch| {
            (fonts.measure(Font::ui(size), branch).ceil() + 1.)
                .min(BRANCH_NAME_MAX)
                .min(label_room)
        });
        let mut action = None;
        Self::project_actions(ui, &look, &name, name_width, medium, &mut action);
        if let (Some(branch), Some(width)) = (&branch, branch_width) {
            self.branch_actions(ui, &look, &cwd, branch, width, &mut action);
        }
        let target = |target: &str| json!({"cwd":cwd,"target":target});
        match action {
            Some(PlaceAction::Files) => self.show_workspace("files"),
            Some(PlaceAction::History) => self.show_workspace("history"),
            Some(PlaceAction::Changes) => self.show_workspace("changes"),
            Some(PlaceAction::Folder) => self.action("workspace.openExternal", target("folder")),
            Some(PlaceAction::Editor) => self.action("workspace.openExternal", target("editor")),
            Some(PlaceAction::Terminal) => {
                self.action("workspace.openExternal", target("terminal"))
            }
            Some(PlaceAction::CopyPath) => ui.copy_text(cwd.clone()),
            None => {}
        }
    }

    fn project_actions(
        ui: &mut Ui<'_>,
        look: &Look,
        name: &str,
        name_width: f32,
        medium: Font,
        action: &mut Option<PlaceAction>,
    ) {
        let project = place_trigger(ui, look, assets::t("composer.project"), name_width, |ui| {
            assets::project_folder(ui, 14.);
            ui.text(name)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(name_width);
        });
        assets::tooltip_if_clipped(ui, &project, name, medium, name_width);
        place_menu(
            ui,
            look,
            &project,
            &[
                ("file-search", "files.title", PlaceAction::Files),
                ("folder-open", "open.folder", PlaceAction::Folder),
                ("code", "open.editor", PlaceAction::Editor),
                ("terminal", "open.terminal", PlaceAction::Terminal),
                ("copy", "open.copyPath", PlaceAction::CopyPath),
            ],
            action,
        );
    }

    fn branch_actions(
        &mut self,
        ui: &mut Ui<'_>,
        look: &Look,
        cwd: &str,
        branch: &str,
        width: f32,
        action: &mut Option<PlaceAction>,
    ) {
        let size = ui.theme().text_size(13.);
        let trigger = place_trigger(ui, look, branch, width, |ui| {
            let icon = assets::icon_color_at(ui, "git-branch", false, look.muted, 14.);
            ui.image(&icon).size(14, 14);
            ui.text(branch)
                .text_size(13.)
                .text_color(look.muted)
                .truncate()
                .w(width);
        });
        assets::tooltip_if_clipped(ui, &trigger, branch, Font::ui(size), width);
        if self
            .product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| !info.remote_client)
        {
            branch_panel::show(self, ui, &trigger, cwd, branch);
        } else {
            place_menu(
                ui,
                look,
                &trigger,
                &[
                    ("history", "git.history", PlaceAction::History),
                    ("git-diff", "changes.title", PlaceAction::Changes),
                ],
                action,
            );
        }
    }
}
