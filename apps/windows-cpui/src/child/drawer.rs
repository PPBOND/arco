use super::directory::{Place, archived_row, row_action};
use super::*;

fn summary_for<'a>(
    product: &crate::application::Product,
    catalog: &'a [arco_proto::ThreadSummary],
    id: &str,
) -> Option<&'a arco_proto::ThreadSummary> {
    product
        .catalogue
        .ids
        .get(id)
        .and_then(|&index| catalog.get(index))
}

#[derive(Default)]
struct DrawerAction {
    close: bool,
    back: bool,
    full: bool,
    retry: bool,
    older: bool,
    child: Option<Action>,
    archived: bool,
    editor: Option<String>,
    picture: Option<crate::inline_images::Opening>,
    link: Option<String>,
    grown: crate::inline_images::Grown,
    toggle: Option<u64>,
    requests: Vec<(String, u64, u64)>,
    responses: Vec<(String, arco_proto::RequestResolution)>,
}

#[path = "drawer/timeline.rs"]
mod child_timeline;

impl Conversation {
    pub(crate) fn child_ui(&mut self, ui: &mut Ui<'_>) {
        let mut action = DrawerAction::default();
        if let Some(parent) = &self.child.list {
            self.child.directory.refresh(
                parent,
                self.product.catalogue.clock,
                self.child.directory_started,
                &self.product.catalogue.changes,
                &self.catalog,
                &self.timeline,
            );
        } else if self.child.nested.is_none() {
            self.child.directory.refresh_calls(&self.timeline);
        }
        ui.column().fill().gap(0).children(|ui| {
            if !self.workflows_open() && !self.previewing_task() {
                self.drawer_header(ui, &mut action);
                ui.separator();
            }
            if !self.child.error.is_empty() {
                ui.text(&self.child.error).w_fill().selectable();
                action.retry = ui
                    .button(assets::t("common.retry"))
                    .ghost()
                    .disabled(!self.product.connected)
                    .clicked();
            }
            if self.child.list.is_some() {
                self.child_directory(ui, &mut action);
            } else {
                if let Some(thread) = summary_for(&self.product, &self.catalog, &self.child.id)
                    && crate::child::refused(thread)
                {
                    ui.column()
                        .w_fill()
                        .p(8)
                        .children(|ui| crate::child::refused_note(ui, thread));
                }
                self.child_history_view(ui, &mut action);
            }
        });
        self.apply_drawer_action(ui, action);
    }

    fn drawer_header(&self, ui: &mut Ui<'_>, action: &mut DrawerAction) {
        let id = &self.child.id;
        let summary = summary_for(&self.product, &self.catalog, id);
        // Web: the child list header is `ps-4`; a single session's is `ps-2` with the back
        // button or an 8px spacer before the agent icon.
        ui.row()
            .w_fill()
            .h(48)
            .pl(if self.child.list.is_some() { 16 } else { 8 })
            .pr(crate::chrome::CAPTION_WIDTH)
            .gap(8)
            .items_center()
            .drag_window()
            .children(|ui| {
                if self.child.from_parent.is_some() {
                    action.back = assets::button(ui, "arrow-left", assets::t("drawer.backToList"));
                } else if self.child.list.is_none() {
                    ui.row().w(8).children(|_| {});
                }
                let agent = summary
                    .map(|t| t.agent_id.as_str())
                    .unwrap_or_else(|| id.split(':').next().unwrap_or("codex"));
                let image = assets::icon_color_at(
                    ui,
                    if self.child.list.is_some() {
                        "corner-down-right"
                    } else {
                        agent
                    },
                    self.child.list.is_none(),
                    ui.theme().muted_foreground,
                    16.,
                );
                ui.image(&image).size(16, 16);
                let title = self.drawer_title(summary);
                ui.text(title)
                    .w_fill()
                    .truncate()
                    .font_medium()
                    .text_size(14.);
                if self.child.list.is_none() {
                    for category in [
                        arco_proto::ConfigCategory::Model,
                        arco_proto::ConfigCategory::ThoughtLevel,
                    ] {
                        if let Some(option) = self
                            .child
                            .options
                            .iter()
                            .find(|o| o.category == category && !o.current_value.is_empty())
                        {
                            let label = option
                                .choices
                                .iter()
                                .find(|c| c.value == option.current_value)
                                .map_or(option.current_value.as_str(), |c| c.name.as_str());
                            ui.text(label).truncate().text_size(12.);
                        }
                    }
                }
                if let Some(launch) = self.nested_launch(summary) {
                    outcome_icon(ui, summary, false, None, false, launch.outcome);
                } else if self.child.list.is_none() && self.child.nested.is_none() {
                    let (call, running, settled) = self.child_launch(id);
                    outcome_icon(
                        ui,
                        summary,
                        settled,
                        call,
                        running,
                        self.timeline
                            .projection
                            .latest_child_outcome(id, &self.selected),
                    );
                }
                if self.child.list.is_none() {
                    if summary.is_some_and(stoppable) && stop_button(ui) {
                        action.child = Some(Action::Stop(id.clone()));
                    }
                    action.full = Self::open_full_button(ui);
                }
                action.close = assets::button(ui, "x", assets::t("common.close"));
            });
    }
    fn nested_launch(&self, summary: Option<&arco_proto::ThreadSummary>) -> Option<&NestedLaunch> {
        self.child.nested.as_ref().filter(|launch| {
            summary
                .and_then(|s| s.parent.as_ref())
                .is_none_or(|p| p.thread_id == launch.parent)
        })
    }

    pub(super) fn drawer_title(&self, summary: Option<&arco_proto::ThreadSummary>) -> String {
        self.child
            .list
            .as_ref()
            .map(|parent| {
                assets::t("drawer.children").replace(
                    "{n}",
                    &self
                        .child
                        .directory
                        .children
                        .len()
                        .max(
                            self.product
                                .catalogue
                                .ids
                                .get(parent)
                                .and_then(|&at| self.catalog.get(at))
                                .map_or(0, |parent| parent.child_count as usize),
                        )
                        .to_string(),
                )
            })
            .unwrap_or_else(|| {
                let title = if self.child.nested.is_some() {
                    task_title_with_description(
                        summary,
                        self.nested_launch(summary)
                            .and_then(|launch| launch.description.as_deref()),
                    )
                } else {
                    task_title(summary, self.child_launch(&self.child.id).0)
                };
                if title.is_empty() {
                    assets::t("drawer.child").into()
                } else {
                    crate::single_line(title)
                }
            })
    }
    fn open_full_button(ui: &mut Ui<'_>) -> bool {
        let icon =
            assets::icon_color_at(ui, "external-link", false, ui.theme().muted_foreground, 14.);
        // Web `size="xs" variant="ghost-muted"`: 24px, muted, `bg-accent` hover.
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.font_size_sm = 12.;
        theme.radius = theme.radius_sm;
        theme.spacing = 5.6;
        theme.foreground = theme.muted_foreground;
        theme.muted = assets::color(&assets::current_palette()["accent"]);
        ui.with_theme(theme, |ui| {
            ui.button(assets::t("drawer.openFull"))
                .icon(&icon)
                .icon_size(14.)
                .small()
                .ghost()
                .clicked()
        })
    }
    fn child_directory(&self, ui: &mut Ui<'_>, action: &mut DrawerAction) {
        let now = crate::wall_time::now_ms();
        ui.request_repaint_after(std::time::Duration::from_secs(30));
        let directory = &self.child.directory;
        let loading = self.child.loading;
        let more = self.child.cursor.is_some();
        let count = directory.children.len();
        let unfolded = self.child.unfolded == self.child.list;
        ui.list(directory.rows(unfolded))
            .estimated_row_height(40)
            .fill()
            .row_key(|at| directory.key(at, unfolded))
            .show(|ui, at| {
                ui.column().w_fill().px(8).children(|ui| {
                    let place = directory.place(at, unfolded);
                    if matches!(place, Place::Archived) {
                        let count = directory.archived();
                        action.archived |= archived_row(ui, count, unfolded);
                        return;
                    }
                    let Place::Child(at) = place else {
                        if loading {
                            crate::activity::loading(ui, 16.);
                        } else if self.child.error_kind == Some(ErrorKind::Directory) {
                            // The header owns the retry. Don't also claim the list is empty.
                            return;
                        } else if more {
                            action.older = ui
                                .button(assets::t("sidebar.loadOlder"))
                                .ghost()
                                .disabled(!self.product.connected)
                                .clicked();
                        } else if count == 0 {
                            // Web: `px-2 py-6 text-center text-sm` muted.
                            ui.row().w_fill().px(8).py(24).children(|ui| {
                                ui.text(assets::t("drawer.noChildren"))
                                    .muted()
                                    .text_align(cpui::Align::Center)
                                    .w_fill();
                            });
                        }
                        return;
                    };
                    ui.row().w_fill().gap(2).items_center().children(|ui| {
                        self.directory_entry(ui, at, now, action);
                    });
                });
            });
    }
    /// The step that started a child, whether it runs, and whether it is of a turn that ended
    /// where nobody watched.
    fn child_launch(&self, id: &str) -> (Option<&ToolCall>, bool, bool) {
        let call = self
            .child
            .directory
            .calls
            .get(id)
            .and_then(|(ordinal, id)| self.timeline.tools.get(id).map(|tool| (*ordinal, tool)));
        let cutoff = work_log::cutoff(self.product.thread.as_ref(), self.timeline.last_end);
        let running = call
            .is_some_and(|(ordinal, tool)| work_log::is_running(tool.call.status, ordinal, cutoff));
        let settled = call.is_some_and(|(at, _)| cutoff.is_some_and(|end| at <= end));
        (call.map(|(_, tool)| &tool.call), running, settled)
    }
    fn directory_entry(&self, ui: &mut Ui<'_>, at: usize, now: i64, action: &mut DrawerAction) {
        let id = &self.child.directory.children[at];
        let Some(child) = summary_for(&self.product, &self.catalog, id) else {
            return;
        };
        let (call, running, settled) = self.child_launch(id);
        let title = task_title(Some(child), call);
        let mut state = None;
        let row = ui.action_row(title, None, |ui, response| {
            let theme = ui.theme();
            ui.row()
                .w_fill()
                .h(40)
                .px(8)
                .gap(10)
                .items_center()
                .rounded(6)
                .bg(if response.hovered() {
                    assets::color(&assets::current_palette()["accent"]).alpha(0.6)
                } else {
                    theme.background
                })
                .children(|ui| {
                    Self::child_label(ui, child, title);
                    if let Some(folder) = self.worktree_of(child) {
                        let mark = theme.muted_foreground;
                        let mark = assets::icon_color_at(ui, "folder-git-2", false, mark, 14.);
                        ui.image(&mark).size(14, 14).tooltip(folder);
                    }
                    state = outcome_icon(
                        ui,
                        Some(child),
                        settled,
                        call,
                        running,
                        self.timeline
                            .projection
                            .latest_child_outcome(&child.id, &self.selected),
                    );
                    // Wide enough for a date, so that the marks before it stand in one line.
                    ui.text(relative_time(child.updated_at, now, &self.product.prefs))
                        .w(52.)
                        .text_align(cpui::Align::End)
                        .truncate()
                        .text_size(12.)
                        .tabular_nums(true)
                        .muted();
                });
        });
        if let Some(label) = state {
            ui.aria_description(&row, label);
        }
        if row.clicked() {
            action.child = Some(Action::Preview(child.id.clone()));
        }
        if let Some(chosen) = row_action(ui, child) {
            action.child = Some(chosen);
        }
    }
    fn child_label(ui: &mut Ui<'_>, child: &arco_proto::ThreadSummary, title: &str) {
        let theme = ui.theme();
        let image =
            assets::icon_color_at(ui, &child.agent_id, true, ui.theme().muted_foreground, 16.);
        ui.image(&image).size(16, 16);
        ui.text(title)
            .text_size(14.)
            .w_fill()
            .truncate()
            .tooltip(title);
        if let Some(link) = &child.parent
            && link.call_id.is_none()
        {
            ui.text(assets::t(if link.delegated {
                "drawer.child"
            } else {
                match link.confidence {
                    arco_proto::LinkConfidence::Exact => "drawer.link.exact",
                    arco_proto::LinkConfidence::Prompt => "drawer.link.prompt",
                    arco_proto::LinkConfidence::Heuristic => "drawer.link.heuristic",
                }
            }))
            .text_size(11.)
            .text_color(theme.muted_foreground.alpha(0.8));
        }
    }
    pub(super) fn preview_from_drawer(&mut self, id: String) {
        if id == self.selected || id == self.child.id {
            return;
        }
        if let Some(parent) = self.child.list.clone() {
            self.open_child(id, Some(parent));
            return;
        }
        // Keep only the direct parent's presentation data when replacing its timeline.
        let parent = self.child.id.clone();
        let timeline = &self.child.timeline;
        let launch = timeline.tool_rows.iter().rev().find_map(|(at, key)| {
            let call = &timeline.tools.get(key)?.call;
            call.child_thread_ids.contains(&id).then_some((*at, call))
        });
        let cutoff = work_log::cutoff(
            summary_for(&self.product, &self.catalog, &parent),
            timeline.last_end,
        );
        let running =
            launch.is_some_and(|(at, call)| work_log::is_running(call.status, at, cutoff));
        let settled = launch.is_some_and(|(at, _)| cutoff.is_some_and(|end| at <= end));
        let call = launch.map(|(_, call)| call);
        let outcome = resolved_outcome(
            settled.then_some(ThreadStatus::Idle),
            call,
            running,
            timeline.projection.latest_child_outcome(&id, &parent),
        );
        let description = call.and_then(task_description).map(str::to_owned);
        self.open_child(id, None);
        self.child.nested = Some(NestedLaunch {
            parent,
            description,
            outcome,
        });
    }

    fn apply_drawer_action(&mut self, ui: &mut Ui<'_>, action: DrawerAction) {
        let DrawerAction {
            close,
            full,
            back,
            child,
            retry,
            toggle,
            older,
            archived,
            requests,
            responses,
            link,
            picture: _,
            grown: _,
            editor,
        } = action;
        if archived {
            let shown = self.child.unfolded == self.child.list;
            self.child.unfolded = self.child.list.clone().filter(|_| !shown);
            return;
        }
        if close {
            self.close_child();
            return;
        }
        if full {
            let id = self.child.id.clone();
            self.close_child();
            self.open(id.clone());
            self.locate_session(&id);
            return;
        }
        if back && let Some(parent) = self.child.from_parent.clone() {
            self.open_children(parent);
            return;
        }
        if let Some(child) = child {
            match child {
                Action::Open(id) => {
                    self.open(id.clone());
                    self.locate_session(&id);
                }
                Action::Preview(id) => self.preview_from_drawer(id),
                Action::Stop(id) => self.stop_child(&id),
                Action::Archive(id, away) => self.archive_child(&id, away),
            }
            return;
        }
        if retry {
            self.retry_child_read();
            return;
        }
        if let Some(ordinal) = toggle {
            self.child.timeline.projection.toggle(ordinal);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if let Some((ordinal, part)) = self.child.timeline.user_folds.code.take() {
            self.child.timeline.click_code(ordinal, part, ui.waker());
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if older {
            self.child_earlier();
        }
        self.dispatch_child_requests(requests, responses);
        if link.is_some() || editor.is_some() {
            self.open_child_target(ui, link, editor);
        }
    }
    fn dispatch_child_requests(
        &mut self,
        requests: Vec<(String, u64, u64)>,
        responses: Vec<(String, arco_proto::RequestResolution)>,
    ) {
        for (id, ordinal, revision) in requests {
            self.rpc(
                "threads.items",
                json!({
                    "threadId": self.child.id, "before": ordinal + 1, "limit": 1,
                    "snapshotSeq": self.child.snapshot_seq
                }),
                Pending::Child {
                    epoch: self.child.epoch,
                    read: Read::Tool {
                        id,
                        ordinal,
                        revision,
                    },
                },
            );
        }
        for (request_id, resolution) in responses {
            self.child
                .clear_error(ErrorKind::Response(request_id.clone()));
            self.child.responding.insert(request_id.clone());
            self.rpc(
                "threads.respond",
                json!({"threadId":self.child.id,"requestId":request_id,"resolution":resolution}),
                Pending::Child {
                    epoch: self.child.epoch,
                    read: Read::Respond { id: request_id },
                },
            );
        }
    }
    fn open_child_target(&mut self, ui: &mut Ui<'_>, link: Option<String>, editor: Option<String>) {
        let id = &self.child.id;
        let summary = summary_for(&self.product, &self.catalog, id);
        let cwd = summary
            .and_then(|thread| thread.cwd.clone())
            .unwrap_or_default();
        if let Some(link) = link
            && !self.web_link(ui, &link)
            && !self.file_link_action(ui, &link, Some(&cwd))
        {
            self.open_link_at(&link, cwd.clone());
        }
        if let Some(path) = editor {
            self.action(
                "workspace.openExternal",
                json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
    }
}
