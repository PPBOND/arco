use crate::{Conversation, assets};
use arco_proto::ThreadSummary;
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
#[cfg(all(test, windows))]
#[path = "sidebar_filter_tests.rs"]
mod filter_tests;
#[path = "sidebar_model.rs"]
pub(crate) mod model;

#[derive(Clone)]
pub enum Row {
    Heading(String),
    Project(String, String, bool, usize, Option<model::Mark>),
    Thread(ThreadSummary, usize, u8, Option<String>, bool),
    More(
        String,
        usize,
        bool,
        Option<(crate::catalogue::Scope, usize)>,
    ),
    Remote(crate::catalogue::Scope, usize, u8, bool),
    Section(String, String, usize, bool),
    Empty(String, String, bool),
    LoadOlder,
}
const ADD_PROJECT: &str = "sidebar-add-project";

impl Row {
    fn key(&self) -> (u8, u8, &str) {
        match self {
            Self::Heading(s) => (0, 0, s),
            Self::Project(path, ..) => (1, 0, path),
            Self::Thread(t, _, scope, _, _) => (2, *scope, &t.id),
            Self::More(p, ..) => (3, 0, p),
            Self::Remote(crate::catalogue::Scope::Project(path), _, slot, _) => (4, *slot, path),
            Self::Remote(crate::catalogue::Scope::Children(parent), _, slot, _) => {
                (7, *slot, parent)
            }
            Self::Section(key, ..) => (5, 0, key),
            Self::Empty(key, _, nested) => (6, *nested as u8, key),
            Self::LoadOlder => (8, 0, "root"),
        }
    }
}

fn mark_label(mark: model::Mark) -> &'static str {
    match mark {
        model::Mark::Input => assets::t("status.awaiting_input"),
        model::Mark::Error => assets::t("status.error"),
        model::Mark::Running => assets::t("status.running"),
        model::Mark::Unread => assets::t("sidebar.unread"),
    }
}
fn dot(ui: &mut Ui<'_>, token: &str, size: f32) {
    ui.column()
        .size(size, size)
        .rounded(size / 2.)
        .bg(crate::work_header::token(token))
        .children(|_| {});
}
/// A thread row's state at its end, in a fixed 16 px slot.
fn thread_mark(ui: &mut Ui<'_>, mark: model::Mark) {
    ui.row()
        .w(16)
        .h(16)
        .items_center()
        .justify_center()
        .children(|ui| match mark {
            model::Mark::Running => {
                let mut theme = ui.theme();
                theme.muted_foreground = crate::work_header::token("infoForeground");
                ui.with_theme(theme, |ui| {
                    ui.spinner().size(12.);
                });
            }
            model::Mark::Error => {
                let color = crate::work_header::token("errorForeground");
                let image = assets::icon_color_at(ui, "circle-alert", false, color, 14.);
                ui.image(&image).size(14., 14.);
            }
            model::Mark::Input => dot(ui, "warning", 8.),
            model::Mark::Unread => dot(ui, "info", 6.),
        });
}
/// Let the name shrink before the status, count and disclosure arrow.
fn project_button(
    ui: &mut Ui<'_>,
    name: &str,
    state: Option<model::Mark>,
    hover: cpui::Color,
) -> cpui::Response {
    const INSET: f32 = 6.;
    const ICON: f32 = 16.;
    const GAP: f32 = 8.;
    const NAME_MAX: f32 = 152.;
    let theme = ui.theme();
    let response = ui.action_row(name, None, |ui, response| {
        let hover = if response.hovered() {
            hover
        } else {
            theme.muted.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(theme.control_height)
            .px(INSET)
            .gap(GAP)
            .items_center()
            .rounded(theme.radius)
            .bg(hover)
            .children(|ui| {
                assets::project_folder(ui, ICON);
                ui.row().w_fill().max_w(NAME_MAX).children(|ui| {
                    ui.text(name).font_semibold().w_fill().truncate();
                });
            });
    });
    if let Some(state) = state {
        ui.aria_description(&response, mark_label(state));
    }
    let room = (response.rect().w - 2. * INSET - ICON - GAP).min(NAME_MAX);
    let font = cpui::Font::ui(theme.font_size).weight(cpui::FontWeight::SEMIBOLD);
    if ui.font_system().measure(font, name) > room + 0.5 {
        ui.tooltip(&response, name);
    }
    response
}

/// A collapsed project's most urgent state, as one dot before its count.
fn project_mark(ui: &mut Ui<'_>, mark: model::Mark) {
    let token = match mark {
        model::Mark::Input => "warning",
        model::Mark::Error => "error",
        model::Mark::Running | model::Mark::Unread => "info",
    };
    ui.row()
        .w(14)
        .h(16)
        .items_center()
        .children(|ui| dot(ui, token, 6.));
}

#[derive(Clone, Copy)]
enum PageAction {
    Expand(usize),
    Collapse,
    Fetch(usize),
    History,
}

impl PageAction {
    fn control(self, ui: &mut Ui<'_>, lang: &str, pending: bool, enabled: bool) -> bool {
        let (icon, key, count, zh, hant, en) = match self {
            Self::Expand(n) => (
                "chevron-down",
                "sidebar.showMore",
                n,
                "展开",
                "展開",
                "Show",
            ),
            Self::Collapse => ("arrow-up", "sidebar.showLess", 0, "收起", "收起", "Less"),
            Self::Fetch(n) => ("arrow-down", "sidebar.loadMore", n, "加载", "載入", "Load"),
            Self::History => (
                "history",
                "sidebar.loadOlder",
                0,
                "更早的会话",
                "較早的對話",
                "Earlier chats",
            ),
        };
        let global = matches!(self, Self::History);
        let number = if count > 0 {
            count.to_string()
        } else {
            String::new()
        };
        let full = assets::t(if pending {
            "common.loading"
        } else if matches!(self, Self::Fetch(0)) {
            "sidebar.loadOlder"
        } else {
            key
        })
        .replace("{n}", &number);
        let caption = match lang {
            _ if pending => assets::t("common.loading"),
            "zh" => zh,
            "zh-Hant" => hant,
            "en" => en,
            _ => full.as_str(),
        };
        let theme = ui.theme();
        let quiet = theme.foreground.mix(theme.muted_foreground, 0.74);
        let disabled = pending || !enabled;
        ui.column().w_fill().disabled(disabled).children(|ui| {
            let response = ui.action_row(&full, None, |ui, r| {
                let hot = !disabled && (r.hovered() || r.focused());
                let ink = if hot { theme.foreground } else { quiet };
                ui.row()
                    .w_fill()
                    .h(28)
                    .px(5)
                    .gap(5)
                    .rounded(7)
                    .items_center()
                    .justify_center()
                    .bg(theme.foreground.alpha(if hot { 0.065 } else { 0. }))
                    .children(|ui| {
                        if pending {
                            ui.spinner().size(13.);
                        } else {
                            let mark = assets::icon_color_at(ui, icon, false, ink, 14.);
                            ui.image(&mark).size(14, 14);
                        }
                        let badge =
                            count > 0 && !pending && matches!(lang, "zh" | "zh-Hant" | "en");
                        let room = (ui.available_width() - if badge { 46. } else { 22. })
                            .max(if lang.starts_with("zh") { 26. } else { 31. });
                        ui.row().max_w(room).children(|ui| {
                            ui.text(caption)
                                .text_color(ink)
                                .text_size(12.)
                                .font_medium()
                                .truncate();
                        });
                        if badge {
                            ui.row()
                                .h(17)
                                .px(5)
                                .rounded(9)
                                .items_center()
                                .bg(ink.alpha(0.10))
                                .children(|ui| {
                                    ui.text(&number)
                                        .text_color(ink)
                                        .text_size(11.)
                                        .tabular_nums(true);
                                });
                        }
                    });
            });
            if !disabled && (global || caption != full) {
                ui.tooltip(&response, &full);
            }
            response.clicked() && !disabled
        })
    }
}

impl Conversation {
    fn page_actions(
        &mut self,
        ui: &mut Ui<'_>,
        local: Option<(&str, usize)>,
        remote: Option<(&crate::catalogue::Scope, usize)>,
        nested: bool,
    ) {
        let lang = assets::language(&self.product.prefs);
        let paired = local.is_some() && remote.is_some();
        let narrow = paired && ui.available_width() < 248.;
        let inset = if narrow {
            14
        } else if nested {
            if paired { 30 } else { 40 }
        } else {
            14
        };
        let rule = ui.theme().muted_foreground.alpha(0.22);
        ui.row()
            .w_fill()
            .pl(inset)
            .pr(if narrow { 8 } else { 12 })
            .h(34)
            .items_center()
            .gap(3)
            .children(|ui| {
                if let Some((path, count)) = local {
                    let action = if count == 0 {
                        PageAction::Collapse
                    } else {
                        PageAction::Expand(count)
                    };
                    if action.control(ui, lang, false, true) {
                        if count == 0 {
                            self.product.expanded.remove(path);
                        } else {
                            self.product.expanded.insert(path.to_owned());
                        }
                        self.product.sidebar_dirty = true;
                    }
                }
                if paired {
                    ui.column().w(1).h(13).bg(rule).children(|_| {});
                }
                if let Some((scope, count)) = remote {
                    let pending = self.product.pages.get(scope).is_some_and(|p| p.pending);
                    if PageAction::Fetch(count).control(ui, lang, pending, self.product.connected) {
                        match scope {
                            crate::catalogue::Scope::Project(path) => self.load_project_group(path),
                            _ => self.load_page(scope.clone(), false),
                        }
                    }
                }
            });
    }

    fn catalogue_history(&mut self, ui: &mut Ui<'_>) {
        let lang = assets::language(&self.product.prefs);
        let rule = ui.theme().muted_foreground.alpha(0.22);
        let line = |ui: &mut Ui<'_>| ui.column().w_fill().h(1).bg(rule).children(|_| {});
        ui.row()
            .w_fill()
            .px(16)
            .h(42)
            .items_center()
            .gap(8)
            .children(|ui| {
                line(ui);
                let width = (ui.available_width() - 44.).clamp(98., 152.);
                let clicked = ui.column().w(width).children(|ui| {
                    PageAction::History.control(
                        ui,
                        lang,
                        self.catalog_pending,
                        self.product.connected,
                    )
                });
                line(ui);
                if clicked {
                    self.more_catalogue();
                }
            });
    }
}

/// A section label without its "({n})" part, which the row shows in its own slot.
fn section_title(label: &str) -> &str {
    label
        .split("{n}")
        .next()
        .unwrap_or(label)
        .trim_end_matches([' ', '(', '（'])
}

/// A section header whose title shortens before its count does.
fn section_row(
    ui: &mut Ui<'_>,
    spoken: &str,
    title: &str,
    count: usize,
    open: bool,
    icon: &cpui::Bitmap,
) -> cpui::Response {
    ui.disclosure_row(spoken, Some(open), |ui, response| {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(32)
            .px(8)
            .gap(8)
            .items_center()
            .rounded(theme.radius)
            .bg(if response.hovered() {
                theme.muted
            } else {
                theme.muted.alpha(0.)
            })
            .children(|ui| {
                ui.image(icon).size(16, 16);
                ui.text(title).w_fill().truncate();
                ui.text(count.to_string()).tabular_nums(true);
            });
    })
}

/// `from` moved `by` times the way to `to`, past it when `by` is above 1.
fn extend(from: cpui::Color, to: cpui::Color, by: f32) -> cpui::Color {
    let step = |a: f32, b: f32| (a + (b - a) * by).clamp(0., 1.);
    cpui::Color {
        r: step(from.r, to.r),
        g: step(from.g, to.g),
        b: step(from.b, to.b),
        a: to.a,
    }
}

/// The thread sources a filter chip stands for, in the order shown.
const SOURCES: [&str; 7] = ["arco", "desktop", "cli", "exec", "ide", "cloud", "unknown"];

/// The filters that list more than the sidebar does by default, with their labels.
const SWITCHES: [(&str, &str); 3] = [
    ("showArchived", "sidebar.showArchived"),
    ("showHidden", "sidebar.showHidden"),
    ("showInternal", "sidebar.showInternal"),
];

/// Height of a filter chip; its corners are half of it.
const CHIP_HEIGHT: f32 = 28.;

/// The strings in the filter array `key`.
fn chosen_values(filters: &Value, key: &str) -> BTreeSet<String> {
    filters[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

/// Whether any filter differs from its default, which is what "clear filters" restores.
fn filtering(filters: &Value) -> bool {
    let active = |key: &str| match &filters[key] {
        Value::Array(list) => !list.is_empty(),
        value => value.as_bool().unwrap_or(false),
    };
    active("agentIds") || active("sources") || SWITCHES.into_iter().any(|(key, _)| active(key))
}

/// A titled block of the filters dialog.
fn filter_section(ui: &mut Ui<'_>, title: &str, content: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(8).children(|ui| {
        ui.text(title)
            .text_size(12.)
            .line_height(16)
            .font_medium()
            .muted();
        content(ui);
    });
}

/// A filter's pill, pressed while its value is chosen and led by the agent's icon for an agent.
/// Without a state it is a quiet action.
fn chip(ui: &mut Ui<'_>, label: &str, agent: Option<&str>, pressed: Option<bool>) -> bool {
    let theme = ui.theme();
    let accent = theme.accent;
    let hover = assets::color(&assets::current_palette()["accent"]);
    let (fill, lit, edge) = match pressed {
        Some(true) => (accent.alpha(0.1), accent.alpha(0.16), accent.alpha(0.6)),
        Some(false) => (hover.alpha(0.), hover, theme.border),
        None => (hover.alpha(0.), hover, hover.alpha(0.)),
    };
    let color = match pressed {
        Some(_) => theme.foreground,
        None => theme.muted_foreground,
    };
    let muted = theme.muted_foreground;
    let mut pill = theme;
    pill.radius = CHIP_HEIGHT / 2.;
    // A row sized to the chip: the action row inside fills its parent.
    ui.row().children(|ui| {
        ui.with_theme(pill, |ui| {
            let response = ui.action_row(label, pressed, |ui, response| {
                ui.row()
                    .h(CHIP_HEIGHT)
                    .px(10)
                    .gap(6)
                    .items_center()
                    .rounded(CHIP_HEIGHT / 2.)
                    .border(1, edge)
                    .bg(if response.hovered() { lit } else { fill })
                    .children(|ui| {
                        if let Some(agent) = agent {
                            let icon = assets::icon_color_at(ui, agent, true, muted, 16.);
                            ui.image(&icon).size(16, 16);
                        }
                        ui.text(label).text_size(13.).text_color(color);
                    });
            });
            response.clicked()
        })
    })
}

/// The switches for what else the sidebar lists, as the rows of one bordered group.
fn visibility_switches(ui: &mut Ui<'_>, filters: &mut Value) -> bool {
    let theme = ui.theme();
    let mut changed = false;
    ui.column()
        .w_fill()
        .gap(0)
        .rounded(10)
        .clip_children()
        .border(1, theme.border.alpha(0.6))
        .bg(theme.surface.alpha(0.4))
        .children(|ui| {
            for (index, (key, label)) in SWITCHES.into_iter().enumerate() {
                if index > 0 {
                    crate::settings::divider(ui);
                }
                let mut on = filters[key].as_bool().unwrap_or(false);
                ui.row()
                    .w_fill()
                    .min_h(40)
                    .px(12)
                    .py(6)
                    .gap(12)
                    .items_center()
                    .children(|ui| {
                        ui.text(assets::t(label)).text_size(13.).w_fill();
                        if ui
                            .switch(&mut on, "")
                            .size(30, 18)
                            .aria_label(assets::t(label))
                            .changed()
                        {
                            filters[key] = json!(on);
                            changed = true;
                        }
                    });
            }
        });
    changed
}

pub fn path_key(path: &str) -> String {
    path.strip_prefix(r"\\?\")
        .unwrap_or(path)
        .trim_end_matches(['\\', '/'])
        .replace('\\', "/")
        .to_lowercase()
}

impl Conversation {
    fn rebuild_sidebar(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
        if !self.product.sidebar_dirty
            && self.product.sidebar_selected == self.selected
            && self
                .product
                .sidebar_expires
                .is_none_or(|expiry| now < expiry)
        {
            return;
        }
        let (rows, expiry) = model::build(self, now);
        self.product.sidebar = rows;
        self.product.sidebar_selected.clone_from(&self.selected);
        self.product.sidebar_expires = expiry;
        self.product.sidebar_dirty = false;
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui<'_>) {
        // The system's folder dialog runs beside the window, which keeps drawing; the folder
        // arrives in a later frame.
        if let Some([path]) = ui.file_dialog_result(ADD_PROJECT) {
            self.product.cwd = path.to_string_lossy().into_owned();
            self.action("projects.add", json!({"path":self.product.cwd}));
        }
        self.rebuild_sidebar();
        if let Some(expiry) = self.product.sidebar_expires {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(i64::MAX as u128) as i64;
            ui.request_repaint_after(std::time::Duration::from_millis(
                expiry.saturating_sub(now).clamp(1, 86_400_000) as u64,
            ));
        }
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
                cpui::Color::hex(0x1e2128),
                cpui::Color::hex(0x2b303a),
                cpui::Color::hex(0x253e60),
            )
        } else {
            (
                cpui::Color::hex(0xf1f4f9),
                cpui::Color::hex(0xe6ebf3),
                cpui::Color::hex(0xd9e8ff),
            )
        };
        // CPUI sidebar items apply half the muted fill on hover.
        let item_hover = extend(base, hover, 2.);
        let collapsed = self.product.prefs["sidebarCollapsed"]
            .as_bool()
            .unwrap_or(false);
        ui.column().fill().bg(base).gap(0).children(|ui| {
            ui.row().w_fill().h(48).pl(16).pr(8).gap(8).items_center().drag_window().children(|ui| {
                if !collapsed {assets::arco_mark(ui,20.);ui.text("Arco").text_size(16.).font_semibold();ui.spacer();}
                if assets::button(ui,if collapsed {"panel-left-open"}else{"panel-left-close"},crate::assets::t("sidebar.collapse")) {self.pref("sidebarCollapsed",json!(!collapsed));}
            });
            if collapsed {
                if assets::button(ui,"search",crate::assets::t("sidebar.search")){ui.open_dialog("search");}
                if assets::button(ui,"square-pen",crate::assets::t("sidebar.newThread")){self.new_thread(None);}
                ui.spacer();
            } else {
                // The new-thread button ends 16 px from the edge, above the projects' add button.
                ui.row().w_fill().pl(8).pr(16).h(40).gap(4).items_center().children(|ui| {
                    let label=assets::text(&self.product.prefs,"sidebar.search");
                    let search=ui.action_row(&label,None,|ui,response| {
                        ui.row().w_fill().h(32).px(10).gap(8).items_center().rounded(9).bg(if response.hovered(){hover}else{hover.alpha(0.65)}).children(|ui| {
                            let icon=assets::icon_color_at(ui,"search",false,ui.theme().muted_foreground,16.);
                            ui.image(&icon).size(16,16);
                            ui.text(&label).text_size(13.).muted().truncate().w_fill();
                        });
                    });
                    if search.clicked(){ui.open_dialog("search");}
                    if assets::button(ui,"square-pen",crate::assets::t("sidebar.newThread")){self.new_thread(None);}
                });
                let rows=std::mem::take(&mut self.product.sidebar);
                ui.list(rows.len()).estimated_row_height(34).fill().row_key(|i|rows[i].key()).show(|ui,i| {
                    match &rows[i] {
                        Row::Heading(title)=>{ui.row().w_fill().h(32).pl(18).pr(16).items_center().children(|ui| {
                            ui.text(title).text_size(12.).font_medium().muted();ui.spacer();
                            if title==&assets::text(&self.product.prefs,"sidebar.projects"){
                            if assets::button(ui,"list-filter",crate::assets::t("sidebar.filter")){ui.open_dialog("filters");}
                            if assets::button(ui,"folder-plus",crate::assets::t("sidebar.addProject")){ui.show_file_dialog(ADD_PROJECT,cpui::FileDialog::open_folder());}
                            }
                        });}
                        Row::Project(path,name,open,count,state)=>{ui.row().w_fill().pl(12).pr(18).h(36).items_center().gap(0).children(|ui| {
                            let icon=assets::icon_color_at(ui,if *open {"chevron-down"} else {"chevron-right"},false,ui.theme().muted_foreground,12.);
                            let arrow=ui.image(&icon).button(format!("{}: {name}",assets::t("sidebar.projects"))).size(12,12).clicked();
                            let state=state.filter(|_|!open);
                            let response=project_button(ui,name,state,hover);
                            if let Some(state)=state{project_mark(ui,state);}
                            if *count > 0 { ui.text(count).text_sm().tabular_nums(true).muted(); }
                            if response.clicked()||arrow{let mut expanded=self.product.prefs["projectExpanded"].as_object().cloned().unwrap_or_default();expanded.insert(path.clone(),json!(!open));self.pref("projectExpanded",json!(expanded));if !open&&(!self.product.catalog_loaded||self.product.catalog_cursor.is_some()){self.load_project_group(path);}}
                            ui.context_menu(&response).children(|ui| {
                                use assets::context_action as item;
                                let (pinned,hidden,added)=self.project_by_key(&path_key(path)).map(|project|(project.pinned,project.hidden,project.added)).unwrap_or_default();
                                if item(ui,"square-pen",assets::t("sidebar.newThread"),true,false){self.new_thread(Some(path.clone()));}
                                if item(ui,"folder-open",assets::t("open.reveal"),true,false){self.action("workspace.openExternal",json!({"cwd":path,"target":"folder"}));}
                                ui.menu_separator();
                                if item(ui,"pencil",assets::t("thread.rename"),true,false){self.begin_rename(ui,"project",path,name);}
                                if item(ui,"pin",assets::t(if pinned{"sidebar.unpin"}else{"sidebar.pin"}),true,false){self.action("projects.update",json!({"path":path,"pinned":!pinned}));}
                                if item(ui,if hidden{"eye"}else{"panel-left-close"},assets::t(if hidden{"sidebar.unhide"}else{"sidebar.hide"}),true,false){self.action("projects.update",json!({"path":path,"hidden":!hidden}));}
                                ui.menu_separator();
                                if item(ui,"archive",assets::t("sidebar.archiveProjectThreads"),true,false){self.product.confirm=Some(("projects.archiveThreads",json!({"path":path}),assets::text(&self.product.prefs,"sidebar.archiveProjectTitle")));}
                                if added&&item(ui,"folder-x",assets::t("sidebar.remove"),true,true){self.action("projects.remove",json!({"path":path}));}
                            });
                        });}
                        Row::Thread(thread,depth,_,context,nested)=>{
                        let stable=self.product.logical.root(&thread.id).to_owned();
                        ui.key(&stable,|ui| {
                            let icon=assets::sidebar_agent_icon(ui,&thread.agent_id);
                            let mut selected=self.selected.as_str();let mut toggle=false;
                            let active=stable==self.product.logical.root(&self.selected);
                            let mut theme=ui.theme();
                            // Project threads use one extra indent. Recent and pinned copies stay flush.
                            theme.radius_sm=8.;
                            theme.spacing=9.5;
                            theme.muted=if active{selection}else{item_hover};
                            if active && default {theme.foreground=theme.foreground.mix(theme.accent,0.52);}
                            let left=if *nested {25.} else {9.};
                            let indent=(left+(*depth).min(6)as f32*16.).min((ui.available_width()-128.).max(left));
                            let response=ui.row().w_fill().h(34).pl(indent).pr(9).items_center().children(|ui| {
                                let mut row=ui.row().w_fill().h(32).rounded(8).items_center().gap(2);
                                if active{row=row.bg(theme.muted);}
                                let state=model::mark(thread,&self.product.prefs);
                                row.children(|ui| ui.with_theme(theme,|ui| {
                                    let title=self.product.catalog_ids.get(&stable).and_then(|&i|self.catalog.get(i)).map_or(&thread.title,|t|&t.title);
                                    let item=ui.sidebar_item(&mut selected,thread.id.as_str(),title).icon(&icon);
                                    let response=match state{Some(state)=>item.aria_description(mark_label(state)),None=>item}.response();
                                    if let Some(context)=context{ui.text(context).text_size(12.).muted().truncate().w(84);}
                                    if thread.child_count>0 {let open=self.product.children_open.contains(&thread.id);let label=assets::text(&self.product.prefs,"sidebar.children").replace("{n}",&thread.child_count.to_string());if assets::button(ui,if open{"chevron-down"}else{"chevron-right"},&label){toggle=true;}}
                                    if let Some(state)=state{thread_mark(ui,state);}
                                    response
                                }))
                            });
                            let chose=selected!=self.selected;
                            if toggle{self.toggle_children(&thread.id);}
                            if response.clicked(){self.product.settings_page=None;}
                            if chose{self.open(self.product.logical.active(&thread.id).to_owned());}
                            ui.context_menu(&response).children(|ui| {
                                use assets::context_action as item;
                                let idle=self.product.connected&&!crate::work_projection::running(Some(thread));
                                let can_fork=idle&&thread.resumable&&self.product.agents.iter().find(|agent|agent.id==thread.agent_id).is_some_and(|agent|agent.capabilities.fork.whole);
                                if item(ui,"pencil",assets::t("thread.rename"),true,false){self.begin_rename(ui,"thread",&thread.id,&thread.title);}
                                if item(ui,"pin",assets::t(if thread.pinned{"thread.unpin"}else{"thread.pin"}),true,false){self.action("threads.update",json!({"threadId":thread.id,"pinned":!thread.pinned}));}
                                if item(ui,if thread.archived{"rotate-ccw"}else{"archive"},assets::t(if thread.archived{"thread.unarchive"}else{"thread.archive"}),true,false){self.action("threads.update",json!({"threadId":thread.id,"archived":!thread.archived}));}
                                ui.menu_separator();
                                if let Some(parent)=&thread.parent{
                                    if item(ui,"corner-down-left",assets::t("thread.parent"),true,false){self.open(parent.thread_id.clone());}
                                }
                                if item(ui,"layers",assets::t("drawer.child"),thread.child_count>0,false){self.toggle_children(&thread.id);}
                                if item(ui,"git-fork",assets::t("thread.fork"),can_fork,false){self.action("threads.fork",json!({"threadId":thread.id}));}
                                if item(ui,"unplug",assets::t("thread.detach"),idle&&thread.live,false){self.action("threads.detach",json!({"threadId":thread.id}));}
                                ui.menu_separator();
                                if item(ui,"trash-2",assets::t("thread.delete"),true,true){self.product.confirm=Some(("threads.setDeleted",json!({"threadId":thread.id,"deleted":true}),assets::t("thread.delete").into()));}
                            });
                        });}
                        Row::More(path,count,nested,extra)=>{
                            self.page_actions(ui,Some((path,*count)),extra.as_ref().map(|(s,n)|(s,*n)),*nested);
                        }
                        Row::Remote(scope,count,_,nested)=>self.page_actions(ui,None,Some((scope,*count)),*nested),
                        Row::Section(key,label,count,open)=>{ui.row().w_fill().px(2).h(40).items_center().children(|ui|{let mut theme=ui.theme();theme.font_size=12.;theme.foreground=theme.muted_foreground;ui.with_theme(theme,|ui|{let icon=assets::icon(ui,if *open{"chevron-down"}else{"chevron-right"},false);let spoken=if label.contains("{n}"){label.replace("{n}",&count.to_string())}else{format!("{label} ({count})")};if section_row(ui,&spoken,section_title(label),*count,*open,&icon).clicked(){let mut groups=self.product.prefs["sidebarGroupsOpen"].as_object().cloned().unwrap_or_default();groups.insert(key.clone(),json!(!open));self.pref("sidebarGroupsOpen",json!(groups));}});});}
                        Row::Empty(_,text,nested)=>{ui.row().w_fill().pl(if *nested{44.}else{20.}).h(30).items_center().children(|ui|{ui.text(text).text_sm().muted();});}
                        Row::LoadOlder=>self.catalogue_history(ui),
                    }
                });
                self.product.sidebar=rows;
            }
            ui.row().w_fill().h(48).px(12).items_center().children(|ui| {
                if assets::button(ui,"settings",crate::assets::t("sidebar.settings")){self.product.settings_page=Some("general".into());self.product.autostart=None;}
                ui.spacer();
            });
        });
        self.search_dialog(ui);
        self.filters_dialog(ui);
        self.rename_dialog(ui);
    }
    fn toggle_children(&mut self, id: &str) {
        if self.product.children_open.remove(id) {
            self.product.sidebar_dirty = true;
        } else {
            self.product.children_open.insert(id.into());
            self.product.sidebar_dirty = true;
            self.load_page(crate::catalogue::Scope::Children(id.into()), true);
        }
    }
    fn begin_rename(&mut self, ui: &mut Ui<'_>, kind: &str, id: &str, name: &str) {
        for (key, value) in [
            ("rename:kind", kind),
            ("rename:id", id),
            ("rename:value", name),
        ] {
            self.product.fields.insert(key.into(), value.into());
        }
        ui.open_dialog("rename");
    }
    fn rename_dialog(&mut self, ui: &mut Ui<'_>) {
        ui.dialog("rename")
            .title(assets::t("thread.rename"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let mut value = self
                    .product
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
                        .fields
                        .get("rename:id")
                        .cloned()
                        .unwrap_or_default();
                    if self
                        .product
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
                self.product.fields.insert("rename:value".into(), value);
            });
    }
    pub(crate) fn search_meta(&self, thread: &ThreadSummary, now: i64) -> String {
        let cwd = thread.cwd.as_deref().unwrap_or("");
        let key = path_key(cwd);
        let project = self.project_by_key(&key).map_or_else(
            || {
                cwd.trim_end_matches(['\\', '/'])
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or("")
            },
            |project| project.name.as_str(),
        );
        let time = crate::child::relative_time(thread.updated_at, now, &self.product.prefs);
        [project, time.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
    fn filters_dialog(&mut self, ui: &mut Ui<'_>) {
        ui.dialog("filters")
            .title(assets::t("sidebar.filter"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let mut filters = self.product.prefs["filters"].clone();
                if !filters.is_object() {
                    filters = json!({});
                }
                let mut changed = false;
                // What the title, the footer, the panel's padding and its margins leave.
                let room = (ui.window_size().1 - 176.).max(120.);
                ui.scroll().w_fill().max_h(room).gap(20).children(|ui| {
                    self.scope_section(ui);
                    filter_section(ui, assets::t("sidebar.filterAgents"), |ui| {
                        changed |= self.agent_chips(ui, &mut filters);
                    });
                    filter_section(ui, assets::t("sidebar.filterSources"), |ui| {
                        changed |= self.source_chips(ui, &mut filters);
                    });
                    changed |= visibility_switches(ui, &mut filters);
                });
                let (clear, close) = crate::settings::dialog_footer(ui, |ui| {
                    let clear = ui
                        .button(assets::t("sidebar.clearFilters"))
                        .ghost()
                        .disabled(!filtering(&filters))
                        .clicked();
                    let close = ui.button(assets::t("common.close")).outline().clicked();
                    (clear, close)
                });
                if clear {
                    filters = json!({
                        "agentIds": [],
                        "sources": [],
                        "showArchived": false,
                        "showHidden": false,
                        "showInternal": false
                    });
                    changed = true;
                }
                if close {
                    ui.close_dialog("filters");
                }
                if changed {
                    self.pref("filters", filters);
                    self.refresh();
                }
            });
    }
    fn scope_section(&mut self, ui: &mut Ui<'_>) {
        let mut scope = self.product.prefs["sidebarScope"]
            .as_str()
            .unwrap_or("all")
            .to_owned();
        filter_section(ui, assets::t("sidebar.filterScope"), |ui| {
            let theme = crate::settings::segmented_theme(ui);
            let changed = ui.with_theme(theme, |ui| {
                ui.segmented(&mut scope)
                    .w_fill()
                    .aria_label(assets::t("sidebar.filterScope"))
                    .children(|group| {
                        group.item("all".to_owned(), assets::t("sidebar.scopeAllFull"));
                        group.item("arco".to_owned(), assets::t("sidebar.scopeArcoFull"));
                    })
            });
            if changed {
                self.pref("sidebarScope", json!(scope));
                self.refresh();
            }
        });
    }
    /// The agents to filter by: those installed, with loaded sessions or chosen lead, in the
    /// order of the agent list, then the rest. Returns them and how many lead.
    fn filter_agents(&self, chosen: &BTreeSet<String>) -> (Vec<(String, String)>, usize) {
        let used: HashSet<&str> = self
            .catalog
            .iter()
            .map(|thread| thread.agent_id.as_str())
            .collect();
        let known: HashSet<&str> = self
            .product
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        let mut lead = Vec::new();
        let mut rest = Vec::new();
        for agent in &self.product.agents {
            let id = agent.id.as_str();
            let entry = (agent.id.clone(), agent.name.clone());
            if agent.installed || used.contains(id) || chosen.contains(id) {
                lead.push(entry);
            } else {
                rest.push(entry);
            }
        }
        // Sessions or a stored filter can name an agent this machine no longer lists.
        let mut unknown: Vec<&str> = used
            .iter()
            .copied()
            .chain(chosen.iter().map(String::as_str))
            .filter(|id| !known.contains(id))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        for id in unknown {
            lead.push((id.to_owned(), id.to_owned()));
        }
        let count = if lead.is_empty() {
            rest.len()
        } else {
            lead.len()
        };
        lead.append(&mut rest);
        (lead, count)
    }
    /// The agent chips: the leading agents, then a chip that shows or folds the rest.
    fn agent_chips(&self, ui: &mut Ui<'_>, filters: &mut Value) -> bool {
        let mut chosen = chosen_values(filters, "agentIds");
        let (agents, lead) = self.filter_agents(&chosen);
        let prefs = &self.product.prefs;
        let all = ui.local("all-agents", || false);
        let shown = if all { agents.len() } else { lead };
        let mut toggled = None;
        let mut more = false;
        ui.flow().w_fill().gap(6).children(|ui| {
            // Choosing an agent reorders the chips; keys keep focus on the same agent.
            for (id, name) in &agents[..shown] {
                let clicked = ui.key(("filter-agent", id), |ui| {
                    chip(ui, name, Some(id.as_str()), Some(chosen.contains(id)))
                });
                if clicked {
                    toggled = Some(id.clone());
                }
            }
            if lead < agents.len() {
                let label = if all {
                    assets::text(prefs, "sidebar.showLess")
                } else {
                    let hidden = (agents.len() - lead).to_string();
                    assets::text(prefs, "sidebar.showMore").replace("{n}", &hidden)
                };
                more = ui.key("filter-agents-more", |ui| chip(ui, &label, None, None));
            }
        });
        if more {
            ui.local_mut("all-agents", || false, |all| *all = !*all);
        }
        let Some(id) = toggled else {
            return false;
        };
        if !chosen.remove(&id) {
            chosen.insert(id);
        }
        filters["agentIds"] = json!(chosen);
        true
    }
    fn source_chips(&self, ui: &mut Ui<'_>, filters: &mut Value) -> bool {
        let mut chosen = chosen_values(filters, "sources");
        let mut toggled = None;
        ui.flow().w_fill().gap(6).children(|ui| {
            for source in SOURCES {
                let label = assets::text(&self.product.prefs, &format!("source.{source}"));
                if chip(ui, &label, None, Some(chosen.contains(source))) {
                    toggled = Some(source);
                }
            }
        });
        let Some(source) = toggled else {
            return false;
        };
        if !chosen.remove(source) {
            chosen.insert(source.to_owned());
        }
        filters["sources"] = json!(chosen);
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn section_titles_leave_their_count_to_the_count_slot() {
        assert_eq!(
            super::section_title("Older projects ({n})"),
            "Older projects"
        );
        assert_eq!(super::section_title("较早的项目（{n}）"), "较早的项目");
        assert_eq!(super::section_title("Archived"), "Archived");
    }
}
