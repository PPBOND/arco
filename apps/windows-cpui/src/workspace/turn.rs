//! Review the tool records for one completed turn, never the current index.
use super::{Conversation, Detail, Ui, Value, Workspace, assets, json};
use crate::{
    tool_diff::{self, Change},
    turn_changes::{Files, counts},
};
use arco_proto::{
    ToolContent,
    rpc::{GitReviewRow, GitReviewRowKind, ReviewNote, ReviewSide},
};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

struct Entry {
    path: String,
    edits: Vec<(u64, usize)>,
    added: u64,
    deleted: u64,
}

struct Row {
    path: String,
    depth: usize,
    file: Option<usize>,
}

pub(crate) struct Review {
    thread: String,
    cwd: String,
    end: u64,
    files: Vec<Entry>,
    selected: usize,
    edit: usize,
    folded: BTreeSet<String>,
    rows: Vec<Row>,
    totals: (u64, u64),
    draft_count: usize,
}

impl Review {
    pub(crate) fn new(
        thread: &str,
        cwd: &str,
        end: u64,
        files: Files,
        selected: &str,
        tools: &imbl::Vector<(u64, String)>,
    ) -> Self {
        // Tool row indexes move when history is prepended. Keep only ordinals
        // and content indexes; parse the chosen edit on demand.
        let mut totals = (0, 0);
        let mut active = 0;
        let files = files
            .into_iter()
            .enumerate()
            .map(|(i, (path, file))| {
                if path == selected {
                    active = i;
                }
                totals.0 += file.added;
                totals.1 += file.deleted;
                Entry {
                    path,
                    added: file.added,
                    deleted: file.deleted,
                    edits: file
                        .parts
                        .into_iter()
                        .map(|(at, part)| (tools[at].0, part))
                        .collect(),
                }
            })
            .collect();
        let mut review = Self {
            thread: thread.into(),
            cwd: cwd.into(),
            end,
            files,
            selected: active,
            edit: 0,
            folded: BTreeSet::new(),
            rows: Vec::new(),
            totals,
            draft_count: 0,
        };
        review.rebuild();
        review
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        let mut seen = BTreeSet::new();
        'files: for (i, file) in self.files.iter().enumerate() {
            let mut depth = 0;
            for (at, _) in file.path.match_indices('/') {
                if at == 0 {
                    continue;
                }
                let prefix = &file.path[..at];
                if seen.insert(prefix) {
                    self.rows.push(Row {
                        path: prefix.into(),
                        depth,
                        file: None,
                    });
                }
                if self.folded.contains(prefix) {
                    continue 'files;
                }
                depth += 1;
            }
            self.rows.push(Row {
                path: file.path.clone(),
                depth,
                file: Some(i),
            });
        }
    }
}

fn start(range: Option<&str>, sign: char) -> Option<u32> {
    range?.strip_prefix(sign)?.split(',').next()?.parse().ok()
}

fn rows(content: &ToolContent) -> Vec<GitReviewRow> {
    use GitReviewRowKind::*;
    let mut rows = Vec::new();
    let (mut old, mut new) = (1u32, 1u32);
    tool_diff::visit(content, |change, text| {
        let kind = match change {
            Change::Hunk => {
                let mut fields = text.split_whitespace().skip(1);
                old = start(fields.next(), '-').unwrap_or(old);
                new = start(fields.next(), '+').unwrap_or(new);
                Hunk
            }
            Change::Context if text.starts_with("\\ No newline") => Meta,
            Change::Context => Context,
            Change::Add => Added,
            Change::Delete => Removed,
        };
        let old_line = matches!(kind, Context | Removed).then_some(old);
        let new_line = matches!(kind, Context | Added).then_some(new);
        if old_line.is_some() {
            old = old.saturating_add(1);
        }
        if new_line.is_some() {
            new = new.saturating_add(1);
        }
        rows.push(GitReviewRow {
            kind,
            old_line,
            new_line,
            text: text.into(),
        });
    });
    rows
}

impl Conversation {
    pub(crate) fn open_turn_review(&mut self, review: Review) {
        if self.selected != review.thread || review.files.is_empty() {
            return;
        }
        self.panel_picker = false;
        if self.child.visible() {
            self.close_child();
        }
        #[cfg(windows)]
        self.collapse_browser();
        self.pause_side_for_preview();
        let selected = review.selected;
        self.workspace = Workspace {
            revision: self.workspace.revision + 1,
            detail_revision: self.workspace.detail_revision + 1,
            open: true,
            tab: "turn".into(),
            cwd: review.cwd.clone(),
            preview_thread: review.thread.clone(),
            turn: Some(review),
            parked_notes: self.workspace.take_notes(),
            ..Default::default()
        };
        self.choose_turn_edit(selected, 0);
    }

    pub(crate) fn refresh_turn_review(&mut self) {
        let Some(old) = self
            .workspace
            .turn
            .as_ref()
            .filter(|t| self.workspace.open && t.thread == self.selected)
        else {
            return;
        };
        let file = &old.files[old.selected];
        let identity = file.edits[old.edit];
        if !self.timeline.projection.contains(old.end) {
            self.workspace.park_note();
            self.workspace.open = false;
            self.workspace.turn = None;
            return;
        }
        let files = crate::turn_changes::files(
            &self.timeline.projection,
            &self.timeline.tool_rows,
            &self.timeline.tools,
            &old.cwd,
            old.end,
        );
        if files.is_empty() {
            self.workspace.park_note();
            self.workspace.open = false;
            self.workspace.turn = None;
            return;
        }
        let mut next = Review::new(
            &old.thread,
            &old.cwd,
            old.end,
            files,
            &file.path,
            &self.timeline.tool_rows,
        );
        let active = &next.files[next.selected];
        let same = if active.path == file.path {
            active.edits.iter().position(|e| *e == identity)
        } else {
            None
        };
        next.folded.clone_from(&old.folded);
        if !next.folded.is_empty() {
            next.rebuild();
        }
        next.edit = same.unwrap_or_default();
        next.draft_count = old.draft_count;
        let selected = next.selected;
        self.workspace.turn = Some(next);
        if same.is_none() {
            self.choose_turn_edit(selected, 0);
        }
    }

    fn choose_turn_edit(&mut self, index: usize, edit: usize) {
        let Some(turn) = self.workspace.turn.as_mut() else {
            return;
        };
        let Some(file) = turn.files.get(index) else {
            return;
        };
        let Some(&(ordinal, part)) = file.edits.get(edit) else {
            return;
        };
        if turn.thread != self.selected {
            return;
        }
        turn.selected = index;
        turn.edit = edit;
        let path = file.path.clone();
        let snapshot = format!("turn:{}:{ordinal}:{part}", turn.end);
        let content = self
            .timeline
            .tool_rows
            .binary_search_by_key(&ordinal, |(n, _)| *n)
            .ok()
            .and_then(|at| self.timeline.tools.get(&self.timeline.tool_rows[at].1))
            .filter(|tool| {
                tool.call.status == arco_proto::ToolStatus::Completed
                    && self.timeline.projection.belongs_to_turn(ordinal, turn.end)
            })
            .and_then(|tool| tool.call.content.get(part))
            .filter(|content| match content {
                ToolContent::Diff { path: original, .. } => {
                    crate::tool_panel::relative_path(original, &turn.cwd) == path
                }
                _ => false,
            });
        self.workspace.begin_detail(Detail::Empty, path, None);
        let Some(content) = content else {
            self.workspace.error = if assets::current_language().starts_with("zh") {
                "本轮记录已变动，请重新打开查看。"
            } else {
                "The turn changed. Reopen its review."
            }
            .into();
            return;
        };
        self.workspace.review = json!({"snapshot":snapshot});
        self.workspace.patch = super::Patch::new(rows(content));
        self.workspace.restore_note();
        self.sync_turn_notes();
    }

    pub(crate) fn sync_turn_notes(&mut self) {
        if self.workspace.turn.is_none() || self.workspace.review.is_null() {
            return;
        }
        if let Some(turn) = &mut self.workspace.turn {
            turn.draft_count = self
                .product
                .composer
                .reviews
                .get(&turn.thread)
                .map_or(0, Vec::len);
        }
        let snapshot = &self.workspace.review["snapshot"];
        let notes = self
            .product
            .composer
            .reviews
            .get(&self.selected)
            .into_iter()
            .flatten()
            .filter_map(|draft| match draft {
                crate::review::Draft::File { note, .. }
                    if note.path == self.workspace.path && snapshot == &note.snapshot =>
                {
                    Some(json!(note))
                }
                _ => None,
            })
            .collect();
        self.workspace.review["notes"] = Value::Array(notes);
        self.workspace.note_marks.rebuild(&self.workspace.review);
    }

    pub(super) fn stage_turn_note(&mut self, side: String, start: u32, end: u32) {
        let Some(turn) = &self.workspace.turn else {
            return;
        };
        if turn.thread != self.selected || self.selected.is_empty() || start == 0 || end == 0 {
            return;
        }
        let Some(snapshot) = self.workspace.review["snapshot"].as_str() else {
            return;
        };
        let side = match side.as_str() {
            "old" => ReviewSide::Old,
            "new" => ReviewSide::New,
            _ => return,
        };
        let (ordinal, part) = turn.files[turn.selected].edits[turn.edit];
        let note = ReviewNote {
            id: uuid::Uuid::new_v4().simple().to_string(),
            snapshot: snapshot.into(),
            side,
            path: self.workspace.path.clone(),
            start_line: start.min(end),
            end_line: start.max(end),
            text: self.workspace.note.trim().into(),
        };
        self.stage_comment(
            self.selected.clone(),
            crate::review::Draft::File {
                agent_path: crate::review::path(&self.workspace.cwd, &note.path),
                note,
                commit: None,
                turn: Some(crate::review::TurnEdit {
                    end: turn.end,
                    ordinal,
                    part,
                }),
            },
        );
        self.workspace.note.clear();
        self.workspace.selection = None;
        self.workspace.note_drag = None;
        self.sync_turn_notes();
    }

    pub(super) fn turn_header(&mut self, ui: &mut Ui<'_>, caption: f32) {
        let turn = self.workspace.turn.as_ref().unwrap();
        let zh = assets::current_language().starts_with("zh");
        let n = turn.files.len();
        let title = if zh {
            format!("本轮改动 · {n} 个文件")
        } else {
            format!("Turn changes · {n} files")
        };
        ui.row()
            .w_fill()
            .h(48)
            .pl(12)
            .pr(caption.max(8.))
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(title).font_medium().w_fill().truncate();
                counts(ui, turn.totals.0, turn.totals.1);
                if assets::button(
                    ui,
                    "folder",
                    if zh {
                        "切换目录树"
                    } else {
                        "Toggle file tree"
                    },
                ) {
                    self.workspace.side_hidden = !self.workspace.side_hidden;
                }
                if assets::button(ui, "x", assets::t("common.close")) {
                    self.workspace.open = false;
                }
            });
        ui.separator();
    }

    pub(super) fn turn_details(&mut self, ui: &mut Ui<'_>) {
        let turn = self.workspace.turn.as_ref().unwrap();
        let notes_changed = turn.draft_count
            != self
                .product
                .composer
                .reviews
                .get(&turn.thread)
                .map_or(0, Vec::len);
        let parts = turn.files[turn.selected].edits.len();
        let (selected, edit) = (turn.selected, turn.edit);
        let mut next = None;
        ui.row()
            .w_fill()
            .px(10)
            .h(36)
            .gap(5)
            .items_center()
            .children(|ui| {
                ui.text(&self.workspace.path)
                    .text_sm()
                    .w_fill()
                    .truncate()
                    .tooltip(&self.workspace.path);
                if parts > 1 {
                    if ui.button("‹").ghost().small().disabled(edit == 0).clicked() {
                        next = edit.checked_sub(1);
                    }
                    ui.text(format!("{} / {parts}", edit + 1)).text_sm();
                    if ui
                        .button("›")
                        .ghost()
                        .small()
                        .disabled(edit + 1 == parts)
                        .clicked()
                    {
                        next = Some(edit + 1);
                    }
                }
            });
        if let Some(edit) = next {
            self.choose_turn_edit(selected, edit);
        } else if notes_changed {
            self.sync_turn_notes();
        }
        ui.separator();
        if !self.workspace.error.is_empty() {
            ui.text(&self.workspace.error).w_fill().text_sm();
            return;
        }
        let zh = assets::current_language().starts_with("zh");
        ui.row().w_fill().px(10).py(6).children(|ui| {
            ui.text(if zh {
                "点击行号，将评论加入草稿"
            } else {
                "Click a line number to comment in your draft"
            })
            .text_size(12.)
            .muted()
            .w_fill();
        });
        self.review_notes_bar(ui);
        let revision = self.workspace.detail_revision;
        ui.key(("turn-diff", revision), |ui| self.diff_ui(ui));
        self.review_composer(ui);
    }

    pub(super) fn turn_tree(&mut self, ui: &mut Ui<'_>) {
        let turn = self.workspace.turn.as_mut().unwrap();
        let mut clicked = None;
        let width = self.workspace.tree_width.unwrap_or(200.);
        // Leave room for the scrollbar and keep the counts aligned even on
        // deeply nested paths. Give up indentation before the file label.
        let indent = ((width - 120.) / 8.).clamp(0., 9.);
        ui.column()
            .w(width)
            .h_fill()
            .overflow_hidden()
            .children(|ui| {
                ui.list(turn.rows.len())
                    .estimated_row_height(30)
                    .fill()
                    .show(|ui, i| {
                        let row = &turn.rows[i];
                        let name = row.path.rsplit('/').next().unwrap_or(&row.path);
                        let active = row.file == Some(turn.selected);
                        let response = ui.action_row(&row.path, None, |ui, r| {
                            let theme = ui.theme();
                            let bg = if active {
                                theme.accent.alpha(0.12)
                            } else if r.hovered() {
                                theme.foreground.alpha(0.06)
                            } else {
                                theme.background
                            };
                            ui.row()
                                .w_fill()
                                .h(30)
                                .pl(6. + row.depth.min(5) as f32 * indent)
                                .pr(16)
                                .gap(4)
                                .bg(bg)
                                .items_center()
                                .children(|ui| {
                                    let icon = if row.file.is_some() {
                                        assets::file_icon(ui, name, 14., 0.)
                                            .unwrap_or_else(|| assets::icon(ui, "file", false))
                                    } else {
                                        assets::icon(
                                            ui,
                                            if turn.folded.contains(&row.path) {
                                                "chevron-right"
                                            } else {
                                                "chevron-down"
                                            },
                                            false,
                                        )
                                    };
                                    ui.image(&icon).size(14, 14);
                                    ui.text(name).text_sm().w_fill().truncate();
                                    if let Some(file) = row.file {
                                        counts(
                                            ui,
                                            turn.files[file].added,
                                            turn.files[file].deleted,
                                        );
                                    }
                                });
                        });
                        ui.tooltip(&response, &row.path);
                        if response.clicked() {
                            clicked = Some(i);
                        }
                    });
            });
        if let Some(i) = clicked {
            let row = &turn.rows[i];
            if let Some(at) = row.file {
                if at != turn.selected {
                    self.choose_turn_edit(at, 0);
                }
            } else {
                if !turn.folded.remove(&row.path) {
                    turn.folded.insert(row.path.clone());
                }
                turn.rebuild();
            }
            ui.request_repaint();
        }
    }
}
