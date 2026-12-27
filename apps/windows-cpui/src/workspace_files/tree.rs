use super::*;
use crate::application::WorkspaceRequest;

impl Conversation {
    pub(super) fn files_search_ui(&mut self, ui: &mut Ui<'_>) {
        let browser = &mut self.workspace.files;
        let mut open = Self::search_keys(ui, browser);
        let shortcut = !matches!(self.workspace.detail, Detail::File { .. });
        let bar = Self::search_bar(ui, browser, shortcut);
        let refresh = Self::search_context(ui, browser, &bar);
        let (changed, request) = Self::search_request(ui, browser);
        if changed {
            open = None;
        }
        if let Some(read) = request {
            let Read::Search { query, .. } = &read else {
                unreachable!()
            };
            self.rpc(
                "fs.find",
                json!({"cwd":self.workspace.cwd,"query":query,"limit":100,"filesOnly":true}),
                Pending::Workspace(WorkspaceRequest::WorkspaceFiles {
                    cwd: self.workspace.cwd.clone(),
                    read,
                }),
            );
        }
        if let Some(path) = open {
            self.files_open(path, None);
        }
        if refresh {
            self.workspace_files_start();
        }
    }

    fn search_keys(ui: &mut Ui<'_>, browser: &mut Browser) -> Option<String> {
        let mut open = None;
        if browser.search_focused
            && ui.input().preedit.is_empty()
            && !browser.search_paths.is_empty()
            && browser.search_ready
        {
            if ui.take_key(cpui::Key::Down) {
                browser.active = (browser.active + 1).min(browser.search_paths.len() - 1);
                browser.top = Some(browser.active.saturating_sub(2));
            }
            if ui.take_key(cpui::Key::Up) {
                browser.active = browser.active.saturating_sub(1);
                browser.top = Some(browser.active.saturating_sub(2));
            }
            if ui.take_key(cpui::Key::Enter) {
                open = browser.search_paths.get(browser.active).cloned();
            }
        }
        open
    }
    fn search_bar(ui: &mut Ui<'_>, browser: &mut Browser, shortcut: bool) -> cpui::Response {
        // Web: a search icon, an unframed `text-sm` input and the Ctrl+P hint while
        // no file is open.
        let (_, bar) = ui
            .row()
            .w_fill()
            .gap(8)
            .items_center()
            .children_with_response(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "search", false, muted, 16.);
                ui.image(&icon).size(16, 16);
                let response = ui
                    .text_input(&mut browser.query)
                    .unframed()
                    .max_length(256)
                    .w_fill()
                    .placeholder(assets::t("files.find"))
                    .aria_label(assets::t("files.find"))
                    .response();
                browser.search_focused = response.focused();
                if browser.focus_search {
                    ui.focus(&response);
                    browser.focus_search = false;
                }
                if !browser.query.is_empty() {
                    // Web has no clear button; at 20px it fits the row without growing it.
                    let mut theme = ui.theme();
                    theme.control_height_sm = 20.;
                    if ui.with_theme(theme, |ui| {
                        assets::button(ui, "x", assets::t("common.close"))
                    }) {
                        browser.query.clear();
                        ui.focus(&response);
                    }
                } else if shortcut {
                    ui.text("Ctrl+P").mono().text_size(11.).muted();
                }
            });
        bar
    }
    fn search_context(ui: &mut Ui<'_>, browser: &mut Browser, bar: &cpui::Response) -> bool {
        let mut refresh = false;
        ui.context_menu(bar).children(|ui| {
            if assets::context_action(ui, "refresh-cw", assets::t("changes.refresh"), true, false) {
                refresh = true;
            }
            if assets::context_action(ui, "folder", assets::t("files.title"), true, false) {
                browser.expanded.clear();
                browser.expanded.insert(String::new());
                browser.query.clear();
                browser.dirty = true;
                browser.top = Some(0);
            }
        });
        refresh
    }
    fn search_request(ui: &mut Ui<'_>, browser: &mut Browser) -> (bool, Option<Read>) {
        let changed = browser.query.trim() != browser.term;
        let term = browser.query.trim();
        if changed {
            term.clone_into(&mut browser.term);
            browser.serial += 1;
            browser.search_serial = None;
            browser.search_ready = false;
            browser.search_paths.clear();
            browser.search_error.clear();
            browser.active = 0;
            browser.top = Some(0);
            browser.due =
                (!browser.term.is_empty()).then(|| Instant::now() + Duration::from_millis(45));
        }
        let request = if browser.due.is_some_and(|due| Instant::now() >= due) {
            browser.due = None;
            browser.serial += 1;
            browser.search_serial = Some(browser.serial);
            Some(Read::Search {
                epoch: browser.epoch,
                generation: browser.generation,
                serial: browser.serial,
                query: browser.term.clone(),
            })
        } else {
            None
        };
        if let Some(due) = browser.due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        (changed, request)
    }

    pub(super) fn files_search_results(&mut self, ui: &mut Ui<'_>) {
        let browser = &mut self.workspace.files;
        // Web: a centered 16px spinner (`mx-auto my-4`), and `px-2 py-4 text-xs` messages.
        if !browser.search_ready {
            ui.row().w_fill().py(16).justify_center().children(|ui| {
                crate::activity::loading(ui, 16.);
            });
        }
        if !browser.search_error.is_empty() {
            let error = assets::color(&assets::current_palette()["destructiveForeground"]);
            ui.column().w_fill().px(8).py(16).gap(8).children(|ui| {
                ui.text(&browser.search_error)
                    .text_sm()
                    .text_color(error)
                    .w_fill()
                    .selectable();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    browser.search_error.clear();
                    browser.search_ready = false;
                    browser.due = Some(Instant::now());
                }
            });
        } else if browser.search_ready && browser.search_paths.is_empty() {
            ui.row().w_fill().px(8).py(16).children(|ui| {
                ui.text(assets::t("files.noMatches"))
                    .text_sm()
                    .muted()
                    .w_fill();
            });
        }
        let top = browser.top.take();
        let mut open = None;
        let list = ui
            .list(browser.search_paths.len())
            .row_height(48)
            .fill()
            .row_key(|index| &browser.search_paths[index])
            .show(|ui, index| {
                let path = &browser.search_paths[index];
                if file_result(ui, path, &browser.term, browser.active == index).clicked() {
                    open = Some(path.clone());
                }
            });
        if let Some(top) = top {
            ui.set_top_row(&list, top, 0.);
        }
        if let Some(path) = open {
            self.files_open(path, None);
        }
    }

    pub(super) fn files_tree_rows(&mut self, ui: &mut Ui<'_>, changes: bool) {
        let browser = &self.workspace.files;
        let rows = if changes {
            &browser.changes.rows
        } else {
            &browser.rows
        };
        let mut action = None;
        let mut movement = None;
        let mut focused = false;
        let focus = browser.focus_row;
        let top = if changes {
            browser.changes.top
        } else {
            browser.top
        };
        let list = ui
            .list(rows.len())
            .estimated_row_height(if changes { 28 } else { 32 })
            .fill()
            .row_key(|index| (&rows[index].path, row_kind(&rows[index].kind)))
            .show(|ui, index| {
                let row = &rows[index];
                let response = Self::tree_entry(ui, browser, row, changes);
                if response.clicked() {
                    action = Some(row.clone());
                }
                if focus == Some(index) {
                    ui.focus(&response);
                    ui.scroll_into_view(&response);
                    focused = true;
                }
                if ui.is_focused(&response) && ui.input().preedit.is_empty() {
                    Self::tree_keys(
                        ui,
                        browser,
                        rows,
                        index,
                        changes,
                        &mut action,
                        &mut movement,
                    );
                }
            });
        if let Some(top) = top {
            ui.set_top_row(&list, top, 0.);
        }
        self.tree_focus(ui, changes, focused, movement);
        if let Some(row) = action {
            self.activate_file_row(row, changes);
        }
    }

    fn tree_entry(ui: &mut Ui<'_>, browser: &Browser, row: &Row, changes: bool) -> cpui::Response {
        let change = row
            .change
            .and_then(|index| browser.changes.files.get(index));
        file_row(
            ui,
            row,
            selected_path(&browser.selected, &row.path),
            change,
            changes,
        )
    }

    fn tree_keys(
        ui: &mut Ui<'_>,
        browser: &Browser,
        rows: &[Row],
        index: usize,
        changes: bool,
        action: &mut Option<Row>,
        movement: &mut Option<usize>,
    ) {
        let row = &rows[index];
        if ui.take_key(cpui::Key::Down) {
            *movement = (index + 1..rows.len()).find(|index| actionable(&rows[*index]));
        }
        if ui.take_key(cpui::Key::Up) {
            *movement = (0..index).rev().find(|index| actionable(&rows[*index]));
        }
        if ui.take_key(cpui::Key::Home) {
            *movement = rows.iter().position(actionable);
        }
        if ui.take_key(cpui::Key::End) {
            *movement = rows.iter().rposition(actionable);
        }
        if ui.take_key(cpui::Key::Right)
            && let Kind::Directory { open } = row.kind
        {
            if open {
                *movement = rows
                    .get(index + 1)
                    .filter(|next| next.depth > row.depth && actionable(next))
                    .map(|_| index + 1);
            } else {
                *action = Some(row.clone());
            }
        }
        if ui.take_key(cpui::Key::Left) {
            if matches!(row.kind, Kind::Directory { open: true }) {
                *action = Some(row.clone());
            } else {
                *movement = if changes {
                    browser.changes.parents[index]
                } else {
                    browser.parents[index]
                };
            }
        }
    }
    fn tree_focus(
        &mut self,
        ui: &mut Ui<'_>,
        changes: bool,
        focused: bool,
        movement: Option<usize>,
    ) {
        if changes {
            self.workspace.files.changes.top = None;
        } else {
            self.workspace.files.top = None;
        }
        if focused {
            self.workspace.files.focus_row = None;
        }
        if let Some(index) = movement {
            self.workspace.files.focus_row = Some(index);
            let top = Some(index.saturating_sub(2));
            if changes {
                self.workspace.files.changes.top = top;
            } else {
                self.workspace.files.top = top;
            }
            ui.request_repaint_after(Duration::ZERO);
        }
    }
    fn activate_file_row(&mut self, row: Row, changes: bool) {
        match row.kind {
            Kind::Directory { open } => {
                let browser = &mut self.workspace.files;
                let folders = if changes {
                    &mut browser.changes.open
                } else {
                    &mut browser.expanded
                };
                if open {
                    folders.remove(&row.path);
                } else {
                    folders.insert(row.path.clone());
                }
                if changes {
                    browser.changes.dirty = true;
                } else {
                    browser.clock += 1;
                    if let Some(dir) = browser.dirs.get_mut(&row.path) {
                        dir.used = browser.clock;
                    }
                    browser.dirty = true;
                    browser.prune();
                }
            }
            Kind::File => {
                let old = row
                    .change
                    .and_then(|index| self.workspace.files.changes.files.get(index))
                    .and_then(|file| file.old_path.clone());
                self.files_open(row.path, if changes { Some(old) } else { None });
            }
            Kind::More => {
                if let Some(dir) = self.workspace.files.dirs.get_mut(&row.path) {
                    dir.limit = dir.limit.saturating_add(PAGE);
                    self.workspace.files.dirty = true;
                }
            }
            Kind::Error => {
                if let Some(dir) = self.workspace.files.dirs.get_mut(&row.path) {
                    dir.error.clear();
                    dir.loaded = false;
                    self.workspace.files.dirty = true;
                }
            }
            _ => {}
        }
    }

    pub(super) fn files_open(&mut self, path: String, change: Option<Option<String>>) {
        self.workspace.files.query.clear();
        self.workspace.files.term.clear();
        self.workspace.files.due = None;
        self.workspace.files.search_serial = None;
        self.workspace.files.search_ready = false;
        self.workspace.files.search_paths.clear();
        self.workspace.files.reveal(&path);
        if let Some(old) = change {
            self.read_diff(path, old, None);
        } else {
            self.read_file(path);
        }
    }
}
