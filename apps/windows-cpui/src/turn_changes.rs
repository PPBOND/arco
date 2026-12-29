//! File changes recorded by completed tools, independent of the current worktree.
use crate::{Conversation, assets, timeline_view::View};
use arco_proto::{ToolContent, ToolStatus, rpc::TurnChangesAction as Action};
use cpui::Ui;
use std::collections::BTreeMap;
mod dialog;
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
    let Some((start, _)) = projection.change_scope(end) else {
        return Files::new();
    };
    collect_files(projection, rows, tools, cwd, start..end)
}

fn collect_files(
    projection: &crate::work_projection::Projection,
    rows: &imbl::Vector<(u64, String)>,
    tools: &std::collections::HashMap<String, crate::tool_log::Tool>,
    cwd: &str,
    std::ops::Range { start, end }: std::ops::Range<u64>,
) -> Files {
    let mut files = Files::new();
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
        if tool.call.status != ToolStatus::Completed {
            continue;
        }
        let parts = &tool.changes().parts;
        if parts.is_empty() || !projection.belongs_to_turn(*n, end) {
            continue;
        }
        for &(part, added, deleted) in parts {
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
    changeable: bool,
    review: &mut Option<crate::workspace::turn::Review>,
) {
    let Some(scope) = view.projection.change_scope(end) else {
        return;
    };
    // CPUI drops the local when the row leaves the viewport. The entries point
    // into tool_rows, so a prepend, replacement or new timeline must invalidate
    // them even if all the displayed file counts stayed the same.
    let cache = (
        "turn-files",
        view.group,
        view.cwd,
        end,
        scope,
        view.tools.summary_revision,
        view.tools.rows.len(),
    );
    let (files, lines) = ui
        .local_mut(cache, || None, Option::take)
        .unwrap_or_else(|| {
            let files = collect_files(
                view.projection,
                view.tools.rows,
                view.tools.tools,
                view.cwd,
                scope.0..end,
            );
            let lines = files.values().fold((0, 0), |(added, deleted), file| {
                (added + file.added, deleted + file.deleted)
            });
            (files, lines)
        });
    if files.is_empty() {
        ui.local_mut(cache, || None, |slot| *slot = Some((files, lines)));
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
    const CARD_PAD: f32 = 5.;
    // Every file row fills the same card, including the first frame after
    // scrolling into view. Resolve the text budget once for all of them.
    let name_room = (room - 2. * (CARD_PAD + FILE_PAD) - 23. - 84. * theme.text_scale).max(40.);
    let narrow = room < 540. * theme.text_scale;
    // The turn's footer stays close to its last words. A card keeps the room of a block.
    ui.column().w_fill().h(8).children(|_| {});
    ui.column()
        .w_fill()
        .rounded(crate::CARD)
        .border(1, theme.border)
        .bg(crate::code_surface())
        .p(CARD_PAD)
        .gap(1)
        .children(|ui| {
            let mut controls = |ui: &mut Ui<'_>| {
                if changeable
                    && ui
                        .button(if zh { "撤销更改" } else { "Undo" })
                        .ghost()
                        .small()
                        .disabled(dialog.is_some())
                        .clicked()
                {
                    action = Some(Action::Undo);
                }
                if ui
                    .button(if zh { "查看" } else { "Review" })
                    .ghost()
                    .small()
                    .clicked()
                {
                    requested = files.keys().next().cloned();
                }
                if changeable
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
                    action = Some(Action::Publish);
                }
            };
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let quiet = theme.muted_foreground;
                let icon = assets::icon_color_at(ui, "file-diff", false, quiet, 15.);
                let arrow = if display.folded {
                    "chevron-right"
                } else {
                    "chevron-down"
                };
                let arrow = assets::icon_color_at(ui, arrow, false, quiet, 12.);
                let title = ui.button(&title).icon(&icon).icon_size(15.);
                let title = title.icon_end(&arrow).icon_end_size(12.);
                if title.small().ghost().expanded(!display.folded).clicked() {
                    display.folded = !display.folded;
                }
                counts(ui, lines.0, lines.1);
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
                let response = ui.key(path, |ui| file_row(ui, path, file, view.cwd, name_room));
                if response.clicked() {
                    requested = Some(path.clone());
                }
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
        *dialog = Some(Dialog::new(view, files, lines, action));
    } else {
        ui.local_mut(cache, || None, |slot| *slot = Some((files, lines)));
    }
}

fn file_parts<'a>(path: &'a str, cwd: &str) -> (&'a str, &'a str) {
    // relative_path normalizes Windows separators when the working directory is known.
    path.rsplit_once(|c| c == '/' || cwd.is_empty() && c == '\\')
        .unwrap_or(("", path))
}

const FILE_PAD: f32 = 10.;
/// A changed file: its name, then the folder it is in, and how many lines changed.
fn file_row(ui: &mut Ui<'_>, path: &str, file: &File, cwd: &str, name_room: f32) -> cpui::Response {
    let theme = ui.theme();
    let response = ui.action_row(path, None, |ui, response| {
        let hot = response.hovered() || response.focused();
        let (folder, name) = file_parts(path, cwd);
        ui.row()
            .w_fill()
            .h(30)
            .px(FILE_PAD)
            .gap(6)
            .items_center()
            .rounded(6)
            .bg(theme.foreground.alpha(if hot { 0.055 } else { 0. }))
            .children(|ui| {
                let icon = assets::file_icon(ui, path, 15., 0.)
                    .unwrap_or_else(|| assets::icon(ui, "file", false));
                ui.image(&icon).size(15, 15);
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    ui.row().max_w(name_room).children(|ui| {
                        ui.text(name).text_size(13.).truncate();
                    });
                    if !folder.is_empty() {
                        ui.text(folder).text_size(12.).muted().w_fill().truncate();
                    }
                });
                counts(ui, file.added, file.deleted);
            });
    });
    ui.tooltip(&response, path);
    response
}

impl Conversation {
    /// What a finished turn changed can be undone or committed. The host does it.
    pub(crate) fn changes_allowed(&self) -> bool {
        self.product.connected
            && self.full_access()
            && !self.opening
            && !self.timeline.has_pending_final()
            && self.product.thread.as_ref().is_some_and(|t| {
                t.id == self.selected
                    && t.cwd.as_ref().is_some_and(|p| !p.is_empty())
                    && !crate::work_projection::running(Some(t))
            })
    }
}

#[test]
fn turn_file_names_preserve_literal_url_delimiters_and_utf8_boundaries() {
    assert_eq!(file_parts("src/中文#.rs", "C:/repo"), ("src", "中文#.rs"));
    assert_eq!(file_parts("a#b/ 例?.rs ", "/repo"), ("a#b", " 例?.rs "));
    assert_eq!(file_parts(r"a\b.rs", "/repo"), ("", r"a\b.rs"));
    assert_eq!(file_parts(r"src\b.rs", ""), ("src", "b.rs"));
}
