use super::*;
use crate::instance::ScopedKey;
#[path = "history/entries.rs"]
mod entries;
#[derive(Default)]
struct Navigation {
    first: Option<usize>,
    end: usize,
    picked: Option<(String, Option<u16>)>,
    move_to: Option<usize>,
    focused: bool,
    retry_row: bool,
}
struct HistoryLayout {
    row_width: f32,
    graph: bool,
    shown: Lanes,
    count: usize,
    now: i64,
}

impl Conversation {
    pub(crate) fn commit_found(&mut self, value: Value) {
        self.workspace.find_pending = false;
        if self.workspace.find_epoch != self.workspace.detail_revision {
            return;
        }
        let Some(id) = value["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        else {
            self.workspace.find_error = "The commit response has no identifier.".into();
            return;
        };
        if let Some(target) = self.workspace.file_target() {
            self.workspace.origin = Some(target);
        }
        self.workspace
            .begin_detail(Detail::Commit(id), String::new(), None);
        self.workspace.commit = value;
    }

    pub(super) fn log_page(&mut self, start: usize, lanes: Lanes) {
        let mut params = self.workspace.log_params(start);
        params.lane_start = Some(lanes.start);
        params.lane_count = Some(lanes.count);
        self.workspace_fetch("workspace.gitLog", json!(params), "workspace:log");
    }

    pub(crate) fn git_history_ui(&mut self, ui: &mut Ui<'_>) {
        ui.scoped_key("git-history-body", |ui| self.git_history_body(ui));
    }

    pub(super) fn git_history_body(&mut self, ui: &mut Ui<'_>) {
        let graph = self.workspace.history_path.is_none();
        let available = ui.available_width();
        let bar = match self.workspace.tree_width {
            Some(width) if matches!(self.workspace.tab.as_str(), "history" | "graph") => {
                width.min(available)
            }
            _ => available,
        };
        self.history_toolbar(ui, graph, bar);
        let (fit, shown) = self.visible_lanes(ui, graph, bar);
        let count = self.workspace.log.count();
        if self.empty_history(ui, count, shown) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
        let layout = HistoryLayout {
            row_width: bar,
            graph,
            shown,
            count,
            now,
        };
        let nav = self.history_entries(ui, &layout, fit);
        self.apply_navigation(ui, nav, graph, fit, shown);
    }

    fn history_toolbar(&mut self, ui: &mut Ui<'_>, graph: bool, bar: f32) {
        let mut scope = self.workspace.log.scope;
        let mut find = false;
        let wide = bar >= 480.;
        let (count_text, stacked, finder) = self.history_controls(ui, bar, wide, graph);
        if stacked {
            ui.row()
                .w_fill()
                .px(12)
                .pt(6)
                .children(|ui| Self::scope_switch(ui, &mut scope));
        }
        // Web: one `border-b px-3 py-1.5 text-xs` toolbar with the scope switch, the
        // commit finder (`max-w-56 basis-32`) and the commit count on the right.
        ui.row()
            .w_fill()
            .px(12)
            .py(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                if let Some(path) = &self.workspace.history_path {
                    let icon = assets::icon_color_at(ui, "history", false, muted, 14.);
                    ui.image(&icon).size(14, 14);
                    ui.text(path)
                        .text_sm()
                        .mono()
                        .muted()
                        .truncate()
                        .w_fill()
                        .tooltip(path);
                } else {
                    if !stacked {
                        Self::scope_switch(ui, &mut scope);
                    }
                    find = self.commit_finder(ui, finder, stacked);
                }
                if let Some(count) = &count_text
                    && (wide || self.workspace.history_path.is_some())
                {
                    ui.text(count).text_sm().muted();
                }
            });
        self.apply_history_controls(ui, graph, scope, find);
    }
    fn scope_switch(ui: &mut Ui<'_>, scope: &mut GitLogScope) {
        ui.with_theme(crate::settings::segmented_theme(ui), |ui| {
            ui.segmented(scope)
                .small()
                .aria_label(assets::t("git.scope"))
                .children(|group| {
                    group.item(GitLogScope::Head, assets::t("git.scopeHead"));
                    group.item(GitLogScope::All, assets::t("git.scopeAll"));
                })
        });
    }
    fn history_controls(
        &self,
        ui: &mut Ui<'_>,
        bar: f32,
        wide: bool,
        graph: bool,
    ) -> (Option<String>, bool, f32) {
        let count_text = (self.workspace.log.snapshot.is_some() && (wide || !graph)).then(|| {
            let key = if self.workspace.log.truncated {
                "git.truncated"
            } else if self.workspace.log.complete {
                "git.commits"
            } else {
                "git.commitsMore"
            };
            assets::t(key).replace("{n}", &self.workspace.log.loaded.to_string())
        });
        let count_width = match &count_text {
            Some(count) if wide => {
                ui.font_system()
                    .measure(cpui::Font::new(cpui::FontKind::Ui, 12.), count)
                    .ceil()
                    + 8.
            }
            _ => 0.,
        };
        // The scope switch takes up to 136px; the finder gets the rest, up to `max-w-56`.
        let stacked = graph && bar < 360.;
        let finder = if stacked {
            (bar - 24. - if self.workspace.find_pending { 22. } else { 0. }).max(56.)
        } else {
            (bar - 24. - 136. - 16. - count_width).clamp(80., 224.)
        };
        (count_text, stacked, finder)
    }
    fn commit_finder(&mut self, ui: &mut Ui<'_>, finder: f32, stacked: bool) -> bool {
        let mut find = false;
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        let search = assets::icon(ui, "search", false);
        ui.with_theme(theme, |ui| {
            let response = ui
                .text_input(&mut self.workspace.log.query)
                .small()
                .icon(&search)
                .w(finder)
                .max_length(255)
                .placeholder(assets::t("git.goto"))
                .response();
            find = response.submitted();
        });
        if self.workspace.find_pending {
            ui.spinner().size(14);
        }
        if !stacked {
            ui.spacer();
        }
        find
    }
    fn apply_history_controls(
        &mut self,
        ui: &mut Ui<'_>,
        graph: bool,
        scope: GitLogScope,
        find: bool,
    ) {
        if graph && !self.workspace.find_error.is_empty() {
            let error = assets::color(&assets::current_palette()["destructiveForeground"]);
            ui.row().w_fill().px(12).pb(6).children(|ui| {
                ui.text(&self.workspace.find_error)
                    .text_sm()
                    .text_color(error)
                    .truncate()
                    .w_fill()
                    .tooltip(&self.workspace.find_error);
            });
        }
        ui.separator();
        if scope != self.workspace.log.scope {
            self.workspace.log.scope = scope;
            self.history(false);
        }
        if find && !self.workspace.find_pending && !self.workspace.log.query.trim().is_empty() {
            self.workspace.find_pending = true;
            self.workspace.find_epoch = self.workspace.detail_revision;
            self.workspace.find_error.clear();
            self.workspace_fetch(
                "workspace.gitCommit",
                json!({"cwd":self.workspace.cwd,"id":self.workspace.log.query.trim()}),
                "workspace:find-commit",
            );
        }
    }
    fn visible_lanes(&mut self, ui: &mut Ui<'_>, graph: bool, bar: f32) -> (u16, Lanes) {
        let row_width = bar;
        let columns = 8.
            + if row_width >= 480. { 104. } else { 0. }
            + if row_width >= 352. { 64. } else { 0. };
        let fit = (((row_width - 148. - columns) / 12.).floor() as u16).clamp(4, 14);
        if graph && let Some(lane) = self.workspace.graph_reveal.take() {
            self.workspace.lane =
                reveal_lane(self.workspace.lane, fit, lane, self.workspace.log.widest);
        }
        if graph && self.workspace.log.widest > fit {
            self.scroll_lanes(ui, fit);
        }
        self.workspace.lane = self
            .workspace
            .lane
            .min(self.workspace.log.widest.saturating_sub(fit));
        let shown = if graph {
            Lanes {
                start: self.workspace.lane,
                count: fit.min(self.workspace.log.widest),
            }
        } else {
            Lanes::default()
        };
        (fit, shown)
    }
    fn scroll_lanes(&mut self, ui: &mut Ui<'_>, fit: u16) {
        ui.row()
            .w_fill()
            .px(12)
            .gap(4)
            .items_center()
            .children(|ui| {
                if ui
                    .button("←")
                    .small()
                    .ghost()
                    .aria_label(crate::assets::t("native.gitScrollLeft"))
                    .disabled(self.workspace.lane == 0)
                    .clicked()
                {
                    self.workspace.lane = self.workspace.lane.saturating_sub(8);
                }
                let max = self.workspace.log.widest.saturating_sub(fit);
                if ui
                    .button("→")
                    .small()
                    .ghost()
                    .aria_label(crate::assets::t("native.gitScrollRight"))
                    .disabled(self.workspace.lane >= max)
                    .clicked()
                {
                    self.workspace.lane = self.workspace.lane.saturating_add(8).min(max);
                }
                ui.text(format!(
                    "{}–{} / {}",
                    self.workspace.lane + 1,
                    self.workspace
                        .lane
                        .saturating_add(fit)
                        .min(self.workspace.log.widest),
                    self.workspace.log.widest
                ))
                .text_sm()
                .muted();
            });
    }
    fn empty_history(&mut self, ui: &mut Ui<'_>, count: usize, shown: Lanes) -> bool {
        if !self.workspace.log.error.is_empty() && self.workspace.log.loaded == 0 {
            self.git_history_failure(ui);
            return true;
        }

        if count == 0 {
            if let Some((start, lanes)) = self.workspace.log.wanted(shown) {
                self.log_page(start, lanes);
            }
            ui.column().fill().center().children(|ui| {
                if self.workspace.log.pending.is_some() {
                    ui.spinner().size(16);
                } else {
                    ui.text(assets::t("git.noCommits")).text_sm().muted();
                }
            });
            return true;
        }
        false
    }
    fn history_entries(&mut self, ui: &mut Ui<'_>, layout: &HistoryLayout, fit: u16) -> Navigation {
        let mut nav = Navigation::default();
        let HistoryLayout { count, graph, .. } = *layout;
        let top = self.workspace.log.top.take();
        ui.scoped_key("git-history-list", |ui| {
            let list = ui.list(count).row_height(ROW).fill().show(|ui, index| {
                nav.first.get_or_insert(index);
                nav.end = index + 1;
                self.history_entry(ui, layout, index, &mut nav);
            });
            if let Some(top) = top {
                ui.set_top_row(&list, top, 0.);
            }
            self.git_graph_wheel(ui, &list, graph, fit);
        });
        nav
    }
    fn apply_navigation(
        &mut self,
        ui: &mut Ui<'_>,
        nav: Navigation,
        graph: bool,
        fit: u16,
        shown: Lanes,
    ) {
        let Navigation {
            first,
            end,
            picked,
            move_to,
            focused,
            retry_row,
        } = nav;
        if let Some(first) = first {
            self.workspace.log.first = first;
            self.workspace.log.end = end;
        }
        if let Some((id, lane)) = picked {
            if graph && let Some(lane) = lane {
                self.workspace.graph_reveal = Some(lane);
                self.workspace.lane =
                    reveal_lane(self.workspace.lane, fit, lane, self.workspace.log.widest);
            }
            self.open_commit(id);
        }
        if focused {
            self.workspace.log.focus = None;
        }
        if let Some(next) = move_to {
            self.workspace.log.focus = Some(next);
            if next < self.workspace.log.first || next >= self.workspace.log.end {
                self.workspace.log.top = Some(next);
                self.workspace.log.first = next;
                self.workspace.log.end = next + 1;
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        let shown = if graph {
            Lanes {
                start: self.workspace.lane,
                ..shown
            }
        } else {
            shown
        };
        if let Some((start, lanes)) = self.workspace.log.wanted(shown) {
            self.log_page(start, lanes);
        }
        if retry_row {
            self.workspace.log.revalidate();
        }
        self.history_progress(ui, first, end);
    }
    fn history_progress(&mut self, ui: &mut Ui<'_>, first: Option<usize>, end: usize) {
        // The placeholder row after the loaded commits reports the state while it is on screen;
        // a failed or pending page elsewhere is reported under the list.
        let log = &self.workspace.log;
        let tail_shown = first.is_some_and(|first| first <= log.loaded) && log.loaded < end;
        if tail_shown {
            return;
        }
        if !self.workspace.log.error.is_empty() {
            let mut retry = false;
            ui.row()
                .w_fill()
                .px(12)
                .py(6)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text(&self.workspace.log.error).text_sm().w_fill();
                    retry = ui.button(assets::t("common.retry")).small().clicked();
                });
            if retry {
                self.workspace.log.revalidate();
            }
        }
        if self.workspace.log.pending.is_some() {
            ui.row().w_fill().px(12).py(4).children(|ui| {
                ui.spinner().size(12);
            });
        }
    }
}
