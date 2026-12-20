//! File changes recorded by completed tools, independent of the current worktree.
use crate::{Conversation, assets, timeline_view::View};
use arco_proto::{ToolContent, ToolStatus};
use cpui::Ui;
use std::collections::BTreeMap;
mod dialog;
mod git;
pub(crate) use dialog::Dialog;

#[derive(Default)]
pub(crate) struct File {
    pub(crate) parts: Vec<(usize, usize)>,
    pub(crate) added: u64,
    pub(crate) deleted: u64,
}

pub(crate) type Files = BTreeMap<String, File>;

pub(crate) fn files(
    projection: &crate::work_projection::Projection,
    rows: &imbl::Vector<(u64, String)>,
    tools: &std::collections::HashMap<String, crate::tool_log::Tool>,
    cwd: &str,
    end: u64,
) -> Files {
    let mut files = Files::new();
    let Some(start) = projection.change_start(end) else {
        return files;
    };
    let first = rows
        .binary_search_by(|(n, _)| n.cmp(&start))
        .unwrap_or_else(|i| i);
    // imbl's iterator skips linearly. Seek directly to the first tool
    // instead of visiting every preceding turn on each paint.
    for i in first..rows.len() {
        let (n, id) = &rows[i];
        if *n >= end {
            break;
        }
        let Some(tool) = tools.get(id) else {
            continue;
        };
        if tool.call.status != ToolStatus::Completed || !projection.belongs_to_turn(*n, end) {
            continue;
        }
        for &(part, added, deleted) in &tool.changes().parts {
            let ToolContent::Diff { path, .. } = &tool.call.content[part] else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            let file = files
                .entry(crate::tool_panel::relative_path(path, cwd))
                .or_default();
            file.parts.push((i, part));
            file.added += added;
            file.deleted += deleted;
        }
    }
    files
}

pub(crate) fn counts(ui: &mut Ui<'_>, added: u64, deleted: u64) {
    ui.text(format!("+{added}"))
        .text_size(12.)
        .tabular_nums(true)
        .text_color(crate::work_header::token("diffAdditionForeground"));
    ui.text(format!("−{deleted}"))
        .text_size(12.)
        .tabular_nums(true)
        .text_color(crate::work_header::token("diffDeletionForeground"));
}

#[derive(Clone, Default)]
struct Display {
    folded: bool,
    all: bool,
}

pub(crate) fn card(
    ui: &mut Ui<'_>,
    view: &mut View<'_>,
    end: u64,
    dialog: &mut Option<Dialog>,
    local: bool,
    review: &mut Option<crate::workspace::turn::Review>,
) {
    let files = files(
        view.projection,
        view.tools.rows,
        view.tools.tools,
        view.cwd,
        end,
    );
    if files.is_empty() {
        return;
    }
    let zh = assets::current_language().starts_with("zh");
    let n = files.len();
    let title = if zh {
        format!("{n} 个文件有改动")
    } else if n == 1 {
        "1 file changed".into()
    } else {
        format!("{n} files changed")
    };
    let theme = ui.theme();
    let key = ("turn-changes", view.group, end);
    let mut display = ui.local(key, Display::default);
    let mut action = None;
    let mut requested = None;
    let room = ui.available_width();
    let narrow = room < 540. * theme.text_scale;
    ui.column()
        .w_fill()
        .rounded(12)
        .bg(theme.background.mix(
            theme.foreground,
            if theme.is_dark() { 0.075 } else { 0.045 },
        ))
        .px(10)
        .py(7)
        .gap(3)
        .children(|ui| {
            let mut controls = |ui: &mut Ui<'_>| {
                if local
                    && ui
                        .button(if zh { "撤销更改" } else { "Undo" })
                        .ghost()
                        .small()
                        .disabled(dialog.is_some())
                        .clicked()
                {
                    action = Some(git::Action::Undo);
                }
                if ui
                    .button(if zh { "查看" } else { "Review" })
                    .ghost()
                    .small()
                    .clicked()
                {
                    requested = files.keys().next().cloned();
                }
                if local
                    && ui.with_theme(
                        cpui::Theme {
                            foreground: theme.accent,
                            ..theme
                        },
                        |ui| {
                            ui.button(if zh {
                                "提交并创建 PR"
                            } else {
                                "Commit & create PR"
                            })
                            .small()
                            .ghost()
                            .disabled(dialog.is_some())
                            .clicked()
                        },
                    )
                {
                    action = Some(git::Action::Publish);
                }
            };
            ui.row().w_fill().gap(5).items_center().children(|ui| {
                let icon = assets::icon(
                    ui,
                    if display.folded {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    false,
                );
                if ui.button(&title).icon(&icon).small().ghost().clicked() {
                    display.folded = !display.folded;
                }
                counts(
                    ui,
                    files.values().map(|v| v.added).sum(),
                    files.values().map(|v| v.deleted).sum(),
                );
                if !narrow {
                    ui.spacer();
                    controls(ui);
                }
            });
            if narrow {
                ui.row()
                    .w_fill()
                    .gap(3)
                    .flex_wrap()
                    .children(|ui| controls(ui));
            }
            if display.folded {
                return;
            }
            for (path, file) in files.iter().take(if display.all { n } else { 3 }) {
                ui.key(path, |ui| {
                    let response = ui.action_row(path, None, |ui, response| {
                        let fill = if response.hovered() {
                            theme.surface
                        } else {
                            theme.surface.alpha(0.)
                        };
                        ui.row()
                            .rounded(6)
                            .bg(fill)
                            .items_center()
                            .gap(6)
                            .w_fill()
                            .px(6)
                            .py(6)
                            .children(|ui| {
                                let icon = assets::file_icon(ui, path, 15., 0.)
                                    .unwrap_or_else(|| assets::icon(ui, "file", false));
                                ui.image(&icon).size(15, 15);
                                ui.text(path).w_fill().truncate().text_size(13.);
                                counts(ui, file.added, file.deleted);
                            });
                    });
                    ui.tooltip(&response, path);
                    if response.clicked() {
                        requested = Some(path.clone());
                    }
                });
            }
            if n > 3 {
                let more = if display.all {
                    if zh {
                        "收起列表".into()
                    } else {
                        "Show less".into()
                    }
                } else if zh {
                    format!("再显示 {} 个文件", n - 3)
                } else {
                    format!("Show {} more", n - 3)
                };
                if ui.button(more).small().ghost().clicked() {
                    display.all = !display.all;
                }
            }
        });
    ui.local_mut(key, Display::default, |s| *s = display);
    if let Some(selected) = requested {
        *review = Some(crate::workspace::turn::Review::new(
            view.group,
            view.cwd,
            end,
            files,
            &selected,
            view.tools.rows,
        ));
    } else if let Some(action) = action {
        *dialog = Some(Dialog::new(ui, view, &files, action));
    }
}

impl Conversation {
    pub(crate) fn local_changes_allowed(&self) -> bool {
        #[cfg(windows)]
        if self.guest.is_some() || crate::remote_project::link::target().is_some() {
            return false;
        }
        self.product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| !info.remote_client)
            && self.product.thread.as_ref().is_some_and(|t| {
                t.id == self.selected
                    && t.cwd.as_ref().is_some_and(|p| !p.is_empty())
                    && !crate::work_projection::running(Some(t))
            })
    }
}
