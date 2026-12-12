use super::*;
use crate::git_history::{Lanes, ROW};
use arco_proto::rpc::GitLogScope;

impl Conversation {
    pub(super) fn commit_found(&mut self, value: Value) {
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
    fn log_page(&mut self, start: usize, lanes: Lanes) {
        let mut params = self.workspace.log_params(start);
        params.lane_start = Some(lanes.start);
        params.lane_count = Some(lanes.count);
        self.workspace_fetch("workspace.gitLog", json!(params), "workspace:log");
    }
    pub(super) fn git_history_ui(&mut self, ui: &mut Ui<'_>) {
        ui.global_key("git-history-body", |ui| self.git_history_body(ui));
    }
    fn git_history_body(&mut self, ui: &mut Ui<'_>) {
        let graph = self.workspace.history_path.is_none();
        let mut scope = self.workspace.log.scope;
        let mut find = false;
        let available = ui.available_width();
        let bar = match self.workspace.tree_width {
            Some(width) if matches!(self.workspace.tab.as_str(), "history" | "graph") => {
                width.min(available)
            }
            _ => available,
        };
        let wide = bar >= 480.;
        let count_text = self.workspace.log.snapshot.is_some().then(|| {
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
        let finder = (bar - 24. - 136. - 16. - count_width).clamp(80., 224.);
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
                    ui.with_theme(crate::settings::segmented_theme(ui), |ui| {
                        ui.segmented(&mut scope)
                            .small()
                            .aria_label(assets::t("git.scope"))
                            .children(|group| {
                                group.item(GitLogScope::Head, assets::t("git.scopeHead"));
                                group.item(GitLogScope::All, assets::t("git.scopeAll"));
                            })
                    });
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
                    if !self.workspace.find_error.is_empty() {
                        let error =
                            assets::color(&assets::current_palette()["destructiveForeground"]);
                        ui.text(&self.workspace.find_error)
                            .text_sm()
                            .text_color(error)
                            .truncate()
                            .w_fill()
                            .tooltip(&self.workspace.find_error);
                    } else {
                        ui.spacer();
                    }
                }
                if let Some(count) = &count_text
                    && (wide || self.workspace.history_path.is_some())
                {
                    ui.text(count).text_sm().muted();
                }
            });
        ui.separator();
        if scope != self.workspace.log.scope {
            self.workspace.log.scope = scope;
            self.workspace.revision += 1;
            self.workspace.find_pending = false;
            self.workspace.find_error.clear();
            self.workspace.log.reset();
            self.workspace.lane = 0;
            self.workspace.graph_vertical = None;
            self.workspace.graph_remainder = 0.;
            self.workspace.graph_reveal = None;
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
        let selected = self.workspace.detail.commit_id().map(str::to_owned);
        let mut picked = None;
        let mut move_to = None;
        let focus = self.workspace.log.focus;
        let mut focused = false;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
        let mut first = None;
        let mut end = 0;
        if !self.workspace.log.error.is_empty() && self.workspace.log.loaded == 0 {
            self.git_history_failure(ui);
            return;
        }
        let count = self.workspace.log.count();
        let top = self.workspace.log.top.take();
        let mut retry_row = false;
        ui.global_key("git-history-list", |ui| {
            let list = ui.list(count).row_height(ROW).fill().show(|ui, index| {
                first.get_or_insert(index);
                end = index + 1;
                let Some((commit, row)) = self.workspace.log.row(index) else {
                    // Web: `px-3 text-xs` placeholders; the first row past the loaded ones shows
                    // a 14px spinner, or the error with a retry button.
                    let log = &self.workspace.log;
                    ui.row()
                        .w_fill()
                        .h(ROW)
                        .px(12)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            if index != log.loaded {
                                return;
                            }
                            if log.error.is_empty() {
                                ui.spinner().size(14);
                                ui.text(assets::t("common.loading")).text_sm().muted();
                            } else {
                                let error = assets::color(
                                    &assets::current_palette()["destructiveForeground"],
                                );
                                ui.text(&log.error)
                                    .text_sm()
                                    .text_color(error)
                                    .truncate()
                                    .w_fill();
                                let xs = super::review::xs_theme(ui);
                                retry_row |= ui.with_theme(xs, |ui| {
                                    ui.button(assets::t("common.retry"))
                                        .ghost()
                                        .small()
                                        .clicked()
                                });
                            }
                        });
                    return;
                };
                let id = commit["id"].as_str().unwrap_or("");
                ui.key((index, id), |ui| {
                    let response = ui.action_row(
                        commit["subject"].as_str().unwrap_or(""),
                        Some(selected.as_deref() == Some(id)),
                        |ui, response| {
                            let palette = assets::current_palette();
                            let info = assets::color(&palette["info"]);
                            // Web: `hover:bg-accent`, and `bg-info/15 hover:bg-info/20` when open.
                            let fill = match (selected.as_deref() == Some(id), response.hovered()) {
                                (true, hovered) => info.alpha(if hovered { 0.2 } else { 0.15 }),
                                (false, true) => assets::color(&palette["accent"]),
                                (false, false) => Color::hex(0).alpha(0.),
                            };
                            // Web CommitList row: `gap-2 pe-3 text-xs`, subject with refs,
                            // author `w-24` (from 30rem), time `w-16` and id `w-14` (from 22rem).
                            ui.row()
                                .w_fill()
                                .h(ROW)
                                .gap(8)
                                .pl(if graph { 0 } else { 12 })
                                .pr(12)
                                .items_center()
                                .bg(fill)
                                .children(|ui| {
                                    if graph && let Some(row) = row {
                                        graph_row(
                                            ui,
                                            row,
                                            shown,
                                            commit["parents"]
                                                .as_array()
                                                .is_some_and(|parents| parents.len() > 1),
                                        );
                                    }
                                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                                        // Web shows every ref once the list is 36rem wide.
                                        let layout = if row_width >= 576. {
                                            RefLayout::Line
                                        } else {
                                            RefLayout::Compact
                                        };
                                        ref_labels(ui, &commit["refs"], layout);
                                        ui.text(commit["subject"].as_str().unwrap_or(""))
                                            .text_sm()
                                            .truncate()
                                            .w_fill();
                                    });
                                    if row_width >= 480. {
                                        ui.text(commit["authorName"].as_str().unwrap_or(""))
                                            .text_sm()
                                            .muted()
                                            .truncate()
                                            .w(96);
                                    }
                                    ui.text(crate::child::relative_time(
                                        commit["authorTime"]
                                            .as_i64()
                                            .unwrap_or(0)
                                            .saturating_mul(1000),
                                        now,
                                        &self.product.prefs,
                                    ))
                                    .text_sm()
                                    .muted()
                                    .truncate()
                                    .text_align(cpui::Align::End)
                                    .w(64);
                                    if row_width >= 352. {
                                        ui.text(id.get(..7).unwrap_or(id))
                                            .text_sm()
                                            .mono()
                                            .muted()
                                            .w(56);
                                    }
                                });
                        },
                    );
                    ui.tooltip(
                        &response,
                        format!(
                            "{}\n{} <{}>\n{}\n{}",
                            commit["subject"].as_str().unwrap_or(""),
                            commit["authorName"].as_str().unwrap_or(""),
                            commit["authorEmail"].as_str().unwrap_or(""),
                            stamp(commit["authorTime"].as_i64().unwrap_or(0)),
                            id
                        ),
                    );
                    if response.clicked() {
                        picked = Some((
                            id.to_owned(),
                            row.and_then(|row| row["lane"].as_u64())
                                .map(|lane| lane.min(u16::MAX as u64) as u16),
                        ));
                    }
                    if focus == Some(index) {
                        ui.focus(&response);
                        ui.scroll_into_view(&response);
                        focused = true;
                        picked = Some((
                            id.to_owned(),
                            row.and_then(|row| row["lane"].as_u64())
                                .map(|lane| lane.min(u16::MAX as u64) as u16),
                        ));
                    }
                    if ui.is_focused(&response) {
                        for (key, next) in [
                            (cpui::Key::Up, index.saturating_sub(1)),
                            (cpui::Key::Down, (index + 1).min(count.saturating_sub(1))),
                            (cpui::Key::Home, 0),
                            (cpui::Key::End, self.workspace.log.loaded.saturating_sub(1)),
                        ] {
                            if ui.take_key(key) {
                                move_to = Some(next);
                            }
                        }
                    }
                });
            });
            if let Some(top) = top {
                ui.set_top_row(&list, top, 0.);
            }
            self.git_graph_wheel(ui, &list, graph, fit);
        });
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
    /// Web CommitList when no page loaded: `items-center gap-3 px-6 py-10 text-center`.
    fn git_history_failure(&mut self, ui: &mut Ui<'_>) {
        let error = assets::color(&assets::current_palette()["destructiveForeground"]);
        let icon = assets::icon_color_at(ui, "refresh-cw", false, ui.theme().muted_foreground, 14.);
        let xs = super::review::xs_theme(ui);
        let mut retry = false;
        ui.column()
            .w_fill()
            .px(24)
            .py(40)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.text(assets::t("git.loadFailed"))
                    .text_size(14.)
                    .muted()
                    .text_align(cpui::Align::Center)
                    .w_fill();
                ui.text(&self.workspace.log.error)
                    .text_sm()
                    .text_color(error)
                    .text_align(cpui::Align::Center)
                    .w_fill()
                    .selectable();
                retry = ui.with_theme(xs, |ui| {
                    ui.button(assets::t("common.retry"))
                        .icon(&icon)
                        .icon_size(14.)
                        .outline()
                        .small()
                        .clicked()
                });
            });
        if retry {
            self.workspace.log.revalidate();
        }
    }
    fn git_graph_wheel(&mut self, ui: &mut Ui<'_>, list: &cpui::Response, graph: bool, fit: u16) {
        let offset = ui.scroll_offset(list);
        let rect = list.rect();
        let input = ui.input();
        let across = if graph
            && self.workspace.log.widest > fit
            && !ui.has_overlay()
            && !input.command
            && !input.secondary
            && rect.w > 0.
            && rect.h > 0.
            && input.pointer.is_some_and(|(x, y)| rect.contains(x, y))
        {
            if input.shift {
                if input.scroll != 0. {
                    input.scroll
                } else {
                    input.scroll_x
                }
            } else if input.scroll_x.abs() > input.scroll.abs() {
                input.scroll_x
            } else {
                0.
            }
        } else {
            0.
        };
        let vertical = if across != 0. && input.shift && input.scroll != 0. {
            let previous = self.workspace.graph_vertical.unwrap_or(offset);
            ui.set_scroll_offset(list, previous);
            previous
        } else {
            offset
        };
        self.workspace.graph_vertical = Some(vertical);
        if across != 0. {
            self.workspace.graph_remainder += across;
            let lanes = (self.workspace.graph_remainder / 12.).trunc() as i32;
            self.workspace.graph_remainder -= lanes as f32 * 12.;
            self.workspace.lane = (self.workspace.lane as i32 + lanes)
                .clamp(0, self.workspace.log.widest.saturating_sub(fit) as i32)
                as u16;
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    }
    // Web CommitDetail: `px-3 py-3 text-xs`, subject `text-sm font-medium`, the
    // body muted, refs, a label/value grid (author, committer, commit with copy,
    // parents) and `h-6` changed-file rows with a status letter, name, folder
    // and counts.
    pub(super) fn commit_ui(&mut self, ui: &mut Ui<'_>) {
        let commit = std::mem::take(&mut self.workspace.commit);
        let mut parent = None;
        let mut selected = None;
        let palette = assets::current_palette();
        let message = commit["message"].as_str().unwrap_or("");
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        let body = body.trim_start_matches('\n').trim_end();
        let labels = ["git.author", "git.committer", "git.commit", "git.parents"];
        let label_width = labels
            .iter()
            .map(|label| {
                ui.font_system()
                    .measure(cpui::Font::new(cpui::FontKind::Ui, 12.), assets::t(label))
                    .ceil()
            })
            .fold(0., f32::max);
        let open_path = match &self.workspace.detail {
            Detail::CommitDiff(_) => Some(self.workspace.path.clone()),
            _ => None,
        };
        ui.scroll().fill().px(12).py(12).gap(0).children(|ui| {
            ui.text(subject)
                .text_size(14.)
                .font_weight(cpui::FontWeight::MEDIUM)
                .w_fill()
                .selectable();
            if !body.is_empty() {
                ui.row().w_fill().pt(8).children(|ui| {
                    ui.text(body).text_sm().muted().w_fill().selectable();
                });
            }
            if commit["refs"]
                .as_array()
                .is_some_and(|refs| !refs.is_empty())
            {
                ui.row().w_fill().pt(8).children(|ui| {
                    ref_labels(ui, &commit["refs"], RefLayout::Wrap);
                });
            }
            ui.column().w_fill().pt(12).gap(4).children(|ui| {
                for (field, label) in [("author", "git.author"), ("committer", "git.committer")] {
                    if field == "committer" && commit[field] == commit["author"] {
                        continue;
                    }
                    let signature = &commit[field];
                    ui.row().w_fill().gap(12).items_start().children(|ui| {
                        ui.text(assets::t(label)).text_sm().muted().w(label_width);
                        ui.text(format!(
                            "{} · {}",
                            signature["name"].as_str().unwrap_or(""),
                            stamp(signature["time"].as_i64().unwrap_or(0))
                        ))
                        .text_sm()
                        .w_fill()
                        .selectable()
                        .tooltip(signature["email"].as_str().unwrap_or(""));
                    });
                }
                let id = commit["id"].as_str().unwrap_or("");
                ui.row().w_fill().gap(12).items_center().children(|ui| {
                    ui.text(assets::t("git.commit"))
                        .text_sm()
                        .muted()
                        .w(label_width);
                    ui.row().w_fill().gap(4).items_center().children(|ui| {
                        ui.text(id.get(..12).unwrap_or(id))
                            .mono()
                            .text_sm()
                            .truncate()
                            .tooltip(id);
                        let muted = ui.theme().muted_foreground;
                        let icon = assets::icon_color_at(ui, "copy", false, muted, 12.);
                        let mut theme = ui.theme();
                        theme.control_height_sm = 20.;
                        theme.muted = assets::color(&palette["accent"]);
                        let label = assets::t("git.copyId");
                        if ui.with_theme(theme, |ui| {
                            ui.button(label)
                                .icon(&icon)
                                .icon_only()
                                .icon_size(12.)
                                .ghost()
                                .small()
                                .w(20)
                                .tooltip(label)
                                .clicked()
                        }) {
                            ui.copy_text(id.to_owned());
                        }
                    });
                });
                if let Some(parents) = commit["parents"]
                    .as_array()
                    .filter(|parents| !parents.is_empty())
                {
                    let info = assets::color(&palette["infoForeground"]);
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.text(assets::t("git.parents"))
                            .text_sm()
                            .muted()
                            .w(label_width);
                        // Web: unpadded mono `text-info-foreground` links, underlined on hover.
                        let font = cpui::Font::new(cpui::FontKind::Mono, ui.theme().font_size_sm);
                        ui.flow().w_fill().gap(4).children(|ui| {
                            for id in parents.iter().filter_map(Value::as_str) {
                                let short = id.get(..7).unwrap_or(id);
                                let width = ui.font_system().measure(font, short).ceil();
                                let response = ui.row().w(width).children(|ui| {
                                    ui.action_row(short, None, |ui, response| {
                                        ui.column().w_fill().gap(0).children(|ui| {
                                            ui.text(short).mono().text_sm().text_color(info);
                                            let line = if response.hovered() {
                                                info
                                            } else {
                                                info.alpha(0.)
                                            };
                                            ui.row().w_fill().h(1).bg(line).children(|_| {});
                                        });
                                    })
                                });
                                ui.tooltip(&response, id);
                                if response.clicked() {
                                    parent = Some(id.to_owned());
                                }
                            }
                        });
                    });
                }
            });
            let files = commit["files"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            ui.row().w_fill().pt(16).pb(4).children(|ui| {
                ui.text(assets::t("git.filesChanged").replace("{n}", &files.len().to_string()))
                    .text_sm()
                    .font_weight(cpui::FontWeight::MEDIUM);
            });
            // Web: `-mx-1.5 space-y-px` rows, so the status letters line up with the text above.
            // The capped list keeps its own scroll: it only builds the rows on screen.
            ui.column().w_fill().mx(-6).children(|ui| {
                ui.list(files.len())
                    .row_height(25)
                    .w(cpui::Sizing::FILL)
                    .h((files.len() as f32 * 25.).min(360.))
                    .show(|ui, index| {
                        let file = &files[index];
                        let path = file["path"].as_str().unwrap_or("");
                        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
                        let (letter, color) = match file["status"].as_str().unwrap_or("") {
                            "added" => ("A", "successForeground"),
                            "deleted" => ("D", "destructiveForeground"),
                            "renamed" => ("R", "infoForeground"),
                            "modified" => ("M", "warningForeground"),
                            _ => ("M", "mutedForeground"),
                        };
                        let place = match file["oldPath"].as_str() {
                            Some(old) => format!("{old} → {folder}"),
                            None => folder.to_owned(),
                        };
                        let tooltip = match file["oldPath"].as_str() {
                            Some(old) => format!("{old} → {path}"),
                            None => path.to_owned(),
                        };
                        let open = open_path.as_deref() == Some(path);
                        let response = ui.action_row(path, Some(open), |ui, response| {
                            let fill = if open || response.hovered() {
                                assets::color(&palette["accent"])
                            } else {
                                Color::hex(0).alpha(0.)
                            };
                            ui.row()
                                .w_fill()
                                .h(24)
                                .px(6)
                                .gap(6)
                                .rounded(4)
                                .items_center()
                                .bg(fill)
                                .children(|ui| {
                                    ui.text(letter)
                                        .text_sm()
                                        .mono()
                                        .font_weight(cpui::FontWeight::SEMIBOLD)
                                        .text_color(assets::color(&palette[color]))
                                        .w(12);
                                    ui.text(name).text_sm().mono().truncate();
                                    ui.text(&place).text_size(11.).muted().truncate().w_fill();
                                    counts(ui, file);
                                });
                        });
                        ui.tooltip(&response, tooltip);
                        if response.clicked() {
                            selected = Some((
                                path.to_owned(),
                                file["oldPath"].as_str().map(str::to_owned),
                            ));
                        }
                    });
            });
            if commit["filesTruncated"] == true {
                ui.row().w_fill().pt(8).children(|ui| {
                    ui.text(assets::t("git.filesTruncated")).text_sm().muted();
                });
            }
        });
        self.workspace.commit = commit;
        if let Some(id) = parent {
            self.open_commit(id);
        } else if let Some((path, old)) = selected {
            self.read_diff(
                path,
                old,
                self.workspace.detail.commit_id().map(str::to_owned),
            );
        }
    }
}
fn reveal_lane(start: u16, fit: u16, lane: u16, widest: u16) -> u16 {
    if lane >= start && lane < start.saturating_add(fit) {
        return start;
    }
    lane.saturating_sub(fit / 2).min(widest.saturating_sub(fit))
}

#[cfg(test)]
mod graph_tests {
    use super::*;

    #[test]
    fn selecting_an_offscreen_commit_brings_its_lane_into_view() {
        assert_eq!(reveal_lane(0, 14, 79, 80), 66);
        assert_eq!(reveal_lane(66, 14, 0, 80), 0);
        assert_eq!(reveal_lane(32, 14, 40, 80), 32);
    }

    #[cfg(windows)]
    #[test]
    fn graph_wheels_stay_inside_the_list_and_shift_preserves_vertical_position() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.git_history_ui(ui);
            }
        }
        let mut app = Conversation::default();
        app.workspace.tab = "graph".into();
        app.workspace.log.begin(
            0,
            Lanes {
                start: 0,
                count: 64,
            },
        );
        app.workspace.log.receive(json!({"snapshot":"graph","start":0,"loaded":100,"complete":true,
            "commits":(0..100).map(|i|json!({"id":format!("id{i}"),"subject":format!("commit {i}"),"parents":[]})).collect::<Vec<_>>(),
            "graph":(0..100).map(|_|json!({"lane":79,"width":80,"color":0,"lines":[]})).collect::<Vec<_>>()}));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
        d.ctx.input.pointer = Some((350., 300.));
        d.ctx.input.scroll_x = 24.;
        d.frame();
        assert_eq!(d.app.0.workspace.lane, 2);
        let before = d.app.0.workspace.graph_vertical;
        d.ctx.input.shift = true;
        d.ctx.input.scroll = 24.;
        d.frame();
        d.frame();
        assert_eq!(d.app.0.workspace.lane, 4);
        assert_eq!(d.app.0.workspace.graph_vertical, before);
        d.ctx.input.pointer = Some((350., 4.));
        d.ctx.input.scroll_x = 48.;
        d.frame();
        assert_eq!(d.app.0.workspace.lane, 4);
    }
}
fn graph_row(ui: &mut Ui<'_>, row: &Value, shown: Lanes, merge: bool) {
    const COLORS: [u32; 8] = [
        0x3b82f6, 0xf59e0b, 0x10b981, 0xec4899, 0x8b5cf6, 0x06b6d4, 0xef4444, 0x84cc16,
    ];
    let width = shown.count as f32 * 12. + 4.;
    ui.canvas(width, ROW).paint(|p| {
        // Web `laneX`: lane 0 at 8px, 12px a lane.
        let x =
            |value: &Value| 8. + (value.as_u64().unwrap_or(0) as f32 - shown.start as f32) * 12.;
        for line in row["lines"].as_array().into_iter().flatten() {
            let color =
                Color::hex(COLORS[line["color"].as_u64().unwrap_or(0) as usize % COLORS.len()]);
            let (from, to) = match line["part"].as_str().unwrap_or("") {
                "top" => ((x(&line["from"]), 0.), (x(&row["lane"]), ROW / 2.)),
                "bottom" => ((x(&row["lane"]), ROW / 2.), (x(&line["to"]), ROW)),
                _ => ((x(&line["from"]), 0.), (x(&line["from"]), ROW)),
            };
            if (from.0 - to.0).abs() < 0.01 {
                p.line(from, to, 1.6, color);
                continue;
            }
            // Web's cubic with vertical ends, controls at 70% and 30% of the height, traced by
            // eight chords so no path is allocated per row.
            let rise = to.1 - from.1;
            let mut last = from;
            for step in 1..=8 {
                let t = step as f32 / 8.;
                let u = 1. - t;
                let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                let next = (
                    (a + b) * from.0 + (c + d) * to.0,
                    from.1 + (b * 0.7 + c * 0.3 + d) * rise,
                );
                p.line(last, next, 1.6, color);
                last = next;
            }
        }
        let node = x(&row["lane"]);
        let color = Color::hex(COLORS[row["color"].as_u64().unwrap_or(0) as usize % COLORS.len()]);
        p.circle(
            (node, ROW / 2.),
            if merge { 3. } else { 3.5 },
            if merge { 1.6 } else { 3.5 },
            color,
        );
        if node < 0. {
            p.line((7., 10.), (3., 14.), 1.5, color);
            p.line((3., 14.), (7., 18.), 1.5, color);
        } else if node >= width {
            p.line((width - 7., 10.), (width - 3., 14.), 1.5, color);
            p.line((width - 3., 14.), (width - 7., 18.), 1.5, color);
        }
    });
}
/// How a commit's ref badges are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RefLayout {
    /// A narrow list row: the first ref and a "+N" badge.
    Compact,
    /// A wide list row: every ref, within 45% of the row.
    Line,
    /// The commit detail: every ref, wrapping.
    Wrap,
}
/// The most badges a commit detail draws before folding the rest into "+N".
const WRAPPED_REFS: usize = 64;
// Web RefLabels: `rounded border px-1 font-mono text-2xs leading-4` badges up to `max-w-40`.
fn ref_labels(ui: &mut Ui<'_>, refs: &Value, layout: RefLayout) {
    let refs = refs.as_array().map(Vec::as_slice).unwrap_or_default();
    if refs.is_empty() {
        return;
    }
    let available = ui.available_width();
    let mut budget = match layout {
        RefLayout::Compact => (available * 0.4).clamp(0., 80.),
        RefLayout::Line => available * 0.45,
        RefLayout::Wrap => available,
    };
    let shown = match layout {
        RefLayout::Compact => 1,
        RefLayout::Line => refs.len(),
        RefLayout::Wrap => refs.len().min(WRAPPED_REFS),
    };
    let font = cpui::Font::new(cpui::FontKind::Mono, ui.theme().text_size(11.));
    let more_border = ui.theme().border;
    let badges = |ui: &mut Ui<'_>| {
        let palette = assets::current_palette();
        let mut drawn = 0;
        for label in &refs[..shown] {
            // A wide row squeezes the badge that reaches 45% and drops the rest, as Web's
            // shrinking flex row clips them.
            if layout == RefLayout::Line && budget < 24. {
                break;
            }
            let (color, fill, border) = ref_style(&palette, label["kind"].as_str().unwrap_or(""));
            let current = label["current"] == true;
            let name = label["name"].as_str().unwrap_or("");
            let fit = ui.font_system().measure(font, name).ceil() + 12.;
            let width = fit.min(160.).min(budget);
            if layout != RefLayout::Wrap {
                budget -= width + 4.;
            }
            drawn += 1;
            ui.column()
                .w(width)
                .px(4)
                .bg(fill)
                .border(
                    1,
                    if current {
                        assets::color(&palette["info"]).alpha(0.6)
                    } else {
                        border
                    },
                )
                .rounded(4)
                .children(|ui| {
                    ui.text(name)
                        .text_size(11.)
                        .line_height(16.)
                        .mono()
                        .font_weight(if current {
                            cpui::FontWeight::SEMIBOLD
                        } else {
                            cpui::FontWeight::NORMAL
                        })
                        .text_color(color)
                        .truncate()
                        .w_fill()
                        .tooltip(name);
                });
        }
        if layout != RefLayout::Line && refs.len() > drawn {
            ui.row()
                .px(4)
                .border(1, more_border)
                .rounded(4)
                .children(|ui| {
                    ui.text(format!("+{}", refs.len() - drawn))
                        .text_size(11.)
                        .line_height(16.)
                        .muted()
                        .tooltip(
                            refs.iter()
                                .filter_map(|r| r["name"].as_str())
                                .take(100)
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                });
        }
    };
    if layout == RefLayout::Wrap {
        ui.flow().w(available).gap(4).children(badges);
    } else {
        // List badges sit right before the subject, so the row fits them.
        ui.row().gap(4).items_center().children(badges);
    }
}
/// Text, fill and border of a ref badge, as Web's `REF_STYLE`.
fn ref_style(palette: &Value, kind: &str) -> (Color, Color, Color) {
    let color = |name: &str| assets::color(&palette[name]);
    match kind {
        "head" | "branch" => (
            color("infoForeground"),
            color("info").alpha(0.1),
            color("info").alpha(0.4),
        ),
        "tag" => (
            color("warningForeground"),
            color("warningSurface"),
            color("warning").alpha(0.4),
        ),
        _ => (color("mutedForeground"), color("muted"), color("border")),
    }
}
fn counts(ui: &mut Ui<'_>, file: &Value) {
    let palette = assets::current_palette();
    if let Some(count) = file["additions"].as_u64() {
        let color = assets::color(&palette["diffAdditionForeground"]);
        ui.text(format!("+{count}"))
            .text_sm()
            .mono()
            .text_color(color);
    }
    if let Some(count) = file["deletions"].as_u64() {
        let color = assets::color(&palette["diffDeletionForeground"]);
        ui.text(format!("−{count}"))
            .text_sm()
            .mono()
            .text_color(color);
    }
}
fn stamp(seconds: i64) -> String {
    #[cfg(windows)]
    if let Some(time) = crate::tool_log::local_time(seconds.saturating_mul(1000)) {
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
    }
    seconds.to_string()
}
