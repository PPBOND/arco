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
    More(String, usize, bool),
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
            Self::More(p, _, _) => (3, 0, p),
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

/// The original's "show more" row: 12-pixel muted text, 10 pixels into a small ghost button.
fn more_button(ui: &mut Ui<'_>, label: String, disabled: bool) -> cpui::Response {
    let mut theme = ui.theme();
    theme.foreground = theme.muted_foreground;
    theme.font_size_sm = 12.;
    theme.spacing = 8.;
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .ghost()
            .small()
            .disabled(disabled)
            .response()
    })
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
const SEARCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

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
                if !collapsed {let logo=assets::icon_color_at(ui,"arco",false,ui.theme().accent,20.);ui.image(&logo).size(20,20);ui.text("Arco").text_size(16.).font_semibold();ui.spacer();}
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
                                if ui.menu_item(crate::assets::t("sidebar.newThread")).clicked(){self.new_thread(Some(path.clone()));}
                                if ui.menu_item(assets::t("thread.rename")).clicked(){self.begin_rename(ui,"project",path,name);}
                                let (pinned,hidden,added)=self.project_by_key(&path_key(path)).map(|project|(project.pinned,project.hidden,project.added)).unwrap_or_default();
                                if ui.menu_item(assets::t(if pinned{"sidebar.unpin"}else{"sidebar.pin"})).clicked(){self.action("projects.update",json!({"path":path,"pinned":!pinned}));}
                                if ui.menu_item(crate::assets::t("open.reveal")).clicked(){self.action("workspace.openExternal",json!({"cwd":path,"target":"folder"}));}
                                if ui.menu_item(assets::t(if hidden{"sidebar.unhide"}else{"sidebar.hide"})).clicked(){self.action("projects.update",json!({"path":path,"hidden":!hidden}));}
                                if ui.menu_item(assets::t("sidebar.archiveProjectThreads")).clicked(){self.product.confirm=Some(("projects.archiveThreads",json!({"path":path}),assets::text(&self.product.prefs,"sidebar.archiveProjectTitle")));}
                                if added&&ui.menu_item(assets::t("sidebar.remove")).clicked(){self.action("projects.remove",json!({"path":path}));}
                            });
                        });}
                        Row::Thread(thread,depth,_,context,nested)=>{ui.key(&thread.id,|ui| {
                            let icon=assets::sidebar_agent_icon(ui,&thread.agent_id);
                            let mut selected=self.selected.as_str();let mut toggle=false;
                            let active=thread.id==self.selected;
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
                                    let item=ui.sidebar_item(&mut selected,thread.id.as_str(),&thread.title).icon(&icon);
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
                            if chose{self.open(thread.id.clone());}
                            ui.context_menu(&response).children(|ui| {
                                if ui.menu_item(assets::t("thread.rename")).clicked(){self.begin_rename(ui,"thread",&thread.id,&thread.title);}
                                if ui.menu_item(if thread.pinned {assets::t("thread.unpin")}else{assets::t("thread.pin")}).clicked(){self.action("threads.update",json!({"threadId":thread.id,"pinned":!thread.pinned}));}
                                if ui.menu_item(if thread.archived {assets::t("thread.unarchive")}else{assets::t("thread.archive")}).clicked(){self.action("threads.update",json!({"threadId":thread.id,"archived":!thread.archived}));}
                                if ui.menu_item(crate::assets::t("drawer.child")).disabled(thread.child_count==0).clicked(){self.toggle_children(&thread.id);}
                                if let Some(parent)=&thread.parent{if ui.menu_item(assets::t("thread.parent")).clicked(){self.open(parent.thread_id.clone());}}
                                if ui.menu_item(assets::t("thread.fork")).disabled(!self.product.connected||!thread.resumable||crate::work_projection::running(Some(thread))||!self.product.agents.iter().find(|agent|agent.id==thread.agent_id).is_some_and(|agent|agent.capabilities.fork.whole)).clicked(){self.action("threads.fork",json!({"threadId":thread.id}));}
                                if ui.menu_item(crate::assets::t("thread.detach")).disabled(!self.product.connected||!thread.live||crate::work_projection::running(Some(thread))).clicked(){self.action("threads.detach",json!({"threadId":thread.id}));}
                                if ui.menu_item(crate::assets::t("thread.delete")).clicked(){self.product.confirm=Some(("threads.setDeleted",json!({"threadId":thread.id,"deleted":true}),assets::t("thread.delete").into()));}
                            });
                        });}
                        Row::More(path,count,nested)=>{ui.row().w_fill().pl(if *nested{50}else{34}).h(29).items_center().children(|ui| {
                            let label=if *count==0{assets::text(&self.product.prefs,"sidebar.showLess")}else{assets::text(&self.product.prefs,"sidebar.showMore").replace("{n}",&count.to_string())};
                            if more_button(ui,label,false).clicked(){if *count==0{self.product.expanded.remove(path);}else{self.product.expanded.insert(path.clone());}self.product.sidebar_dirty=true;}
                        });}
                        Row::Remote(scope,count,_,nested)=>{let pending=self.product.pages.get(scope).is_some_and(|page|page.pending);ui.row().w_fill().pl(if *nested{50}else{34}).h(29).items_center().children(|ui|{let label=assets::text(&self.product.prefs,if pending{"common.loading"}else if *count>0{"sidebar.loadMore"}else{"sidebar.loadOlder"}).replace("{n}",&count.to_string());if more_button(ui,label,pending||!self.product.connected).clicked(){match scope{crate::catalogue::Scope::Project(path)=>self.load_project_group(path),_=>self.load_page(scope.clone(),false)}}});}
                        Row::Section(key,label,count,open)=>{ui.row().w_fill().px(2).h(40).items_center().children(|ui|{let mut theme=ui.theme();theme.font_size=12.;theme.foreground=theme.muted_foreground;ui.with_theme(theme,|ui|{let icon=assets::icon(ui,if *open{"chevron-down"}else{"chevron-right"},false);let spoken=if label.contains("{n}"){label.replace("{n}",&count.to_string())}else{format!("{label} ({count})")};if section_row(ui,&spoken,section_title(label),*count,*open,&icon).clicked(){let mut groups=self.product.prefs["sidebarGroupsOpen"].as_object().cloned().unwrap_or_default();groups.insert(key.clone(),json!(!open));self.pref("sidebarGroupsOpen",json!(groups));}});});}
                        Row::Empty(_,text,nested)=>{ui.row().w_fill().pl(if *nested{44.}else{20.}).h(30).items_center().children(|ui|{ui.text(text).text_sm().muted();});}
                        Row::LoadOlder=>{ui.row().w_fill().px(4).h(37).items_center().children(|ui|{let mut theme=ui.theme();theme.font_size=12.;theme.foreground=theme.muted_foreground;ui.with_theme(theme,|ui|{if ui.button(assets::t("sidebar.loadOlder")).ghost().align_start().w_fill().disabled(self.catalog_pending||!self.product.connected).clicked(){self.more_catalogue();}});});}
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
    fn search_dialog(&mut self, ui: &mut Ui<'_>) {
        if !ui.is_dialog_open("search") {
            self.product.search_due = None;
        }
        ui.dialog("search").title(crate::assets::t("sidebar.search")).children(|ui| {
            let response = ui
                .text_input(&mut self.product.search)
                .placeholder(crate::assets::t("palette.placeholder"))
                .w_fill()
                .response();
            let now = std::time::Instant::now();
            if response.submitted() {
                self.product.search_due = Some(now);
            } else if response.changed() {
                self.product.search_due = Some(now + SEARCH_PAUSE);
            }
            if let Some(due) = self.product.search_due.filter(|due| *due > now) {
                ui.request_repaint_after(due - now);
            } else if self.product.search_due.take().is_some() {
                self.fetch(
                    "search.threads",
                    json!({"query":self.product.search,"limit":100,"includeHidden":self.product.prefs["filters"]["showHidden"]==true,"includeInternal":self.product.prefs["filters"]["showInternal"]==true}),
                    "search",
                );
            }
            let results = &self.product.search_results;
            let mut selected = None;
            let epoch_now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as i64);
            ui.list(results.len())
                .row_height(42)
                .fill()
                .h(400)
                .row_key(|i| &results[i].id)
                .show(|ui, i| {
                    let meta = self.search_meta(&results[i], epoch_now);
                    let row = ui.action_row(&results[i].title, None, |ui, response| {
                        let theme = ui.theme();
                        ui.column()
                            .w_fill()
                            .h(40)
                            .px(8)
                            .justify_center()
                            .rounded(theme.radius)
                            .bg(if response.hovered() {
                                theme.muted
                            } else {
                                theme.muted.alpha(0.)
                            })
                            .children(|ui| {
                                ui.text(&results[i].title).text_size(14.).w_fill().truncate();
                                ui.text(&meta).text_size(12.).w_fill().truncate().muted();
                            });
                    });
                    if row.clicked() {
                        selected = Some(results[i].clone());
                    }
                });
            if let Some(thread) = selected {
                let id = thread.id.clone();
                self.upsert(vec![thread]);
                self.product.settings_page = None;
                self.open(id);
                ui.close_dialog("search");
            }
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
