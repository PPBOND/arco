use super::{Conversation, Detail, Ui, Value, assets, json, loading_spinner};

impl Conversation {
    pub(crate) fn workspace_sheet_needed(&self, ui: &Ui<'_>) -> bool {
        if self.panel_picker
            || !self.workspace.open
            || self.side_open()
            || self.child.visible()
            || self.product.settings_page.is_some()
        {
            return false;
        }
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let file_drawer = self.workspace.tab == "files" && ui.window_size().0 < 768.;
        #[cfg(windows)]
        let stacked_over_ssh = self.ssh.open
            && ui.window_size().0 - sidebar < 768.
            && (ui.window_size().1 - crate::ssh::FOOTER - self.ssh.shown_height) * 0.58
                < crate::ssh::CHAT_ROOM;
        #[cfg(not(windows))]
        let stacked_over_ssh = false;
        file_drawer || stacked_over_ssh
    }
    pub(crate) fn workspace_sheet(&mut self, ui: &mut Ui<'_>) {
        if !self.workspace_sheet_needed(ui) {
            ui.close_dialog("workspace-inspector");
            self.workspace.sheet_opened = false;
            return;
        }
        if !self.workspace.sheet_opened {
            #[cfg(windows)]
            self.cancel_voice();
            ui.open_dialog("workspace-inspector");
            self.workspace.sheet_opened = true;
        }
        let title = if self.workspace.tab == "files" {
            assets::t("files.title")
        } else {
            "Git"
        };
        let width = ui.window_size().0.min(512.);
        ui.sheet("workspace-inspector")
            .title(title)
            .edge_to_edge()
            .size(width)
            .children(|ui| self.workspace_ui(ui));
        if !self.workspace.open {
            ui.close_dialog("workspace-inspector");
        } else if !ui.is_dialog_open("workspace-inspector") {
            self.workspace.open = false;
            self.workspace.sheet_opened = false;
        }
    }
    pub(crate) fn workspace_ui(&mut self, ui: &mut Ui<'_>) {
        if self.side_open() {
            return;
        }
        ui.global_key("workspace-panel", |ui| self.workspace_inner(ui));
    }
    fn workspace_inner(&mut self, ui: &mut Ui<'_>) {
        // A clipping row keeps its own width whatever it holds, so a row wider than
        // the panel cannot widen the panel, which would widen every split in it
        // again on the next frame.
        ui.row().fill().overflow_hidden().children(|ui| {
            let panel = ui.available_width();
            ui.column()
                .w(panel)
                .h_fill()
                .gap(0)
                .children(|ui| self.workspace_panel(ui));
        });
    }
    fn workspace_panel(&mut self, ui: &mut Ui<'_>) {
        let sidebar = if self.product.prefs["sidebarCollapsed"] == true {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        let caption = if self.workspace.sheet_opened || ui.window_size().0 - sidebar >= 768. {
            crate::chrome::CAPTION_WIDTH
        } else {
            12.
        };
        self.workspace.caption = caption;
        // Web: an open file brings its own header and the tree keeps a short one.
        if !self.workspace.preview_open() {
            if self.workspace.tab == "files" {
                self.files_header(ui, caption);
            } else {
                self.git_header(ui, caption);
            }
            ui.separator();
        }
        // Web PreviewPanel reports a failed read inside the file body instead.
        let read_failed = matches!(self.workspace.detail, Detail::File { .. })
            && self.workspace.file.is_null()
            && self.workspace.image.is_none()
            && !self.file_history_open()
            && !matches!(self.workspace.tab.as_str(), "history" | "graph");
        if !self.workspace.error.is_empty() && !read_failed {
            ui.text(&self.workspace.error)
                .text_sm()
                .w_fill()
                .selectable();
        }
        self.workspace_body(ui);
    }
    // Web FilesPanel: `h-12 ps-4 pe-2`, folder icon, title and an `icon-sm` close.
    fn files_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        ui.row()
            .w_fill()
            .h(48)
            .pl(16)
            .pr(caption.max(8.))
            .items_center()
            .gap(8)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let folder = assets::icon_color_at(ui, "folder", false, muted, 16.);
                ui.image(&folder).size(16, 16);
                ui.text(assets::t("files.title"))
                    .text_size(14.)
                    .font_weight(cpui::FontWeight::MEDIUM)
                    .truncate()
                    .w_fill();
                if assets::button(ui, "x", crate::assets::t("common.close")) {
                    self.workspace.open = false;
                }
            });
    }
    // Web GitChangesWorkspace: `h-12 gap-2 px-3` with the diff icon, the 改动/历史
    // switch, the branch, refresh, the side pane toggle and an `icon` close.
    fn git_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        let room = ui.available_width() - caption;
        let compact = room < 360.;
        ui.row()
            .w_fill()
            .h(48)
            .pl(if compact { 6. } else { 12. })
            .pr(caption.max(12.))
            .items_center()
            .gap(if compact { 4. } else { 8. })
            .overflow_hidden()
            .children(|ui| {
                self.git_tabs(ui, compact, history);
                let refreshing = self.workspace.files.status_pending();
                if refreshing {
                    ui.row().w(28).h(28).center().children(|ui| {
                        ui.spinner().size(16);
                    });
                } else if assets::button(ui, "refresh-cw", assets::t("changes.refresh")) {
                    self.refresh_git();
                }
                let commit = self.workspace.detail.commit_id().is_some();
                if !history || commit {
                    let (icon, label) = match (self.workspace.side_hidden, history) {
                        (false, false) => ("panel-right-close", "changes.hideTree"),
                        (false, true) => ("panel-right-close", "git.hideDetail"),
                        (true, false) => ("panel-right-open", "changes.showTree"),
                        (true, true) => ("panel-right-open", "git.showDetail"),
                    };
                    if assets::button(ui, icon, assets::t(label)) {
                        self.workspace.side_hidden = !self.workspace.side_hidden;
                    }
                }
                let close = assets::icon(ui, "x", false);
                let mut theme = ui.theme();
                theme.muted = assets::color(&assets::current_palette()["accent"]);
                let label = assets::t("common.close");
                if ui.with_theme(theme, |ui| {
                    ui.button(label)
                        .icon(&close)
                        .icon_size(20.)
                        .icon_only()
                        .ghost()
                        .tooltip(label)
                        .clicked()
                }) {
                    self.workspace.open = false;
                }
            });
    }

    fn git_tabs(&mut self, ui: &mut Ui<'_>, compact: bool, history: bool) {
        let muted = ui.theme().muted_foreground;
        if !compact {
            let diff = assets::icon_color_at(ui, "file-diff", false, muted, 16.);
            ui.image(&diff).size(16, 16);
        }
        let mut tab = if history { "history" } else { "changes" };
        let before = tab;
        ui.with_theme(crate::settings::segmented_theme(ui), |ui| {
            ui.segmented(&mut tab)
                .small()
                .aria_label(assets::t("changes.gitTitle"))
                .children(|group| {
                    group.item("changes", assets::t("git.changes"));
                    group.item("history", assets::t("git.history"));
                })
        });
        if tab != before {
            self.show_workspace(tab);
        }
        if !compact && let Some(branch) = self.workspace.status["branch"].as_str() {
            ui.row()
                .gap(4)
                .items_center()
                .min_w(0)
                .w_fill()
                .overflow_hidden()
                .children(|ui| {
                    let icon = assets::icon_color_at(ui, "git-branch", false, muted, 12.);
                    ui.image(&icon).size(12, 12);
                    ui.text(branch)
                        .mono()
                        .text_sm()
                        .muted()
                        .truncate()
                        .w_fill()
                        .tooltip(branch);
                });
        } else {
            ui.spacer();
        }
    }
    pub(super) fn refresh_git(&mut self) {
        self.workspace.error.clear();
        self.refresh_open_workspace();
        if self.workspace.detail.commit_id().is_some() {
            self.reload_detail();
        }
    }
    fn workspace_body(&mut self, ui: &mut Ui<'_>) {
        let history = matches!(self.workspace.tab.as_str(), "history" | "graph");
        self.workspace.tree_width = None;
        self.workspace.preview_width = None;
        if history && self.workspace.detail.commit_id().is_none() {
            self.git_history_ui(ui);
            return;
        }
        // Web history: a commit's file diff takes the list's place and the commit
        // stays in the side pane.
        let commit_diff = history
            && matches!(self.workspace.detail, Detail::CommitDiff(_))
            && !self.workspace.commit.is_null();
        if self.workspace.side_hidden && self.workspace.tab != "files" {
            if history && !commit_diff {
                self.git_history_ui(ui);
            } else {
                self.workspace_details(ui);
            }
            return;
        }
        if self.workspace.tab == "files" && self.workspace.detail == Detail::Empty {
            self.workspace_tree(ui);
            return;
        }
        self.workspace_split(ui, history, commit_diff);
    }

    fn workspace_split(&mut self, ui: &mut Ui<'_>, history: bool, commit_diff: bool) {
        let width = ui.available_width();
        let (key, fallback) = if history {
            ("gitCommitWidth", (width * 0.4).clamp(208., 384.))
        } else if self.workspace.tab == "changes" {
            ("gitTreeWidth", (width * 0.32).clamp(176., 320.))
        } else {
            ("fileTreeWidth", (width * 0.29).clamp(120., 184.))
        };
        let before = self.product.prefs[key]
            .as_f64()
            .map(|v| v as f32)
            .unwrap_or(fallback)
            .clamp(120., (width - 241.).max(120.));
        let mut side = before;
        self.workspace.tree_width = Some(if history { width - before - 1. } else { before });
        if self.workspace.preview_open()
            || matches!(
                self.workspace.detail,
                Detail::WorktreeReview | Detail::CommitDiff(_)
            )
        {
            self.workspace.preview_width = Some(width - before - 1.);
        }
        let (_, divider) = ui
            .resizable(&mut side)
            .size_second()
            .divider_width(1.)
            .resize_on_release()
            .min(120.)
            .min_rest(240.)
            .aria_label(assets::t(if history {
                "drawer.resize"
            } else {
                "files.resizeTree"
            }))
            .first(|ui| {
                if history && !commit_diff {
                    self.workspace_tree(ui);
                } else {
                    self.workspace_details(ui);
                }
            })
            .second_with_response(|ui| {
                if commit_diff {
                    ui.global_key("workspace-commit-pane", |ui| {
                        ui.column().fill().gap(0).children(|ui| self.commit_ui(ui));
                    });
                } else if history {
                    self.workspace_details(ui);
                } else {
                    self.workspace_tree(ui);
                }
            });
        if divider.double_clicked() {
            self.pref(key, Value::Null);
        } else if (side - before).abs() > 0.01 {
            self.pane_pref(key, json!(side.round()));
        }
    }
    fn workspace_details(&mut self, ui: &mut Ui<'_>) {
        ui.global_key("workspace-detail-body", |ui| {
            let details = ui.column().fill().gap(0).overflow_hidden();
            let details = match self.workspace.preview_width {
                Some(width) => details.w(width.max(1.)),
                None => details,
            };
            details.children(|ui| {
                self.file_toolbar(ui);
                // Web: the saved comments sit in a bar above the code, the composer below it.
                self.review_notes_bar(ui);
                match self.workspace.detail {
                    Detail::File { .. } if self.file_history_open() => self.git_history_ui(ui),
                    Detail::File { .. } => {
                        self.file_detail(ui);
                    }
                    Detail::WorktreeReview | Detail::CommitDiff(_) => {
                        if self.workspace.review.is_null() {
                            if self.workspace.error.is_empty() {
                                loading_spinner(ui, 12., 14.);
                            }
                        } else {
                            self.diff_ui(ui);
                        }
                    }
                    Detail::Commit(_) => {
                        if self.workspace.commit.is_null() {
                            if self.workspace.error.is_empty() {
                                loading_spinner(ui, 12., 14.);
                            }
                        } else {
                            self.commit_ui(ui);
                        }
                    }
                    Detail::Empty if self.workspace.tab == "changes" => self.changes_empty_ui(ui),
                    Detail::Empty => {
                        ui.column().fill().center().children(|ui| {
                            ui.text(assets::t("native.selectFileOrCommit")).muted();
                        });
                    }
                }
                self.review_composer(ui);
            });
        });
    }

    fn file_detail(&mut self, ui: &mut Ui<'_>) {
        self.prefetch_blame(ui);
        if let Some(image) = &self.workspace.image {
            // Web: centered in `p-4`, `max-h-[75vh] rounded-lg border`.
            let width = (ui.available_width() - 34.).max(1.);
            let height = ui.window_size().1 * 0.75;
            let border = ui.theme().border;
            ui.scroll()
                .both_axes()
                .fill()
                .p(16)
                .center()
                .children(|ui| {
                    ui.column()
                        .p(1)
                        .rounded(8)
                        .border(1, border)
                        .clip_children()
                        .children(|ui| {
                            if crate::draw_picture(
                                ui,
                                image,
                                self.workspace.actual,
                                height,
                                Some(width),
                            ) {
                                self.workspace.actual = !self.workspace.actual;
                            }
                        });
                });
        } else if self.workspace.file.is_null() {
            if self.workspace.error.is_empty() {
                loading_spinner(ui, 40., 16.);
            } else {
                self.read_failed_ui(ui);
            }
        } else {
            self.source_ui(ui);
        }
    }
    pub(super) fn workspace_tree(&mut self, ui: &mut Ui<'_>) {
        if matches!(self.workspace.tab.as_str(), "history" | "graph") {
            // A fixed width keeps a wide row from pushing the commit pane out of the
            // panel, which would otherwise widen the split on every frame.
            let column = ui.column().h_fill().gap(0);
            let column = match self.workspace.tree_width {
                Some(width) => column.w(width),
                None => column.w_fill(),
            };
            column.children(|ui| self.git_history_ui(ui));
        } else if self.workspace.preview_open() {
            // Web FilesPanel beside an open file: the folder header without close.
            ui.column().w_fill().h_fill().gap(0).children(|ui| {
                let caption = self.workspace.caption.max(8.);
                // The title only shows when the window buttons leave room for it.
                let available = ui.available_width();
                let pane = self
                    .workspace
                    .tree_width
                    .map_or(available, |w| w.min(available));
                let titled = pane - 16. - 16. - 8. - caption >= 48.;
                let show_folder = pane >= caption + 36.;
                ui.row()
                    .w_fill()
                    .h(48)
                    .pl(16)
                    .pr(caption.min((pane - 16.).max(0.)))
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        if !show_folder {
                            return;
                        }
                        let muted = ui.theme().muted_foreground;
                        let folder = assets::icon_color_at(ui, "folder", false, muted, 16.);
                        ui.image(&folder).size(16, 16);
                        if titled {
                            ui.text(assets::t("files.title"))
                                .text_size(14.)
                                .font_weight(cpui::FontWeight::MEDIUM)
                                .truncate()
                                .w_fill();
                        }
                    });
                ui.separator();
                self.workspace_files_ui(ui);
            });
        } else {
            self.workspace_files_ui(ui);
        }
    }
}
