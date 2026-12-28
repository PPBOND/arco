use super::*;

impl Conversation {
    fn sidebar_pending(&self, field: &str, id: &str) -> bool {
        self.product.pending.values().any(|pending| {
            matches!(pending, crate::application::Pending::Action {
                method: "threads.update" | "threads.fork" | "threads.detach" | "threads.setDeleted"
                    | "projects.update" | "projects.remove" | "projects.archiveThreads",
                params, ..
            } if params[field] == id)
        })
    }

    pub(super) fn sidebar_project(&mut self, ui: &mut Ui<'_>, entry: &Row, hover: cpui::Color) {
        let Row::Project(path, name, open, count, state, running) = entry else {
            return;
        };
        ui.row()
            .w_fill()
            .pl(grid::START + 2.)
            .pr(grid::EDGE)
            .h(36)
            .items_center()
            .gap(0)
            .children(|ui| {
                let icon = assets::icon_color_at(
                    ui,
                    if *open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    false,
                    ui.theme().muted_foreground,
                    12.,
                );
                let arrow = ui
                    .image(&icon)
                    .button(format!("{}: {name}", assets::t("sidebar.projects")))
                    .size(12, 12)
                    .response();
                let alert = state.filter(|m| *m != model::Mark::Running);
                let response = project_button(ui, name, alert, running.any, hover);
                // The rows below an open project speak for themselves.
                if let Some(alert) = alert.filter(|_| !*open) {
                    project_mark(ui, alert);
                }
                let marks = &self.product.sidebar.marks;
                let runs = marks.claim(
                    response.rect(),
                    &self.product.catalogue.ids,
                    &running.unlisted,
                );
                if self.sidebar_pending("path", path) {
                    saving_mark(ui);
                } else if runs {
                    thread_mark(ui, model::Mark::Running);
                }
                // Keep the targets alive when the pointer leaves the shrinking title
                // for a button or for the dropdown anchored to it.
                let rect = response.rect();
                let over_row = ui.pointer().is_some_and(|(x, y)| {
                    rect.h > 0.
                        && (y - rect.y - rect.h / 2.).abs() < 18.
                        && x >= arrow.rect().x - 12.
                        && x < arrow.rect().x + ui.available_width() + 18.
                });
                let menu_open = ui.local("project-menu", || false);
                if over_row || menu_open || response.focused() || ui.input().touch {
                    let open = self.project_quick_actions(ui, path, name);
                    if open != menu_open {
                        ui.local_mut("project-menu", || false, |v| *v = open);
                    }
                } else {
                    let slot = ui.row().pr(grid::END - grid::EDGE);
                    slot.children(|ui| {
                        if *count > 0 {
                            count_slot(ui, *count);
                        }
                    });
                }
                if response.clicked() || arrow.clicked() {
                    #[cfg(windows)]
                    self.return_local();
                    let mut expanded = self.product.prefs["projectExpanded"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    expanded.insert(path.clone(), json!(!open));
                    self.pref("projectExpanded", json!(expanded));
                    if !open
                        && (!self.product.catalogue.loaded
                            || self.product.catalogue.cursor.is_some())
                    {
                        self.load_project_group(path);
                    }
                }
                ui.context_menu(&response)
                    .children(|ui| self.project_context(ui, path, name));
            });
    }
    fn start_project_thread(&mut self, path: &str) {
        #[cfg(windows)]
        self.return_local();
        self.new_thread(Some(path.to_owned()));
    }

    fn project_quick_actions(&mut self, ui: &mut Ui<'_>, path: &str, name: &str) -> bool {
        let more = assets::t("thread.more");
        let icon = assets::icon(ui, "ellipsis", false);
        let trigger = ui
            .button(format!("{more} · {name}"))
            .icon(&icon)
            .icon_only()
            .icon_size(15.)
            .ghost()
            .small()
            .tooltip(more)
            .response();
        let shown = ui
            .dropdown_menu(&trigger)
            .children(|ui| self.project_context(ui, path, name))
            .is_some();
        if self
            .project_by_key(&path_key(path))
            .is_none_or(|p| p.exists)
        {
            let label = assets::t("sidebar.newThreadIn").replace("{name}", name);
            if assets::button(ui, "plus", label) {
                self.start_project_thread(path);
            }
        }
        shown
    }

    fn project_context(&mut self, ui: &mut Ui<'_>, path: &str, name: &str) {
        use assets::context_action as item;
        let (pinned, hidden, added) = self
            .project_by_key(&path_key(path))
            .map(|project| (project.pinned, project.hidden, project.added))
            .unwrap_or_default();
        if item(
            ui,
            "square-pen",
            assets::t("sidebar.newThread"),
            true,
            false,
        ) {
            self.start_project_thread(path);
        }
        if item(ui, "folder-open", assets::t("open.reveal"), true, false) {
            self.action(
                "workspace.openExternal",
                json!({"cwd":path,"target":"folder"}),
            );
        }
        ui.menu_separator();
        if self.sidebar_pending("path", path) {
            ui.menu_item(assets::t("common.loading")).disabled(true);
            return;
        }
        if item(ui, "pencil", assets::t("thread.rename"), true, false) {
            self.begin_rename(ui, "project", path, name);
        }
        if item(
            ui,
            "pin",
            assets::t(if pinned {
                "sidebar.unpin"
            } else {
                "sidebar.pin"
            }),
            true,
            false,
        ) {
            self.action("projects.update", json!({"path":path,"pinned":!pinned}));
        }
        if item(
            ui,
            if hidden { "eye" } else { "panel-left-close" },
            assets::t(if hidden {
                "sidebar.unhide"
            } else {
                "sidebar.hide"
            }),
            true,
            false,
        ) {
            self.action("projects.update", json!({"path":path,"hidden":!hidden}));
        }
        self.project_removal(ui, path, added);
    }
    fn project_removal(&mut self, ui: &mut Ui<'_>, path: &str, added: bool) {
        use assets::context_action as item;
        ui.menu_separator();
        if item(
            ui,
            "archive",
            assets::t("sidebar.archiveProjectThreads"),
            true,
            false,
        ) {
            self.product.dialogs.confirm = Some((
                "projects.archiveThreads",
                json!({"path":path}),
                assets::text(&self.product.prefs, "sidebar.archiveProjectTitle"),
            ));
        }
        if added && item(ui, "folder-x", assets::t("sidebar.remove"), true, true) {
            self.action("projects.remove", json!({"path":path}));
        }
    }

    pub(super) fn sidebar_thread(
        &mut self,
        ui: &mut Ui<'_>,
        thread: &ThreadSummary,
        depth: usize,
        context: Option<&str>,
        nested: bool,
        colors: RowColors,
    ) {
        let RowColors { item_hover, .. } = colors;
        let stable = self.product.continuity.logical.root(&thread.id);
        let root = (stable != thread.id).then(|| stable.to_owned());
        let stable = root.as_deref().unwrap_or(&thread.id);
        let active = stable == self.product.continuity.logical.root(self.sidebar_target());
        #[cfg(windows)]
        let active = active && !self.remote_active();
        let standing = match active {
            true => Standing::Focused,
            false if self.cards() && self.is_open(stable) => Standing::Beside,
            false => Standing::Closed,
        };
        ui.key(stable, |ui| {
            let icon = assets::sidebar_agent_icon(ui, &thread.agent_id);
            let current = self.sidebar_target();
            #[cfg(windows)]
            let current = if self.remote_active() { "" } else { current };
            let mut selected = current;
            let mut theme = ui.theme();
            // Project threads use one extra indent. Recent and pinned copies stay flush.
            theme.radius_sm = ROUND;
            theme.spacing = grid::PAD;
            // The item fills its line with this color, which is the card's for the open conversation.
            theme.muted = if active {
                assets::color(&assets::current_palette()["sidebarRowActive"])
            } else {
                item_hover
            };
            let indent = thread_indent(ui, nested, depth);
            let (response, toggle) = self.thread_content(
                ui,
                thread,
                context,
                standing,
                (&icon, theme, indent),
                &mut selected,
            );
            let changed = selected != current || response.clicked() && thread.id == self.child.id;
            let moved = self.product.sidebar.places.slid(&response);
            // Enter opens the row that has the focus, wherever it is.
            let slid = moved && ui.input().released;
            let chose = changed && !slid;
            if toggle && !slid {
                self.toggle_children(&thread.id);
            }
            if response.clicked() && !slid {
                #[cfg(windows)]
                self.return_local();
                self.product.settings_page = None;
                self.product.workflows.page = None;
            }
            if chose {
                if !self.child.id.is_empty() {
                    self.close_child();
                }
                let target = self
                    .product
                    .continuity
                    .logical
                    .active(&thread.id)
                    .to_owned();
                self.open_from(ui, target);
            }
            if !(moved && ui.input().secondary) {
                ui.context_menu(&response)
                    .children(|ui| self.thread_context(ui, thread));
            }
        });
    }

    fn thread_content<'a>(
        &self,
        ui: &mut Ui<'_>,
        thread: &'a ThreadSummary,
        context: Option<&str>,
        standing: Standing,
        (icon, theme, indent): (&cpui::Bitmap, cpui::Theme, f32),
        selected: &mut &'a str,
    ) -> (cpui::Response, bool) {
        let mut toggle = false;
        let response = ui
            .row()
            .w_fill()
            .h(34)
            .pl(indent)
            .pr(grid::EDGE)
            .items_center()
            .children(|ui| {
                let mut state = model::mark(thread, &self.product.prefs);
                // A folded parent stands for the sessions below it.
                let sidebar = &self.product.sidebar;
                let below = sidebar
                    .busy_children
                    .get(&thread.id)
                    .filter(|_| !sidebar.children_open.contains(&thread.id));
                if below.is_some() && matches!(state, None | Some(model::Mark::Unread)) {
                    state = Some(model::Mark::Running);
                }
                let saving = self.sidebar_pending("threadId", &thread.id);
                // A button at the end has its own room around the icon.
                let button_last = thread.child_count > 0 && state.is_none() && !saving;
                // The title needs the room where the row has more to show than its time.
                let aged =
                    thread.child_count == 0 && state.is_none() && !saving && context.is_none();
                let end = if button_last {
                    0.
                } else {
                    grid::END - grid::EDGE
                };
                let row = ui.row().w_fill().h(32).pr(end).rounded(ROUND);
                let mut row = row.items_center().gap(2);
                row = match standing {
                    Standing::Focused => open_row(row, &theme),
                    Standing::Beside => {
                        let card = assets::color(&assets::current_palette()["sidebarRowActive"]);
                        row.bg(card.alpha(card.a * 0.5))
                    }
                    Standing::Closed => row,
                };
                row.children(|ui| {
                    ui.with_theme(theme, |ui| {
                        let title = &self.title_owner(thread).title;
                        let item = ui
                            .sidebar_item(selected, thread.id.as_str(), title)
                            .icon(icon);
                        let response = match state {
                            Some(state) => item.aria_description(mark_label(state)),
                            None => item,
                        }
                        .response();
                        if let Some(context) = context {
                            ui.row().max_w(88).pr(4).children(|ui| {
                                ui.text(context).text_size(12.).muted().truncate();
                            });
                        }
                        toggle = self.child_toggle(ui, thread);
                        let running = state == Some(model::Mark::Running);
                        let own = (saving || thread.status == arco_proto::ThreadStatus::Running)
                            .then_some(&thread.id);
                        let runs = own.into_iter().chain(below.into_iter().flatten());
                        let index = &self.product.catalogue.ids;
                        let moves = (saving || running)
                            && sidebar.marks.claim(response.rect(), index, runs);
                        if saving && moves {
                            saving_mark(ui);
                        } else if let Some(mark) = state.filter(|_| moves || !running) {
                            thread_mark(ui, mark);
                        }
                        if aged {
                            age(ui, thread.updated_at, &self.product.prefs);
                        }
                        response
                    })
                })
            });
        (response, toggle)
    }

    fn thread_context(&mut self, ui: &mut Ui<'_>, thread: &ThreadSummary) {
        use assets::context_action as item;
        self.split_menu(ui, thread);
        let available = !self.sidebar_pending("threadId", &thread.id);
        let owner = self.title_owner(thread);
        let rename =
            available && (owner.id == thread.id || !self.sidebar_pending("threadId", &owner.id));
        if item(ui, "pencil", assets::t("thread.rename"), rename, false) {
            let (id, title) = (owner.id.clone(), owner.title.clone());
            self.begin_rename(ui, "thread", &id, &title);
        }
        if item(
            ui,
            "pin",
            assets::t(if thread.pinned {
                "thread.unpin"
            } else {
                "thread.pin"
            }),
            available,
            false,
        ) {
            self.action(
                "threads.update",
                json!({"threadId":thread.id,"pinned":!thread.pinned}),
            );
        }
        if item(
            ui,
            if thread.archived {
                "rotate-ccw"
            } else {
                "archive"
            },
            assets::t(if thread.archived {
                "thread.unarchive"
            } else {
                "thread.archive"
            }),
            available,
            false,
        ) {
            self.action(
                "threads.update",
                json!({"threadId":thread.id,"archived":!thread.archived}),
            );
        }
        self.thread_actions(ui, thread, available);
    }
    /// Shows the conversation beside those on the screen, or takes it off again.
    fn split_menu(&mut self, ui: &mut Ui<'_>, thread: &ThreadSummary) {
        use assets::context_action as item;
        let open = self.is_open(&thread.id);
        if open && !self.split.many() {
            return;
        }
        if open {
            if item(ui, "columns-2", assets::t("split.close"), true, false) {
                self.close_split_of(&thread.id);
            }
        } else if item(
            ui,
            "columns-2",
            assets::t("split.open"),
            !self.split.full(),
            false,
        ) {
            #[cfg(windows)]
            self.return_local();
            let target = self.product.continuity.logical.active(&thread.id);
            self.open_beside(target.to_owned());
        }
        ui.menu_separator();
    }
    fn thread_actions(&mut self, ui: &mut Ui<'_>, thread: &ThreadSummary, available: bool) {
        use assets::context_action as item;
        let idle =
            available && self.product.connected && !crate::work_projection::running(Some(thread));
        let can_fork = idle
            && thread.resumable
            && self
                .product
                .agents
                .iter()
                .find(|agent| agent.id == thread.agent_id)
                .is_some_and(|agent| agent.capabilities.fork.whole);
        ui.menu_separator();
        if item(ui, "copy", assets::t("thread.copyId"), true, false) {
            self.copy_session_id(ui, &thread.id);
        }
        if let Some(parent) = crate::child::parent_session(thread)
            && item(
                ui,
                "corner-down-left",
                assets::t("thread.parent"),
                true,
                false,
            )
        {
            self.open(parent.to_owned());
        }
        if item(
            ui,
            "layers",
            assets::t("drawer.child"),
            thread.child_count > 0,
            false,
        ) {
            self.toggle_children(&thread.id);
        }
        if item(ui, "git-fork", assets::t("thread.fork"), can_fork, false) {
            self.action("threads.fork", json!({"threadId":thread.id}));
        }
        if item(
            ui,
            "unplug",
            assets::t("thread.detach"),
            idle && thread.live,
            false,
        ) {
            self.action("threads.detach", json!({"threadId":thread.id}));
        }
        self.thread_removal(ui, thread, available);
    }
    fn thread_removal(&mut self, ui: &mut Ui<'_>, thread: &ThreadSummary, available: bool) {
        use assets::context_action as item;
        ui.menu_separator();
        if item(ui, "trash-2", assets::t("thread.delete"), available, true) {
            self.product.dialogs.confirm = Some((
                "threads.setDeleted",
                json!({"threadId":thread.id,"deleted":true}),
                format!("{} · {}", assets::t("thread.delete"), thread.title),
            ));
        }
    }
    /// Copies the ID by which the agent itself knows the conversation, as `codex resume` takes
    /// it. After a change of model that is the session in use, which the row also opens.
    pub(crate) fn copy_session_id(&self, ui: &mut Ui<'_>, thread: &str) {
        let id = self.product.continuity.logical.active(thread);
        ui.copy_text(id.split_once(':').map_or(id, |(_, native)| native));
        ui.toast(assets::t("common.copied")).success();
    }
    fn child_toggle(&self, ui: &mut Ui<'_>, thread: &ThreadSummary) -> bool {
        if thread.child_count > 0 {
            let open = self.product.sidebar.children_open.contains(&thread.id);
            let label = assets::text(&self.product.prefs, "sidebar.children")
                .replace("{n}", &thread.child_count.to_string());
            if assets::button(
                ui,
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                &label,
            ) {
                return true;
            }
        }
        false
    }
}

/// Where a conversation is on the screen.
#[derive(Clone, Copy)]
enum Standing {
    Focused,
    /// In another pane of a split window.
    Beside,
    Closed,
}

fn thread_indent(ui: &mut Ui<'_>, nested: bool, depth: usize) -> f32 {
    let left = if nested { grid::OPENED } else { grid::START } - grid::PAD;
    if depth == 0 {
        return left;
    }
    (left + depth.min(6) as f32 * 16.).min((ui.available_width() - 128.).max(left))
}
