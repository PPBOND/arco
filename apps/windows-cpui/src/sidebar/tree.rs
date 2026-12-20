use super::*;

#[path = "tree/entries.rs"]
mod entries;
#[derive(Clone, Copy)]
struct RowColors {
    hover: cpui::Color,
    selection: cpui::Color,
    item_hover: cpui::Color,
}

impl Conversation {
    pub(super) fn rebuild_sidebar(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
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
        let (rows, expiry, peers) = model::build_sidebar(self, now);
        self.product.sidebar.peers = peers;
        self.product.sidebar.rows = rows;
        self.product.sidebar.selected.clone_from(&self.selected);
        self.product.sidebar.expires = expiry;
        self.product.sidebar.dirty = false;
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui<'_>) {
        // The system's folder dialog runs beside the window, which keeps drawing; the folder
        // arrives in a later frame.
        if let Some([path]) = ui.file_dialog_result(ADD_PROJECT) {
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
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64;
            ui.request_repaint_after(std::time::Duration::from_millis(
                expiry.saturating_sub(now).clamp(1, 86_400_000) as u64,
            ));
        }
        let (base, colors) = self.row_colors(ui);
        let hover = colors.hover;
        let collapsed = self.sidebar_collapsed(ui);
        ui.column().fill().bg(base).gap(0).children(|ui| {
            self.sidebar_header(ui, collapsed);
            if collapsed {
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
                #[cfg(windows)]
                self.browser_button(ui);
                ui.spacer();
            } else {
                self.sidebar_search(ui, hover);
                if !self.product.workflows.runs.is_empty() {
                    self.workflow_sidebar(ui, hover);
                }
                #[cfg(windows)]
                self.computer_actions(ui);
                self.sidebar_entries(ui, colors);
            }
            ui.row()
                .w_fill()
                .h(48)
                .px(12)
                .items_center()
                .children(|ui| {
                    #[cfg(windows)]
                    if !collapsed {
                        self.browser_button(ui);
                    }
                    if assets::button(ui, "settings", crate::assets::t("sidebar.settings")) {
                        self.product.settings_page = Some("general".into());
                        self.product.host.autostart = None;
                    }
                    ui.spacer();
                });
        });
        self.search_dialog(ui);
        self.filters_dialog(ui);
        self.rename_dialog(ui);
    }

    fn row_colors(&self, ui: &Ui<'_>) -> (cpui::Color, RowColors) {
        let p = assets::current_palette();
        // Compute shared row colors once per frame, outside the virtual list.
        let default = self.product.prefs["themeId"].as_str().unwrap_or("default") == "default";
        let (base, hover, selection) = if !default {
            (
                assets::color(&p["sidebar"]),
                assets::color(&p["sidebarRowHover"]),
                assets::color(&p["sidebarRowActive"]),
            )
        } else if ui.theme().is_dark() {
            (
                cpui::Color::hex(0x161616),
                cpui::Color::hex(0x222222),
                cpui::Color::hex(0x313131),
            )
        } else {
            (
                cpui::Color::hex(0xf6f6f6),
                cpui::Color::hex(0xeeeeee),
                cpui::Color::hex(0xe5e5e5),
            )
        };
        // CPUI sidebar items apply half the muted fill on hover.
        let item_hover = extend(base, hover, 2.);
        (
            base,
            RowColors {
                selection,
                item_hover,
                hover,
            },
        )
    }
    fn sidebar_header(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        ui.row()
            .w_fill()
            .h(48)
            .pl(16)
            .pr(8)
            .gap(8)
            .items_center()
            .drag_window()
            .children(|ui| {
                if !collapsed {
                    assets::arco_mark(ui, 20.);
                    ui.text("Arco").text_size(16.).font_semibold();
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
    fn sidebar_search(&mut self, ui: &mut Ui<'_>, hover: cpui::Color) {
        // The new-thread button ends 16 px from the edge, above the projects' add button.
        ui.row()
            .w_fill()
            .pl(8)
            .pr(16)
            .h(40)
            .gap(4)
            .items_center()
            .children(|ui| {
                let label = assets::text(&self.product.prefs, "sidebar.search");
                let search = ui.action_row(&label, None, |ui, response| {
                    ui.row()
                        .w_fill()
                        .h(32)
                        .px(10)
                        .gap(8)
                        .items_center()
                        .rounded(9)
                        .bg(if response.hovered() {
                            hover
                        } else {
                            hover.alpha(0.65)
                        })
                        .children(|ui| {
                            let icon = assets::icon_color_at(
                                ui,
                                "search",
                                false,
                                ui.theme().muted_foreground,
                                16.,
                            );
                            ui.image(&icon).size(16, 16);
                            ui.text(&label).text_size(13.).muted().truncate().w_fill();
                        });
                });
                if search.clicked() {
                    #[cfg(windows)]
                    self.return_local();
                    ui.open_dialog("search");
                }
                let show_entry = self.product.workflows.runs.is_empty();
                #[cfg(test)]
                let show_entry = show_entry && !self.product.workflows.hide_entry;
                if show_entry
                    && ui
                        .button(assets::t("workflow.sidebar"))
                        .small()
                        .ghost()
                        .clicked()
                {
                    self.open_workflows(crate::workflows::Page::List);
                }
                if assets::button(ui, "square-pen", crate::assets::t("sidebar.newThread")) {
                    #[cfg(windows)]
                    self.return_local();
                    self.new_thread(None);
                }
            });
    }
    fn sidebar_entries(&mut self, ui: &mut Ui<'_>, colors: RowColors) {
        let rows = std::mem::take(&mut self.product.sidebar.rows);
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
        ui.list(first + if folded { 0 } else { rows.len() })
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
                match &rows[i] {
                    Row::Heading(title) => self.sidebar_heading(ui, title),
                    Row::Project(..) => self.sidebar_project(ui, &rows[i], colors.hover),
                    Row::Thread(thread, depth, _, context, nested) => {
                        self.sidebar_thread(ui, thread, *depth, context.as_deref(), *nested, colors)
                    }
                    Row::More(path, count, nested, extra) => {
                        self.page_actions(
                            ui,
                            Some((path, *count)),
                            extra.as_ref().map(|(s, n)| (s, *n)),
                            *nested,
                        );
                    }
                    Row::Remote(scope, count, _, nested) => {
                        self.page_actions(ui, None, Some((scope, *count)), *nested)
                    }
                    Row::Section(key, label, count, open) => {
                        self.sidebar_section(ui, key, label, *count, *open)
                    }
                    Row::Empty(_, text, nested) => {
                        ui.row()
                            .w_fill()
                            .pl(if *nested { 44. } else { 20. })
                            .h(30)
                            .items_center()
                            .children(|ui| {
                                ui.text(text).text_sm().muted();
                            });
                    }
                    Row::LoadOlder => self.catalogue_history(ui),
                }
            });
        self.product.sidebar.rows = rows;
    }
    fn sidebar_heading(&mut self, ui: &mut Ui<'_>, title: &str) {
        ui.row()
            .w_fill()
            .h(32)
            .pl(18)
            .pr(16)
            .items_center()
            .children(|ui| {
                ui.text(title).text_size(12.).font_medium().muted();
                ui.spacer();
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
    fn sidebar_section(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        count: usize,
        open: bool,
    ) {
        ui.row().w_fill().px(2).h(40).items_center().children(|ui| {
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

    pub(super) fn begin_rename(&mut self, ui: &mut Ui<'_>, kind: &str, id: &str, name: &str) {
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
                    if self
                        .product
                        .dialogs
                        .fields
                        .get("rename:kind")
                        .is_some_and(|kind| kind == "project")
                    {
                        self.action("projects.update", json!({"path":id,"name":value.trim()}));
                    } else {
                        self.action(
                            "threads.update",
                            json!({"threadId":id,"title":value.trim()}),
                        );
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
