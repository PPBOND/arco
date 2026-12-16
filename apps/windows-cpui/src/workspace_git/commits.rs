use super::*;

impl Conversation {
    /// Web CommitList when no page loaded: `items-center gap-3 px-6 py-10 text-center`.
    pub(super) fn git_history_failure(&mut self, ui: &mut Ui<'_>) {
        let error = assets::color(&assets::current_palette()["destructiveForeground"]);
        let icon = assets::icon_color_at(ui, "refresh-cw", false, ui.theme().muted_foreground, 14.);
        let xs = super::super::review::xs_theme(ui);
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

    pub(super) fn git_graph_wheel(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        graph: bool,
        fit: u16,
    ) {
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
    pub(crate) fn commit_ui(&mut self, ui: &mut Ui<'_>) {
        let commit = std::mem::take(&mut self.workspace.commit);
        let mut parent = None;
        let mut selected = None;
        let open_path = match &self.workspace.detail {
            Detail::CommitDiff(_) => Some(self.workspace.path.as_str()),
            _ => None,
        };
        ui.scroll().fill().px(12).py(12).gap(0).children(|ui| {
            Self::commit_message(ui, &commit);
            parent = Self::commit_metadata(ui, &commit);
            selected = Self::commit_files(ui, &commit, open_path);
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

    fn commit_message(ui: &mut Ui<'_>, commit: &Value) {
        let message = commit["message"].as_str().unwrap_or("");
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        let body = body.trim_start_matches('\n').trim_end();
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
    }
    fn commit_metadata(ui: &mut Ui<'_>, commit: &Value) -> Option<String> {
        let labels = ["git.author", "git.committer", "git.commit", "git.parents"];
        let label_width = labels
            .iter()
            .map(|label| {
                ui.font_system()
                    .measure(cpui::Font::new(cpui::FontKind::Ui, 12.), assets::t(label))
                    .ceil()
            })
            .fold(0., f32::max);
        let mut parent = None;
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
            Self::commit_hash(ui, commit, label_width);
            parent = Self::commit_parents(ui, commit, label_width);
        });
        parent
    }
    fn commit_hash(ui: &mut Ui<'_>, commit: &Value, label_width: f32) {
        let palette = assets::current_palette();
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
                    ui.copy_text(id);
                }
            });
        });
    }
    fn commit_parents(ui: &mut Ui<'_>, commit: &Value, label_width: f32) -> Option<String> {
        let mut parent = None;
        let palette = assets::current_palette();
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
        parent
    }
    fn commit_files(
        ui: &mut Ui<'_>,
        commit: &Value,
        open_path: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        let mut selected = None;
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
                    let response = Self::commit_file_row(ui, file, path, open_path == Some(path));
                    if response.clicked() {
                        selected =
                            Some((path.to_owned(), file["oldPath"].as_str().map(str::to_owned)));
                    }
                });
        });
        if commit["filesTruncated"] == true {
            ui.row().w_fill().pt(8).children(|ui| {
                ui.text(assets::t("git.filesTruncated")).text_sm().muted();
            });
        }
        selected
    }
    fn commit_file_row(ui: &mut Ui<'_>, file: &Value, path: &str, open: bool) -> cpui::Response {
        let palette = assets::current_palette();
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let (letter, color) = match file["status"].as_str().unwrap_or("") {
            "added" => ("A", "successForeground"),
            "deleted" => ("D", "destructiveForeground"),
            "renamed" => ("R", "infoForeground"),
            "modified" => ("M", "warningForeground"),
            _ => ("M", "mutedForeground"),
        };
        let renamed = |target: &str| {
            file["oldPath"]
                .as_str()
                .map(|old| format!("{old} → {target}"))
        };
        let place = renamed(folder);
        let tooltip = renamed(path);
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
                    Self::commit_filename(ui, name, place.as_deref().unwrap_or(folder));
                    counts(ui, file);
                });
        });
        ui.tooltip(&response, tooltip.as_deref().unwrap_or(path));
        response
    }
    fn commit_filename(ui: &mut Ui<'_>, name: &str, place: &str) {
        ui.row()
            .w_fill()
            .min_w(0)
            .gap(4)
            .overflow_hidden()
            .children(|ui| {
                ui.text(name).text_sm().mono().truncate().w_fill();
                if ui.available_width() >= 220. && !place.is_empty() {
                    ui.text(place).text_size(11.).muted().truncate().w_fill();
                }
            });
    }
}

pub(super) fn reveal_lane(start: u16, fit: u16, lane: u16, widest: u16) -> u16 {
    if lane >= start && lane < start.saturating_add(fit) {
        return start;
    }
    lane.saturating_sub(fit / 2).min(widest.saturating_sub(fit))
}
