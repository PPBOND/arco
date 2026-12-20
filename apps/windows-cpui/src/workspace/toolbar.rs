use super::{
    Conversation, Detail, Ui, assets, back_button, diff_legend, format_bytes, json, repo_file_path,
};

impl Conversation {
    // Web GitChangesWorkspace diff header: `h-8 ps-3 pe-1.5`, the path, the
    // before/after legend (hidden below 26rem) and the open-in-editor button.
    // Web CommitFileDiff: `h-8 border-b px-1.5 gap-1.5` with back, the path, the
    // legend once rows arrive and the short commit id.
    fn commit_diff_header(&mut self, ui: &mut Ui<'_>, id: &str) {
        let path = self.workspace.path.clone();
        let rows = self.workspace.review["rows"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty());
        let wide = rows && ui.available_width() >= 416.;
        let mut back = false;
        ui.row()
            .w_fill()
            .h(32)
            .px(6)
            .gap(6)
            .items_center()
            .children(|ui| {
                back = back_button(ui);
                ui.text(&path)
                    .mono()
                    .text_sm()
                    .truncate()
                    .w_fill()
                    .tooltip(&path);
                if wide {
                    diff_legend(ui);
                }
                ui.text(id.get(..7).unwrap_or(id))
                    .mono()
                    .text_size(11.)
                    .muted()
                    .tooltip(id);
            });
        ui.separator();
        if back {
            self.back_detail();
        }
    }
    fn diff_file_header(&mut self, ui: &mut Ui<'_>) {
        let path = self.workspace.path.clone();
        let root = self.workspace.status["root"]
            .as_str()
            .unwrap_or(&self.workspace.cwd)
            .to_owned();
        let deleted = self.workspace.status["files"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|file| file["path"] == path.as_str() && file["status"] == "deleted");
        let wide = ui.available_width() >= 416.;
        let palette = assets::current_palette();
        ui.row()
            .w_fill()
            .h(32)
            .pl(12)
            .pr(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(&path)
                    .mono()
                    .text_sm()
                    .truncate()
                    .w_fill()
                    .tooltip(&path);
                if wide {
                    diff_legend(ui);
                }
                if !deleted {
                    let label = assets::t("open.editor");
                    let muted = ui.theme().muted_foreground;
                    let icon =
                        assets::icon_color_at(ui, "square-arrow-out-up-right", false, muted, 12.);
                    let mut theme = ui.theme();
                    theme.control_height_sm = 20.;
                    theme.muted = assets::color(&palette["accent"]);
                    let clicked = ui.with_theme(theme, |ui| {
                        ui.button(label)
                            .icon(&icon)
                            .icon_only()
                            .icon_size(12.)
                            .ghost()
                            .small()
                            .w(20)
                            .tooltip(label)
                            .clicked()
                    });
                    if clicked {
                        let full = crate::review::path(&root, &path);
                        self.action(
                            "workspace.openExternal",
                            json!({"cwd":root,"path":full,"target":"editor"}),
                        );
                    }
                }
            });
        ui.separator();
    }
    pub(super) fn file_toolbar(&mut self, ui: &mut Ui<'_>) {
        if self.workspace.detail == Detail::Empty || self.workspace.preview_open() {
            return;
        }
        if self.workspace.detail == Detail::WorktreeReview && self.workspace.tab == "changes" {
            self.diff_file_header(ui);
            return;
        }
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        match &self.workspace.detail {
            // Web history keeps the list beside a commit, so its detail has no header.
            Detail::Commit(_) if history => return,
            Detail::CommitDiff(id) if history => {
                let id = id.clone();
                self.commit_diff_header(ui, &id);
                return;
            }
            _ => {}
        }
        let detail = self.workspace.detail.clone();
        // Web CommitFileDiff / commit detail: `h-8 px-1.5` with an xs back button.
        ui.row()
            .w_fill()
            .h(32)
            .px(6)
            .items_center()
            .gap(6)
            .children(|ui| {
                if back_button(ui) {
                    self.back_detail();
                    return;
                }
                self.detail_caption(ui, &detail);
                self.detail_switches(ui, &detail);
                if assets::button(ui, "refresh-cw", crate::assets::t("git.reload")) {
                    self.reload_detail();
                }
                if !matches!(detail, Detail::Commit(_)) {
                    self.detail_menu(ui);
                }
            });
        ui.separator();
    }

    fn detail_caption(&self, ui: &mut Ui<'_>, detail: &Detail) {
        match detail {
            Detail::Commit(id) => {
                ui.text(id.get(..7).unwrap_or(id))
                    .mono()
                    .text_sm()
                    .truncate()
                    .w_fill()
                    .tooltip(id);
            }
            _ => {
                ui.text(&self.workspace.path)
                    .text_sm()
                    .font_weight(cpui::FontWeight::MEDIUM)
                    .truncate()
                    .w_fill();
            }
        }
    }
    fn detail_switches(&mut self, ui: &mut Ui<'_>, detail: &Detail) {
        if matches!(detail, Detail::File { .. }) && self.workspace.image.is_some() {
            if ui
                .button(if self.workspace.actual {
                    assets::t("native.fitImage")
                } else {
                    "100%"
                })
                .ghost()
                .small()
                .clicked()
            {
                self.workspace.actual = !self.workspace.actual;
            }
        } else if matches!(detail, Detail::File { .. } | Detail::WorktreeReview) {
            if matches!(detail, Detail::File { .. })
                && ui
                    .button(if self.workspace.source {
                        assets::t("preview.rendered")
                    } else {
                        assets::t("preview.source")
                    })
                    .ghost()
                    .small()
                    .clicked()
            {
                self.workspace.source = !self.workspace.source;
            }
            if ui
                .button(assets::t("git.fileHistory"))
                .ghost()
                .small()
                .disabled(self.workspace.repo_file_path().is_none())
                .clicked()
            {
                self.workspace.tab = "history".into();
                self.history(true);
            }
            if let Detail::File { blame } = detail {
                self.blame_switch(ui, *blame);
            }
        }
    }
    fn blame_switch(&mut self, ui: &mut Ui<'_>, blame: bool) {
        let mut next = blame;
        if ui
            .toggle(&mut next, assets::t("git.blame"))
            .small()
            .disabled(
                !self.workspace.file["review"].is_object()
                    || self.workspace.repo_file_path().is_none(),
            )
            .changed()
        {
            self.workspace.detail = Detail::File { blame: !blame };
            self.workspace.blame.reset();
            if !blame {
                self.workspace.source = true;
                self.request_blame();
            }
        }
    }

    fn detail_menu(&mut self, ui: &mut Ui<'_>) {
        let more_icon = assets::icon(ui, "ellipsis", false);
        let more = ui
            .button(assets::t("thread.more"))
            .icon(&more_icon)
            .icon_only()
            .ghost()
            .small()
            .tooltip(assets::t("thread.more"))
            .response();
        ui.dropdown_menu(&more).children(|ui| {
            let (cwd, full, editable) = self.open_target();
            if ui.menu_item(assets::t("open.copyFilePath")).clicked() {
                ui.copy_text(&full);
            }
            if !self.local_file_manager() && self.product.host.app_info.is_some() {
                if ui
                    .menu_item(self.download_label())
                    .disabled(self.workspace.path.is_empty())
                    .clicked()
                {
                    self.download_file(ui, &cwd, &full);
                }
                return;
            }
            if ui
                .menu_item(assets::t("open.editor"))
                .disabled(!editable)
                .clicked()
            {
                self.open_external(&cwd, &full, "editor");
            }
            if ui
                .menu_item(assets::t("open.reveal"))
                .disabled(self.workspace.path.is_empty())
                .clicked()
            {
                self.open_external(&cwd, &full, "folder");
            }
        });
    }
    /// The folder, full path and whether an editor may open the current file.
    fn open_target(&self) -> (String, String, bool) {
        let file = matches!(self.workspace.detail, Detail::File { .. });
        let mut cwd = if file {
            self.workspace.cwd.clone()
        } else {
            self.workspace.status["root"]
                .as_str()
                .unwrap_or(&self.workspace.cwd)
                .to_owned()
        };
        let path = if file {
            self.workspace.file["resolvedPath"]
                .as_str()
                .unwrap_or(&self.workspace.path)
                .to_owned()
        } else {
            self.workspace.path.clone()
        };
        let full = crate::review::path(&cwd, &path);
        if file
            && repo_file_path(&cwd, &cwd, &full).is_none()
            && let Some(parent) = std::path::Path::new(&full).parent()
        {
            cwd = parent.to_string_lossy().into_owned();
        }
        let executable = path.rsplit('.').next().is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "exe"
                    | "msi"
                    | "dll"
                    | "dmg"
                    | "appimage"
                    | "so"
                    | "dylib"
                    | "pkg"
                    | "deb"
                    | "rpm"
                    | "iso"
            )
        });
        (cwd, full, !executable && !path.is_empty())
    }
    fn open_external(&mut self, cwd: &str, full: &str, target: &str) {
        self.action(
            "workspace.openExternal",
            json!({"cwd":cwd,"path":full,"target":target}),
        );
    }
    pub(super) fn toggle_blame(&mut self) {
        let Detail::File { blame } = self.workspace.detail else {
            return;
        };
        self.workspace.detail = Detail::File { blame: !blame };
        self.workspace.blame.reset();
        self.workspace.preview_history = None;
        if !blame {
            self.workspace.source = true;
            self.request_blame();
        }
    }
    pub(super) fn toggle_file_history(&mut self) {
        if self.file_history_open() {
            self.workspace.preview_history = None;
        } else {
            if self.workspace.detail == (Detail::File { blame: true }) {
                self.workspace.detail = Detail::File { blame: false };
                self.workspace.blame.reset();
            }
            self.workspace.preview_history = Some(self.workspace.path.clone());
            self.history(true);
        }
    }
    pub(super) fn file_history_open(&self) -> bool {
        // History and blame replace each other, as in the web preview.
        self.workspace.detail == (Detail::File { blame: false })
            && self.workspace.preview_history.as_ref() == Some(&self.workspace.path)
    }
    pub(super) fn preview_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        let room = (ui.available_width() - caption).max(0.);
        let repo = self.workspace.repo_file_path().is_some();
        let text = self.workspace.file["content"]["kind"] == "text";
        let markdown = self.workspace.file["content"]["language"] == "markdown";
        let wide = room >= 554. && !markdown;
        let show_size = room >= 420.;
        let blame = self.workspace.detail == (Detail::File { blame: true });
        let history = self.file_history_open();
        let can_blame = repo && text && self.workspace.file["review"].is_object();
        let (cwd, full, editable) = self.open_target();
        ui.row()
            .w(room)
            .h(48)
            .pl(8)
            .pr(6)
            .gap(4)
            .items_center()
            .overflow_hidden()
            .children(|ui| {
                if assets::button(ui, "arrow-left", assets::t("files.back")) {
                    self.back_detail();
                    return;
                }
                self.preview_title(ui, &full, show_size);
                self.preview_modes(ui, (wide, repo, can_blame), markdown && !blame && !history);
                #[cfg(windows)]
                self.page_button(ui, &full);
                if wide {
                    self.preview_shortcuts(ui, &cwd, &full, editable);
                } else {
                    let more_icon = assets::icon(ui, "ellipsis", false);
                    let more = ui
                        .button(assets::t("thread.more"))
                        .icon(&more_icon)
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(assets::t("thread.more"))
                        .response();
                    ui.dropdown_menu(&more).children(|ui| {
                        self.preview_menu(ui, (repo, can_blame), (&cwd, &full, editable));
                    });
                }
                if assets::button(ui, "x", assets::t("common.close")) {
                    self.workspace.open = false;
                }
            });
        ui.separator();
    }

    fn preview_shortcuts(&mut self, ui: &mut Ui<'_>, cwd: &str, full: &str, editable: bool) {
        let remote = !self.local_file_manager() && self.product.host.app_info.is_some();
        if remote {
            if assets::button(ui, "download", self.download_label()) {
                self.download_file(ui, cwd, full);
            }
        } else if assets::button(ui, "folder-open", assets::t("open.reveal")) {
            self.open_external(cwd, full, "folder");
        }
        if !remote && editable && assets::button(ui, "code", assets::t("open.editor")) {
            self.open_external(cwd, full, "editor");
        }
        if assets::button(ui, "copy", assets::t("open.copyFilePath")) {
            ui.copy_text(full);
        }
    }

    fn preview_title(&self, ui: &mut Ui<'_>, full: &str, show_size: bool) {
        let name = self
            .workspace
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.workspace.path);
        let bytes = self.workspace.file["sizeBytes"].as_u64().map(format_bytes);
        let tooltip: std::borrow::Cow<'_, str> = match &bytes {
            Some(size) if !show_size => format!("{full} · {size}").into(),
            _ => full.into(),
        };
        ui.text(name)
            .text_size(13.)
            .font_weight(cpui::FontWeight::MEDIUM)
            .w_fill()
            .truncate()
            .tooltip(tooltip.as_ref());
        if show_size && let Some(size) = bytes {
            let badge = ui.theme().muted;
            let font = cpui::Font::ui(ui.theme().text_size(11.));
            let width = ui.font_system().measure(font, &size).ceil() + 14.;
            ui.row()
                .w(width)
                .px(6)
                .py(2)
                .rounded(6)
                .bg(badge)
                .children(|ui| {
                    ui.text(&size).text_size(11.).muted().truncate();
                });
        }
    }
    fn preview_modes(
        &mut self,
        ui: &mut Ui<'_>,
        (wide, repo, can_blame): (bool, bool, bool),
        show_markdown: bool,
    ) {
        if wide && repo && assets::button(ui, "history", assets::t("git.fileHistory")) {
            self.toggle_file_history();
        }
        if wide && can_blame && assets::button(ui, "git-commit-horizontal", assets::t("git.blame"))
        {
            self.toggle_blame();
        }
        if show_markdown {
            let (icon, label) = if self.workspace.source {
                ("eye", "preview.rendered")
            } else {
                ("align-left", "preview.source")
            };
            if assets::button(ui, icon, assets::t(label)) {
                self.workspace.source = !self.workspace.source;
            }
        }
    }
    fn preview_menu(
        &mut self,
        ui: &mut Ui<'_>,
        (repo, can_blame): (bool, bool),
        (cwd, full, editable): (&str, &str, bool),
    ) {
        let history_icon = assets::icon(ui, "history", false);
        let blame_icon = assets::icon(ui, "git-commit-horizontal", false);
        let remote = !self.local_file_manager() && self.product.host.app_info.is_some();
        let folder_icon = assets::icon(ui, if remote { "download" } else { "folder-open" }, false);
        let editor_icon = assets::icon(ui, "code", false);
        let copy_icon = assets::icon(ui, "copy", false);
        if repo
            && ui
                .menu_item(assets::t("git.fileHistory"))
                .icon(&history_icon)
                .clicked()
        {
            self.toggle_file_history();
        }
        if can_blame
            && ui
                .menu_item(assets::t("git.blame"))
                .icon(&blame_icon)
                .clicked()
        {
            self.toggle_blame();
        }
        if ui
            .menu_item(if remote {
                self.download_label()
            } else {
                assets::t("open.reveal")
            })
            .icon(&folder_icon)
            .clicked()
        {
            if remote {
                self.download_file(ui, cwd, full);
            } else {
                self.open_external(cwd, full, "folder");
            }
        }
        if !remote
            && editable
            && ui
                .menu_item(assets::t("open.editor"))
                .icon(&editor_icon)
                .clicked()
        {
            self.open_external(cwd, full, "editor");
        }
        if ui
            .menu_item(assets::t("open.copyFilePath"))
            .icon(&copy_icon)
            .clicked()
        {
            ui.copy_text(full);
        }
    }
}
