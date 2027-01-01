use super::*;

#[path = "tree/entries.rs"]
mod entries;

impl Conversation {
    pub(super) fn rebuild_sidebar(&mut self) {
        let now = crate::wall_time::now_ms();
        if !self.product.sidebar.dirty
            && self
                .product
                .sidebar
                .expires
                .is_none_or(|expiry| now < expiry)
        {
            if self.product.sidebar.selected == self.selected {
                return;
            }
            if let Some(&at) = self.product.catalogue.ids.get(&self.selected)
                && self.product.sidebar.peers.contains(&at)
                && self.product.thread.as_ref().is_some_and(|t| {
                    t.id == self.selected && t.parent.is_none() && t.cwd == self.catalog[at].cwd
                })
            {
                self.product.sidebar.selected.clone_from(&self.selected);
                return;
            }
        }
        self.prepare_session_location();
        let built = model::build_sidebar(self, now);
        self.product.sidebar.peers = built.peers;
        self.product.sidebar.branches = super::branches(&built.rows);
        self.product.sidebar.rows = built.rows;
        self.product.sidebar.busy_children = built.busy_children;
        self.product.sidebar.lifted = built.lifted;
        self.product.sidebar.selected.clone_from(&self.selected);
        self.product.sidebar.expires = built.expiry;
        self.product.sidebar.dirty = false;
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        // The system's folder dialog runs beside the window, which keeps drawing; the folder
        // arrives in a later frame.
        #[cfg(windows)]
        let here = self.guest.is_none();
        #[cfg(not(windows))]
        let here = true;
        if here && let Some([path]) = ui.file_dialog_result(ADD_PROJECT) {
            self.product.cwd = path.to_string_lossy().into_owned();
            self.action("projects.add", json!({"path":self.product.cwd}));
        }
        if let Some(count) = self.product.catalogue.history_added.take() {
            let message = match (assets::language(&self.product.prefs), count) {
                ("zh", 0) => "本页会话均已加载".to_owned(),
                ("zh", n) => format!("已加载 {n} 条更早的会话"),
                ("zh-Hant", 0) => "本頁對話均已載入".to_owned(),
                ("zh-Hant", n) => format!("已載入 {n} 條較早的對話"),
                ("en", 0) => "All sessions on this page were already loaded".to_owned(),
                ("en", 1) => "Loaded 1 earlier session".to_owned(),
                ("en", n) => format!("Loaded {n} earlier sessions"),
                (_, n) => format!("{} · +{n}", assets::t("sidebar.loadOlder")),
            };
            ui.toast(&message)
                .duration(std::time::Duration::from_secs(3));
        }
        self.rebuild_sidebar();
        if let Some(expiry) = self.product.sidebar.expires {
            let now = crate::wall_time::now_ms();
            ui.request_repaint_after(std::time::Duration::from_millis(
                expiry.saturating_sub(now).clamp(1, 86_400_000) as u64,
            ));
        }
        let hover = assets::color(&assets::current_palette()["sidebarRowHover"]);
        ui.column()
            .fill()
            .bg(crate::surface::chrome())
            .gap(0)
            .children(|ui| {
                self.sidebar_header(ui, collapsed);
                if collapsed {
                    self.folded_actions(ui);
                    ui.spacer();
                } else {
                    self.sidebar_search(ui, hover);
                    self.usage_navigation(ui, hover);
                    self.workflow_sidebar(ui, hover);
                    #[cfg(windows)]
                    self.computer_actions(ui);
                    self.sidebar_entries(ui, hover);
                }
                #[cfg(windows)]
                self.update_reminder(ui, collapsed);
                self.sidebar_footer(ui, collapsed, hover);
            });
        self.search_dialog(ui);
        self.filters_dialog(ui);
        self.rename_dialog(ui);
    }

    #[cfg(windows)]
    pub(crate) fn update_reminder(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        let status = &self.product.updates.status;
        if status["available"] != true
            || self.product.prefs["desktopUpdateReminders"] == false
            || self.remote_files()
            || self.product.updates.installer.is_some()
            || (status["progress"].is_object() && status["progress"]["done"] != true)
        {
            return;
        }
        let Some(version) = status["latestVersion"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64)
        else {
            return;
        };
        if self.product.prefs["dismissedDesktopUpdate"] == version {
            return;
        }
        let label = assets::t("update.available").replace("{version}", version);
        let theme = ui.theme();
        let mut open = false;
        let mut dismiss = false;
        ui.row()
            .w_fill()
            .px(if collapsed { 0. } else { grid::EDGE })
            .justify_center()
            .children(|ui| {
                if collapsed {
                    let icon = assets::icon_color_at(ui, "arrow-up", false, theme.accent, 14.);
                    open = ui
                        .button(&label)
                        .small()
                        .icon(&icon)
                        .icon_only()
                        .ghost()
                        .tooltip(&label)
                        .clicked();
                    return;
                }
                let card = assets::color(&assets::current_palette()["card"]);
                ui.row()
                    .w_fill()
                    .items_center()
                    .pr(4)
                    .gap(2)
                    .rounded(11)
                    .bg(card)
                    .border(
                        1,
                        theme
                            .foreground
                            .alpha(if theme.is_dark() { 0.1 } else { 0.06 }),
                    )
                    .shadow(
                        5,
                        2,
                        theme
                            .foreground
                            .alpha(if theme.is_dark() { 0. } else { 0.055 }),
                    )
                    .children(|ui| {
                        ui.column().w_fill().children(|ui| {
                            open = ui
                                .action_row(&label, None, |ui, response| {
                                    let hot = response.hovered() || response.focused();
                                    ui.row()
                                        .w_fill()
                                        .pl(10)
                                        .pr(4)
                                        .py(7)
                                        .gap(8)
                                        .items_center()
                                        .rounded(10)
                                        .bg(theme.accent.alpha(if hot { 0.065 } else { 0. }))
                                        .children(|ui| {
                                            assets::arco_mark(ui, 16.);
                                            ui.column().w_fill().gap(1).children(|ui| {
                                                ui.text(assets::t("update.newVersion"))
                                                    .font_semibold()
                                                    .text_size(12.5)
                                                    .w_fill();
                                                ui.text(format!("v{version}"))
                                                    .text_size(11.5)
                                                    .muted()
                                                    .w_fill()
                                                    .tooltip(&label);
                                            });
                                            if ui.available_width() >= 132. * theme.text_scale {
                                                ui.row()
                                                    .px(9)
                                                    .py(4)
                                                    .rounded(7)
                                                    .bg(theme.accent.alpha(if theme.is_dark() {
                                                        0.18
                                                    } else {
                                                        0.09
                                                    }))
                                                    .children(|ui| {
                                                        ui.text(assets::t("update.details"))
                                                            .text_size(12.)
                                                            .font_medium()
                                                            .text_color(
                                                                theme
                                                                    .accent
                                                                    .mix(theme.foreground, 0.15),
                                                            );
                                                    });
                                            }
                                        });
                                })
                                .clicked();
                        });
                        dismiss = assets::button(ui, "x", assets::t("update.dismissVersion"));
                    });
            });
        if open || dismiss {
            let version = version.to_owned();
            self.pref("dismissedDesktopUpdate", serde_json::Value::String(version));
            if open {
                self.product.settings_page = Some("about".into());
            }
        }
    }

    fn sidebar_footer(&mut self, ui: &mut Ui<'_>, collapsed: bool, hover: cpui::Color) {
        let label = assets::t("sidebar.settings");
        let open = |app: &mut Self| {
            app.product.settings_page = Some("general".into());
            app.product.host.autostart = None;
        };
        if collapsed {
            ui.row()
                .w_fill()
                .h(48)
                .items_center()
                .justify_center()
                .children(|ui| {
                    if assets::button(ui, "settings", label) {
                        open(self);
                    }
                });
            return;
        }
        ui.row()
            .w_fill()
            .px(grid::EDGE)
            .pt(6)
            .pb(10)
            .gap(4)
            .items_center()
            .children(|ui| {
                let row = ui
                    .column()
                    .w_fill()
                    .children(|ui| nav_row(ui, "settings", label, hover, |_| {}).clicked());
                if row {
                    open(self);
                }
                self.quota_button(ui);
                #[cfg(windows)]
                self.browser_button(ui);
            });
    }

    /// Folded, the sidebar is as wide as one button, and all of them stand in its middle.
    fn folded_actions(&mut self, ui: &mut Ui<'_>) {
        let column = ui.column().w_fill().gap(4).items_center();
        column.children(|ui| {
            if assets::button(ui, "search", crate::assets::t("sidebar.search")) {
                #[cfg(windows)]
                self.return_local();
                ui.open_dialog("search");
            }
            if assets::button(ui, "square-pen", crate::assets::t("sidebar.newThread")) {
                #[cfg(windows)]
                self.return_local();
                self.new_thread(None);
            }
            if assets::button(ui, "layers", assets::t("team.hub")) {
                self.open_workflows(crate::workflows::Page::Teams);
            }
            if assets::button(ui, "git-fork", assets::t("workflow.sidebar")) {
                self.open_workflows(crate::workflows::Page::List);
            }
            #[cfg(windows)]
            self.browser_button(ui);
        });
    }

    fn sidebar_header(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        let header = ui.row().w_fill().h(48).gap(8).items_center().drag_window();
        let header = if collapsed {
            header.justify_center()
        } else {
            header.pl(grid::START).pr(grid::EDGE)
        };
        header.children(|ui| {
            if !collapsed {
                assets::arco_mark(ui, 22.);
                ui.text("Arco").text_size(15.).font_semibold();
                #[cfg(windows)]
                if let Some(target) = crate::remote_project::link::target() {
                    ui.text(format_args!("SSH · {}", target.host))
                        .text_size(12.)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(&target.path);
                }
                // Every view of a paired computer names it where the local view says Arco.
                #[cfg(windows)]
                if let Some(name) = self.computer_name() {
                    ui.text(name)
                        .text_size(12.)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(name);
                }
                ui.spacer();
            }
            if assets::button(
                ui,
                if collapsed {
                    "panel-left-open"
                } else {
                    "panel-left-close"
                },
                crate::assets::t("sidebar.collapse"),
            ) {
                self.toggle_sidebar(ui, collapsed);
            }
        });
    }
    /// What the sidebar is opened for most: a new conversation, then the search.
    fn sidebar_search(&mut self, ui: &mut Ui<'_>, hover: cpui::Color) {
        ui.column()
            .w_fill()
            .px(grid::EDGE)
            .pt(2)
            .gap(6)
            .children(|ui| {
                if new_thread_button(ui).clicked() {
                    #[cfg(windows)]
                    self.return_local();
                    self.new_thread(None);
                }
                let label = assets::t("sidebar.search");
                let search = nav_row(ui, "search", label, hover, |ui| {
                    shortcut_hint(ui, 'k');
                });
                if search.clicked() {
                    #[cfg(windows)]
                    self.return_local();
                    ui.open_dialog("search");
                }
            });
    }
    fn sidebar_entries(&mut self, ui: &mut Ui<'_>, hover: cpui::Color) {
        let rows = std::mem::take(&mut self.product.sidebar.rows);
        let branches = std::mem::take(&mut self.product.sidebar.branches);
        // The device list comes first. The rows below it are the shown device's own projects.
        #[cfg(windows)]
        let (folded, remote) = self
            .relay
            .computers
            .as_ref()
            .map(|c| c.rows())
            .unwrap_or_default();
        #[cfg(not(windows))]
        let (folded, remote) = (false, Vec::<(u64, ())>::new());
        let first = remote.len();
        self.product.sidebar.marks.begin();
        self.product.sidebar.places.begin(ui.input());
        // A virtual row has the width of this list. Measure once, even as
        // new rows enter the viewport with no cached dimensions.
        let width = ui.available_width();
        let list = ui
            .list(first + if folded { 0 } else { rows.len() })
            .estimated_row_height(34)
            .fill()
            .row_key(|i| {
                if i < first {
                    (None, remote.get(i).map(|r| r.0))
                } else {
                    (Some(rows[i - first].key()), None)
                }
            })
            .show(|ui, i| {
                #[cfg(windows)]
                if let Some(&(key, item)) = remote.get(i) {
                    let c = self.relay.computers.as_mut().unwrap();
                    ui.key(key, |ui| c.row(ui, item));
                    return;
                }
                let i = i - first;
                let level = |nested: bool, depth: usize| entries::Level {
                    nested,
                    depth,
                    width,
                    below: branches.get(i).copied().unwrap_or(0),
                };
                match &rows[i] {
                    Row::Heading(title) => self.sidebar_heading(ui, title),
                    Row::Project(..) => self.sidebar_project(ui, &rows[i], hover, width),
                    Row::Thread(thread, depth, _, context, nested) => self.sidebar_thread(
                        ui,
                        thread,
                        context.as_deref(),
                        level(*nested, *depth),
                        hover,
                    ),
                    Row::More(path, count, nested, extra) => {
                        self.page_actions(
                            ui,
                            Some((path, *count)),
                            extra.as_ref().map(|(s, n)| (s, *n)),
                            column(*nested),
                        );
                    }
                    Row::Remote(scope, count, _, nested, depth) => {
                        let level = level(*nested, *depth);
                        self.page_actions(ui, None, Some((scope, *count)), level.icon());
                        level.lines(ui, 34., false);
                    }
                    Row::Section(key, label, count, open) => {
                        self.sidebar_section(ui, key, label, *count, *open)
                    }
                    Row::Empty(_, text, nested, depth) => {
                        let level = level(*nested, *depth);
                        ui.row()
                            .w_fill()
                            .pl(level.icon())
                            .h(30)
                            .items_center()
                            .children(|ui| {
                                ui.text(text).text_sm().muted();
                            });
                        level.lines(ui, 30., false);
                    }
                    Row::LoadOlder => self.catalogue_history(ui),
                }
            });
        if !folded && let Some(target) = self.product.sidebar.reveal.as_deref() {
            let routes = &self.product.continuity.logical;
            if let Some(index) = rows.iter().position(
                |row| matches!(row,Row::Thread(t,..) if routes.root(&t.id)==routes.root(target)),
            ) {
                ui.scroll_to_row(&list, first + index);
                self.product.sidebar.reveal = None;
            }
        }
        self.product.sidebar.marks.end(list.rect());
        self.product.sidebar.rows = rows;
        self.product.sidebar.branches = branches;
    }
    fn sidebar_heading(&mut self, ui: &mut Ui<'_>, title: &str) {
        ui.row()
            .w_fill()
            .h(32)
            .pl(grid::START)
            .pr(grid::EDGE)
            .items_center()
            .children(|ui| {
                ui.text(title).text_size(12.).font_medium().muted();
                ui.spacer();
                if title == assets::text(&self.product.prefs, "sidebar.finished")
                    && assets::button(ui, "check-check", assets::t("sidebar.readAll"))
                {
                    self.read_finished();
                }
                if title == assets::text(&self.product.prefs, "sidebar.projects") {
                    if assets::button(ui, "list-filter", crate::assets::t("sidebar.filter")) {
                        ui.open_dialog("filters");
                    }
                    if assets::button(ui, "folder-plus", crate::assets::t("sidebar.addProject")) {
                        #[cfg(windows)]
                        self.choose_project(ui, ADD_PROJECT);
                        #[cfg(not(windows))]
                        ui.show_file_dialog(ADD_PROJECT, cpui::FileDialog::open_folder());
                    }
                }
            });
    }
    /// All that this list shows goes back to its project, also what is open.
    fn read_finished(&mut self) {
        let sidebar = &mut self.product.sidebar;
        let finished = |part: &u8| *part == model::part::FINISHED;
        let lifted = sidebar.lifted.iter().filter(|(_, part)| finished(part));
        let read: Vec<_> = lifted.map(|(id, _)| id.clone()).collect();
        sidebar.lifted.retain(|_, part| !finished(part));
        sidebar.dirty = true;
        for id in read {
            let id = self.product.continuity.logical.active(&id).to_owned();
            self.clear_unread(&id);
        }
    }
    fn sidebar_section(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        count: usize,
        open: bool,
    ) {
        let row = ui.row().w_fill().px(grid::EDGE).h(40);
        row.items_center().children(|ui| {
            let mut theme = ui.theme();
            theme.font_size = 12.;
            theme.foreground = theme.muted_foreground;
            ui.with_theme(theme, |ui| {
                let icon = assets::icon(
                    ui,
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    false,
                );
                let spoken = if label.contains("{n}") {
                    label.replace("{n}", &count.to_string())
                } else {
                    format!("{label} ({count})")
                };
                if section_row(ui, &spoken, section_title(label), count, open, &icon).clicked() {
                    let mut groups = self.product.prefs["sidebarGroupsOpen"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    groups.insert(key.to_owned(), json!(!open));
                    self.pref("sidebarGroupsOpen", json!(groups));
                }
            });
        });
    }

    pub(super) fn toggle_children(&mut self, id: &str) {
        if self.product.sidebar.children_open.remove(id) {
            self.product.sidebar.dirty = true;
        } else {
            self.product.sidebar.children_open.insert(id.into());
            self.product.sidebar.dirty = true;
            self.load_page(crate::catalogue::Scope::Children(id.into()), true);
        }
    }

    pub(crate) fn begin_rename(&mut self, ui: &mut Ui<'_>, kind: &str, id: &str, name: &str) {
        for (key, value) in [
            ("rename:kind", kind),
            ("rename:id", id),
            ("rename:value", name),
        ] {
            self.product.dialogs.fields.insert(key.into(), value.into());
        }
        ui.open_dialog("rename");
    }

    pub(super) fn rename_dialog(&mut self, ui: &mut Ui<'_>) {
        ui.dialog("rename")
            .title(assets::t("thread.rename"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let mut value = self
                    .product
                    .dialogs
                    .fields
                    .remove("rename:value")
                    .unwrap_or_default();
                let submitted = ui
                    .text_input(&mut value)
                    .w_fill()
                    .autofocus()
                    .aria_label(assets::t("thread.rename"))
                    .submitted();
                let empty = value.trim().is_empty();
                let (cancel, save) = crate::settings::dialog_footer(ui, |ui| {
                    let cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    let save = ui
                        .button(assets::t("common.save"))
                        .primary()
                        .disabled(empty)
                        .clicked();
                    (cancel, save)
                });
                if cancel {
                    ui.close_dialog("rename");
                }
                if (submitted || save) && !value.trim().is_empty() {
                    let id = self
                        .product
                        .dialogs
                        .fields
                        .get("rename:id")
                        .cloned()
                        .unwrap_or_default();
                    match self
                        .product
                        .dialogs
                        .fields
                        .get("rename:kind")
                        .map(String::as_str)
                    {
                        Some("project") => {
                            self.action("projects.update", json!({"path":id,"name":value.trim()}))
                        }
                        Some("agent") => {
                            if self.product.connected
                                && !self.settings_read_only()
                                && self.product.agents.iter().any(|agent| agent.id == id)
                            {
                                self.save_agent_config(&id, json!({"name":value.trim()}));
                            }
                        }
                        _ => self.action(
                            "threads.update",
                            json!({"threadId":id,"title":value.trim()}),
                        ),
                    }
                    ui.close_dialog("rename");
                }
                self.product
                    .dialogs
                    .fields
                    .insert("rename:value".into(), value);
            });
    }
}
