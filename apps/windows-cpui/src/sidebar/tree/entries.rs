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

    pub(super) fn sidebar_project(
        &mut self,
        ui: &mut Ui<'_>,
        entry: &Row,
        hover: cpui::Color,
        width: f32,
    ) {
        let Row::Project(path, name, open, count, state, running) = entry else {
            return;
        };
        // The same rhythm as the conversations: a fill of 32 px and 2 px to the next one.
        const HEIGHT: f32 = 34.;
        ui.row()
            .w_fill()
            .px(grid::EDGE)
            .h(HEIGHT)
            .items_center()
            .gap(0)
            .children(|ui| {
                let menu_open = ui.local("project-menu", || false);
                // Keep the targets alive when the pointer leaves the shrinking title
                // for a button or for the dropdown anchored to it.
                let lit = |ui: &Ui<'_>, row: &cpui::Response| {
                    let rect = row.rect();
                    let over = ui.pointer().is_some_and(|(x, y)| {
                        rect.h > 0.
                            && (y - rect.y - rect.h / 2.).abs() < HEIGHT / 2.
                            && (0.0..width).contains(&(x - rect.x + grid::EDGE))
                    });
                    over || menu_open || row.focused() || ui.input().touch
                };
                let alert = state.filter(|m| *m != model::Mark::Running);
                let state = (alert, running.any);
                let response = project_button(ui, name, *open, state, hover, lit);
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
                if lit(ui, &response) {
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
                if response.clicked() {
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
        context: Option<&str>,
        level: Level,
        hover: cpui::Color,
    ) {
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
            theme.radius_sm = ROUND;
            theme.spacing = grid::PAD;
            // The whole row has the fill, also the room before the icon. The item paints its part
            // of it once more, so it needs the same color.
            theme.muted = if active {
                assets::color(&assets::current_palette()["sidebarRowActive"])
            } else {
                hover
            };
            let (response, clicked, toggle) = self.thread_content(
                ui,
                thread,
                context,
                standing,
                (&icon, theme, level, hover),
                &mut selected,
            );
            let changed = selected != current || clicked && thread.id == self.child.id;
            let moved = self.product.sidebar.places.slid(&response);
            // Enter opens the row that has the focus, wherever it is.
            let slid = moved && ui.input().released;
            let chose = changed && !slid;
            if toggle && !slid {
                self.toggle_children(&thread.id);
            }
            if clicked && !slid {
                self.product.usage_board.open = false;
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
        (icon, theme, level, hover): (&cpui::Bitmap, cpui::Theme, Level, cpui::Color),
        selected: &mut &'a str,
    ) -> (cpui::Response, bool, bool) {
        const GAP: f32 = 2.;
        let (mut toggle, mut lead) = (false, false);
        // The arrow stands before the icon where a project leaves room for it, and else at the end.
        let leads = thread.child_count > 0 && level.nested && level.depth == 0;
        let response = ui
            .row()
            .w_fill()
            .h(THREAD_ROW)
            .px(grid::EDGE)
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
                let ends = thread.child_count > 0 && !leads;
                // The title needs the room where the row has more to show than its time.
                let aged = state.is_none() && !saving && context.is_none();
                // An arrow that stands last has its own room around it.
                let last = ends && state.is_none() && !saving && !aged;
                let end = if last { 2. } else { grid::END - grid::EDGE };
                let indent = level.icon() - grid::PAD - grid::EDGE;
                let row = ui.row().w_fill().h(32).pl(indent).pr(end).rounded(ROUND);
                let mut row = row.items_center().gap(GAP);
                row = match standing {
                    Standing::Focused => open_row(row, &theme),
                    Standing::Beside => {
                        let card = assets::color(&assets::current_palette()["sidebarRowActive"]);
                        row.bg(card.alpha(card.a * 0.5))
                    }
                    Standing::Closed => row.hover(|style| style.bg(hover)),
                };
                let (response, fill) = row.children_with_response(|ui| {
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
                        if ends {
                            toggle = self.child_toggle(ui, thread);
                        } else if leads && !sidebar.children_open.contains(&thread.id) {
                            ui.row().pr(4).children(|ui| {
                                let count = ui.text(thread.child_count).text_size(12.);
                                count.tabular_nums(true).muted();
                            });
                        }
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
                });
                // The fill already receives pointer events. Reuse its left padding
                // instead of laying out a separate hit target on every row.
                if indent > 0.
                    && ui
                        .pointer()
                        .is_some_and(|(x, _)| x < fill.rect().x + indent)
                {
                    if fill.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if fill.clicked() {
                        lead = true;
                        *selected = thread.id.as_str();
                    }
                }
                // Above the fill, which reaches below them.
                if leads {
                    let left = level.icon() - 1. - LEAD;
                    let place = ui.row().absolute().left(left).top((THREAD_ROW - LEAD) / 2.);
                    place.children(|ui| toggle = self.child_arrow(ui, thread));
                }
                level.lines(ui, THREAD_ROW, true);
                response
            });
        let clicked = lead
            || response.clicked()
            || ui.key_pressed_on(&response, cpui::Key::Enter)
            || ui.key_pressed_on(&response, cpui::Key::Space);
        (response, clicked, toggle)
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
    /// What unfolds the child sessions of a conversation is called, and whether they show.
    fn children_label(&self, thread: &ThreadSummary) -> (String, bool) {
        let label = assets::text(&self.product.prefs, "sidebar.children")
            .replace("{n}", &thread.child_count.to_string());
        let open = self.product.sidebar.children_open.contains(&thread.id);
        (label, open)
    }

    /// The arrow before the icon of a conversation that has child sessions.
    fn child_arrow(&self, ui: &mut Ui<'_>, thread: &ThreadSummary) -> bool {
        let (label, open) = self.children_label(thread);
        let icon = assets::icon(ui, chevron(open), false);
        let mut theme = ui.theme();
        theme.control_height_sm = LEAD;
        theme.radius = 4.;
        ui.with_theme(theme, |ui| {
            ui.button(&label)
                .icon(&icon)
                .icon_only()
                .icon_size(grid::ARROW)
                .ghost()
                .small()
                .expanded(open)
                .tooltip(&label)
                .clicked()
        })
    }

    /// The same at the end of a row that has no room there, with the number of child sessions.
    fn child_toggle(&self, ui: &mut Ui<'_>, thread: &ThreadSummary) -> bool {
        const ARROW: f32 = 11.;
        let (label, open) = self.children_label(thread);
        let count = thread.child_count.to_string();
        let icon = assets::icon(ui, chevron(open), false);
        let words = ui.font_system().measure(cpui::Font::ui(11.5), &count);
        let place = ui.row().w(words.ceil() + ARROW + 11.);
        let response = place.children(|ui| {
            ui.disclosure_row(&label, Some(open), |ui, row| {
                let theme = ui.theme();
                let lit = if row.hovered() { 0.07 } else { 0. };
                let fill = theme.foreground.alpha(lit);
                let line = ui.row().w_fill().h(20).px(4).gap(2).rounded(4).bg(fill);
                line.items_center().children(|ui| {
                    ui.text(&count).text_size(11.5).tabular_nums(true).muted();
                    ui.spacer();
                    ui.image(&icon).size(ARROW, ARROW);
                });
            })
        });
        ui.tooltip(&response, &label);
        response.clicked()
    }
}

fn chevron(open: bool) -> &'static str {
    if open {
        "chevron-down"
    } else {
        "chevron-right"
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

const THREAD_ROW: f32 = 34.;
/// The side of the arrow's button before an icon.
const LEAD: f32 = 16.;

/// Where the row of a conversation stands: in a project or not, how far below another
/// conversation, and at which of these levels more rows follow.
#[derive(Clone, Copy)]
pub(super) struct Level {
    pub width: f32,
    pub nested: bool,
    pub depth: usize,
    pub below: u8,
}

impl Level {
    /// Where the icon starts in a sidebar of this width.
    fn visible_depth(self) -> usize {
        let room = (self.width - 120. - column(self.nested)).max(0.);
        self.depth
            .min(MOST_LEVELS)
            .min((room / grid::CHILD) as usize)
    }

    pub(super) fn icon(self) -> f32 {
        let left = column(self.nested);
        if self.depth == 0 {
            return left;
        }
        left + self.visible_depth() as f32 * grid::CHILD
    }

    /// The lines that lead here from the conversations above, over the whole height of the row.
    pub(super) fn lines(self, ui: &mut Ui<'_>, height: f32, thread: bool) {
        // They hang from the middle of the parent's icon and end short of the child's.
        const FROM: f32 = 7.;
        const TO: f32 = 16.;
        const TURN: f32 = 4.;
        if self.depth == 0 || (!thread && self.below == 0) {
            return;
        }
        let last = self.visible_depth();
        if last == 0 {
            return;
        }
        let ink = ui.theme().foreground.alpha(0.2);
        let place = ui.row().absolute().left(0).top(0);
        place.children(|ui| {
            let lines = ui.canvas(self.icon(), height);
            lines.pointer_events_none().paint(|p| {
                let middle = THREAD_ROW / 2.;
                for depth in 1..=last {
                    let parent = Self {
                        depth: depth - 1,
                        ..self
                    };
                    let icon = parent.icon();
                    let (x, end) = (icon + FROM, icon + TO);
                    let more = self.below & (1 << depth) != 0;
                    if more {
                        p.rect(cpui::Rect::new(x, 0., 1., height), ink);
                    }
                    if depth < last || !thread || self.depth > last {
                        continue;
                    }
                    if more {
                        p.rect(cpui::Rect::new(x + 1., middle, end - x - 1., 1.), ink);
                    } else {
                        let (x, y) = (x + 0.5, middle + 0.5);
                        let mut path = cpui::Path::new();
                        path.move_to(x, 0.)
                            .line_to(x, y - TURN)
                            .quad_to(x, y, x + TURN, y)
                            .line_to(end, y);
                        p.stroke_path(&path, cpui::StrokeStyle::new(1.), ink);
                    }
                }
            });
        });
    }
}
