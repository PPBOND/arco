use super::*;

impl Conversation {
    pub(super) fn history_entry(
        &self,
        ui: &mut Ui<'_>,
        layout: &HistoryLayout,
        index: usize,
        nav: &mut Navigation,
    ) {
        let Some((commit, row)) = self.workspace.log.row(index) else {
            nav.retry_row |= self.commit_placeholder(ui, index);
            return;
        };
        let id = commit["id"].as_str().unwrap_or("");
        ui.key((index, id), |ui| {
            let selected = self.workspace.detail.commit_id() == Some(id);
            let response = ui.action_row(
                commit["subject"].as_str().unwrap_or(""),
                Some(selected),
                |ui, response| {
                    self.commit_content(ui, layout, commit, row, selected, response.hovered());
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
            let focus = self.workspace.log.focus == Some(index);
            if focus {
                ui.focus(&response);
                ui.scroll_into_view(&response);
                nav.focused = true;
            }
            if focus || response.clicked() {
                nav.picked = Some((
                    id.to_owned(),
                    row.and_then(|row| row["lane"].as_u64())
                        .map(|lane| lane.min(u16::MAX as u64) as u16),
                ));
            }
            let count = layout.count;
            if ui.is_focused(&response) {
                for (key, next) in [
                    (cpui::Key::Up, index.saturating_sub(1)),
                    (cpui::Key::Down, (index + 1).min(count.saturating_sub(1))),
                    (cpui::Key::Home, 0),
                    (cpui::Key::End, self.workspace.log.loaded.saturating_sub(1)),
                ] {
                    if ui.take_key(key) {
                        nav.move_to = Some(next);
                    }
                }
            }
        });
    }
    fn commit_placeholder(&self, ui: &mut Ui<'_>, index: usize) -> bool {
        let mut retry_row = false;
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
                    crate::activity::loading(ui, 14.);
                    ui.text(assets::t("common.loading")).text_sm().muted();
                } else {
                    let error = assets::color(&assets::current_palette()["destructiveForeground"]);
                    ui.text(&log.error)
                        .text_sm()
                        .text_color(error)
                        .truncate()
                        .w_fill();
                    let xs = super::super::super::review::xs_theme(ui);
                    retry_row |= ui.with_theme(xs, |ui| {
                        ui.button(assets::t("common.retry"))
                            .ghost()
                            .small()
                            .clicked()
                    });
                }
            });
        retry_row
    }
    fn commit_content(
        &self,
        ui: &mut Ui<'_>,
        layout: &HistoryLayout,
        commit: &Value,
        row: Option<&Value>,
        selected: bool,
        hovered: bool,
    ) {
        let HistoryLayout {
            graph,
            shown,
            row_width,
            ..
        } = *layout;
        let palette = assets::current_palette();
        let info = assets::color(&palette["info"]);
        // Web: `hover:bg-accent`, and `bg-info/15 hover:bg-info/20` when open.
        let fill = match (selected, hovered) {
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
                self.commit_columns(ui, commit, row_width, layout.now);
            });
    }
    fn commit_columns(&self, ui: &mut Ui<'_>, commit: &Value, row_width: f32, now: i64) {
        let id = commit["id"].as_str().unwrap_or("");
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
    }
}
