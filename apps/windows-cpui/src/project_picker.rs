//! The project folder of a new conversation: quick chat or a searchable workspace folder, as the
//! original `ProjectPicker`.

use crate::{
    Conversation, assets,
    sidebar::{model, path_key},
};
use arco_proto::{Project, rpc::AppInfo};
use cpui::{Color, Font, FontWeight, Key, Response, Ui};
use serde_json::json;

const DAY: i64 = 86_400_000;
/// The original's `w-[min(24rem,calc(100vw-2rem))]` and `max-h-[22rem]`.
const WIDTH: f32 = 384.;
const MAX_HEIGHT: f32 = 352.;
/// A one-line row, a two-line project row, a separator with its margins and a group label.
const QUICK_ROW: f32 = 32.;
const PROJECT_ROW: f32 = 48.;
const SEPARATOR_ROW: f32 = 9.;
const LABEL_ROW: f32 = 26.;
/// The search field with its rule, the list's padding, and the footer with its rule.
const SEARCH: f32 = 37.;
const LIST_PADDING: f32 = 8.;
const FOOTER: f32 = 41.;
const PROJECT_NAME_MAX: f32 = 144.;
const BRANCH_NAME_MAX: f32 = 192.;
/// The key of the folder dialog that adds a project.
const ADD_FOLDER: &str = "add-project-folder";

/// A project the picker lists, with what its rows and search need, made once when it opens.
pub(crate) struct Candidate {
    path: String,
    name: String,
    tilde: String,
    /// Lowercase name, path and `~` path, matched against each search term.
    hay: String,
    pinned: bool,
    /// Pinned, current, without threads, or active within the sidebar's activity window.
    recent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Entry {
    Quick,
    Separator,
    /// The "Older projects (n)" label.
    Older(usize),
    Project(usize),
}

impl Entry {
    fn height(self) -> f32 {
        match self {
            Entry::Quick => QUICK_ROW,
            Entry::Separator => SEPARATOR_ROW,
            Entry::Older(_) => LABEL_ROW,
            Entry::Project(_) => PROJECT_ROW,
        }
    }
    fn selectable(self) -> bool {
        matches!(self, Entry::Quick | Entry::Project(_))
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) open: bool,
    query: String,
    /// The query `entries` were built for; `None` rebuilds them.
    built: Option<String>,
    candidates: Vec<Candidate>,
    entries: Vec<Entry>,
    /// The highlighted entry, moved by the arrows and the pointer and chosen by Enter.
    active: Option<usize>,
    focus: bool,
    reveal: bool,
    pointer: Option<(f32, f32)>,
    /// Last frame's search field, which takes the arrows before the field sees them.
    input: Option<Response>,
}

pub(crate) fn tilde(path: &str, home: &str) -> String {
    if !home.is_empty()
        && path.len() >= home.len()
        && path.is_char_boundary(home.len())
        && path[..home.len()].eq_ignore_ascii_case(home)
    {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_owned()
    }
}

fn basename(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

fn activity_at(project: &Project) -> Option<i64> {
    if project.thread_count == 0 {
        project.last_activity_at
    } else {
        project.last_root_activity_at
    }
}

/// The projects a new conversation can start in, pinned first and then by activity, as the
/// original's `visibleProjects`: existing, shown, and neither scratch, temporary, a quick chat
/// folder nor a worktree Arco made (that one is reached through its repository).
pub(crate) fn candidates(
    projects: &[Project],
    info: Option<&AppInfo>,
    cwd: &str,
    days: i64,
    now: i64,
) -> Vec<Candidate> {
    let home = info.map(|info| info.home_dir.as_str()).unwrap_or("");
    let data = info.map(|info| info.data_dir.as_str()).unwrap_or("");
    let (home_key, data_key) = (path_key(home), path_key(data));
    let cwd = path_key(cwd);
    let cutoff = (days > 0).then(|| now.saturating_sub(days * DAY));
    let mut list: Vec<_> = projects
        .iter()
        .filter(|project| {
            let explicit = project.pinned || project.hidden || project.added;
            project.exists
                && !project.hidden
                && !model::temporary(&project.path)
                && !model::arco_worktree(&project.path, data)
                && (explicit || !model::quick(&project.path, &home_key, &data_key))
        })
        .collect();
    list.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| {
                activity_at(b)
                    .unwrap_or(0)
                    .cmp(&activity_at(a).unwrap_or(0))
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.path.cmp(&b.path))
    });
    list.into_iter()
        .map(|project| {
            let tilde = tilde(&project.path, home);
            let recent = project.pinned
                || path_key(&project.path) == cwd
                || project.thread_count == 0
                || cutoff.is_none_or(|cutoff| activity_at(project).is_some_and(|at| at >= cutoff));
            Candidate {
                hay: format!("{} {} {}", project.name, project.path, tilde).to_lowercase(),
                path: project.path.clone(),
                name: project.name.clone(),
                tilde,
                pinned: project.pinned,
                recent,
            }
        })
        .collect()
}

/// The rows for `query`: every term must appear in a project's name or path. Without a query,
/// quick chat, the recent projects and then the older ones under their label.
pub(crate) fn entries(candidates: &[Candidate], query: &str, quick_label: &str) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut out = Vec::new();
    if !terms.is_empty() {
        let quick = format!("{quick_label} quick scratch").to_lowercase();
        let quick = terms.iter().all(|term| quick.contains(term));
        if quick {
            out.push(Entry::Quick);
        }
        let mut first = true;
        for (index, candidate) in candidates.iter().enumerate() {
            if terms.iter().all(|term| candidate.hay.contains(term)) {
                if first && quick {
                    out.push(Entry::Separator);
                }
                first = false;
                out.push(Entry::Project(index));
            }
        }
        return out;
    }
    out.push(Entry::Quick);
    let older = candidates
        .iter()
        .filter(|candidate| !candidate.recent)
        .count();
    if older < candidates.len() {
        out.push(Entry::Separator);
        out.extend(
            (0..candidates.len())
                .filter(|&index| candidates[index].recent)
                .map(Entry::Project),
        );
    }
    if older > 0 {
        out.push(Entry::Separator);
        out.push(Entry::Older(older));
        out.extend(
            (0..candidates.len())
                .filter(|&index| !candidates[index].recent)
                .map(Entry::Project),
        );
    }
    out
}

fn step(entries: &[Entry], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = entries.len();
    let start = match (from, forward) {
        (Some(index), true) => index + 1,
        (Some(index), false) => index + count - 1,
        (None, true) => 0,
        (None, false) => count.wrapping_sub(1),
    };
    (0..count)
        .map(|offset| {
            if forward {
                (start + offset) % count
            } else {
                (start + count - offset) % count
            }
        })
        .find(|&index| entries[index].selectable())
}

/// The composer control colors: the original's `composerControlClass`.
struct Look {
    hover: Color,
    border: Color,
    foreground: Color,
    muted: Color,
    size: f32,
}

fn look(ui: &Ui<'_>) -> Look {
    let theme = ui.theme();
    Look {
        hover: assets::color(&assets::current_palette()["accent"]),
        border: theme.border.alpha(0.7),
        foreground: theme.foreground,
        muted: theme.muted_foreground,
        size: theme.font_size,
    }
}

impl Conversation {
    fn project_home(&self) -> &str {
        self.product
            .app_info
            .as_ref()
            .map(|info| info.home_dir.as_str())
            .unwrap_or("")
    }
    /// Starts the new conversation in `next`, a project folder or `""` for quick chat.
    pub(crate) fn select_new_cwd(&mut self, next: String) {
        if next == self.product.cwd {
            return;
        }
        #[cfg(windows)]
        self.cancel_voice();
        self.product.cwd = next;
        self.product.focus_composer = true;
        self.product.new_worktree.project_changed();
        self.pref("lastProject", json!(self.product.cwd));
        let cwd = self.product.cwd.clone();
        if !cwd.is_empty() {
            self.request_worktrees(&cwd);
        }
        self.load_options(false);
    }
    fn open_project_picker(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_millis() as i64)
            .unwrap_or_default();
        let days = model::activity_days(&self.product.prefs);
        let state = &mut self.product.project_picker;
        state.candidates = candidates(
            &self.product.projects,
            self.product.app_info.as_ref(),
            &self.product.cwd,
            days,
            now,
        );
        state.query.clear();
        state.input = None;
        state.built = None;
        state.active = None;
        state.focus = true;
        state.pointer = None;
        state.open = true;
    }
    /// The tray's left side: a new conversation picks its project and worktree, an open one
    /// shows where it runs.
    pub(crate) fn place_controls(&mut self, ui: &mut Ui<'_>, new: bool) {
        let creating = new && self.product.new_worktree.creating;
        ui.row()
            .w_fill()
            .gap(4)
            .flex_wrap()
            .items_center()
            .disabled(creating)
            .children(|ui| {
                if new {
                    let available = ui.available_width();
                    let used = self.project_picker(ui, available);
                    self.worktree_controls(ui, (available - used - 4.).max(0.), available);
                    self.agent_picker(ui);
                } else {
                    self.thread_place(ui);
                }
            });
    }
    /// The open conversation's project and branch, drawn as a new conversation's triggers. The
    /// project's menu shows its files or hands the folder to outside tools; the branch's shows
    /// its history and changes. Neither moves the conversation: its agent runs in that folder.
    fn thread_place(&mut self, ui: &mut Ui<'_>) {
        let Some(cwd) = self.product.thread.as_ref().and_then(|t| t.cwd.clone()) else {
            return;
        };
        if cwd.is_empty() {
            return;
        }
        self.ensure_worktrees(&cwd);
        let key = path_key(&cwd);
        let branch = self
            .product
            .worktrees
            .current(&key)
            .and_then(|worktree| worktree.branch.clone());
        let name = self
            .project_by_key(&key)
            .map(|project| project.name.clone())
            .unwrap_or_else(|| basename(&cwd).to_owned());
        let look = look(ui);
        let size = ui.theme().text_size(13.);
        let medium = Font::ui(size).weight(FontWeight::MEDIUM);
        let fonts = ui.font_system();
        let name_width = (fonts.measure(medium, &name).ceil() + 1.).min(PROJECT_NAME_MAX);
        let branch_width = branch
            .as_deref()
            .map(|branch| (fonts.measure(Font::ui(size), branch).ceil() + 1.).min(BRANCH_NAME_MAX));
        let mut action = None;
        let project = place_trigger(ui, &look, assets::t("composer.project"), name_width, |ui| {
            assets::project_folder(ui, 14.);
            ui.text(&name)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(name_width);
        });
        assets::tooltip_if_clipped(ui, &project, &name, medium, name_width);
        place_menu(
            ui,
            &look,
            &project,
            &[
                ("file-search", "files.title", PlaceAction::Files),
                ("folder-open", "open.folder", PlaceAction::Folder),
                ("code", "open.editor", PlaceAction::Editor),
                ("terminal", "open.terminal", PlaceAction::Terminal),
                ("copy", "open.copyPath", PlaceAction::CopyPath),
            ],
            &mut action,
        );
        if let (Some(branch), Some(width)) = (&branch, branch_width) {
            let trigger = place_trigger(ui, &look, branch, width, |ui| {
                let icon = assets::icon_color_at(ui, "git-branch", false, look.muted, 14.);
                ui.image(&icon).size(14, 14);
                ui.text(branch)
                    .text_size(13.)
                    .text_color(look.muted)
                    .truncate()
                    .w(width);
            });
            assets::tooltip_if_clipped(ui, &trigger, branch, Font::ui(size), width);
            place_menu(
                ui,
                &look,
                &trigger,
                &[
                    ("history", "git.history", PlaceAction::History),
                    ("git-diff", "changes.title", PlaceAction::Changes),
                ],
                &mut action,
            );
        }
        let target = |target: &str| json!({"cwd":cwd,"target":target});
        match action {
            Some(PlaceAction::Files) => self.show_workspace("files"),
            Some(PlaceAction::History) => self.show_workspace("history"),
            Some(PlaceAction::Changes) => self.show_workspace("changes"),
            Some(PlaceAction::Folder) => self.action("workspace.openExternal", target("folder")),
            Some(PlaceAction::Editor) => self.action("workspace.openExternal", target("editor")),
            Some(PlaceAction::Terminal) => {
                self.action("workspace.openExternal", target("terminal"))
            }
            Some(PlaceAction::CopyPath) => ui.copy_text(cwd.clone()),
            None => {}
        }
    }
    /// Returns the trigger's width.
    fn project_picker(&mut self, ui: &mut Ui<'_>, available: f32) -> f32 {
        let (trigger, width) = self.project_trigger(ui, available);
        if trigger.clicked() {
            if self.product.project_picker.open {
                self.product.project_picker.open = false;
            } else {
                self.open_project_picker();
            }
        }
        let mut state = std::mem::take(&mut self.product.project_picker);
        let mut chosen = None;
        let mut add_folder = false;
        let mut open = state.open;
        let (window_width, window_height) = ui.window_size();
        let quick_label = assets::t("composer.quickChat");
        if state.built.as_deref() != Some(state.query.as_str()) {
            state.entries = entries(&state.candidates, &state.query, quick_label);
            state.built = Some(state.query.clone());
            state.active = if state.query.trim().is_empty() {
                None
            } else {
                step(&state.entries, None, true)
            };
            state.reveal = true;
        }
        let cwd = path_key(&self.product.cwd);
        let look = look(ui);
        ui.popover(&trigger)
            .open(&mut open)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w((window_width - 32.).clamp(0., WIDTH))
            .compact()
            .dialog(assets::t("composer.project"))
            .children(|ui| {
                ui.column().w_fill().gap(0).children(|ui| {
                    let mut submitted = false;
                    if state
                        .input
                        .as_ref()
                        .is_some_and(|input| ui.is_focused(input))
                        && ui.input().preedit.is_empty()
                    {
                        for (key, forward) in [(Key::Down, true), (Key::Up, false)] {
                            if ui.take_key(key) {
                                state.active = step(&state.entries, state.active, forward);
                                state.reveal = true;
                            }
                        }
                    }
                    ui.row()
                        .w_fill()
                        .h(36)
                        .px(12)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            let icon = assets::icon_color_at(ui, "search", false, look.muted, 14.);
                            ui.image(&icon).size(14, 14);
                            let input = ui
                                .text_input(&mut state.query)
                                .unframed()
                                .placeholder(format!("{}…", assets::t("composer.project")))
                                .aria_label(assets::t("sidebar.search"))
                                .w_fill()
                                .response();
                            if std::mem::take(&mut state.focus) {
                                ui.focus(&input);
                            }
                            state.input = Some(input);
                            submitted = input.submitted();
                        });
                    ui.separator();
                    if submitted && let Some(index) = state.active {
                        chosen = Some(index);
                    }
                    if state.entries.is_empty() {
                        ui.column()
                            .w_fill()
                            .px(12)
                            .py(12)
                            .items_center()
                            .children(|ui| {
                                ui.text(assets::t("composer.noProjects"))
                                    .text_size(look.size * 12. / 14.)
                                    .muted();
                            });
                    } else {
                        let content: f32 = state.entries.iter().map(|entry| entry.height()).sum();
                        let room = (MAX_HEIGHT - SEARCH - FOOTER - LIST_PADDING)
                            .min(window_height * 0.6 - SEARCH - FOOTER)
                            .max(PROJECT_ROW * 2.);
                        // At rest end the menu on a whole project, never half a second line.
                        let mut visible = 0.;
                        let mut list_height = 0.;
                        for entry in &state.entries {
                            visible += entry.height();
                            if visible > room {
                                break;
                            }
                            if entry.selectable() {
                                list_height = visible;
                            }
                        }
                        let pointer = ui.pointer();
                        let moved = pointer != state.pointer;
                        state.pointer = pointer;
                        ui.column().w_fill().p(4).children(|ui| {
                            let entries = &state.entries;
                            let candidates = &state.candidates;
                            let active = state.active;
                            let mut hovered = None;
                            let list = ui
                                .list(entries.len())
                                .estimated_row_height(PROJECT_ROW)
                                .h(if content <= room || list_height == 0. {
                                    content.min(room)
                                } else {
                                    list_height
                                })
                                .row_key(|index| match entries[index] {
                                    Entry::Project(at) => candidates[at].path.as_str(),
                                    Entry::Quick => "\0quick",
                                    Entry::Separator => "\0separator",
                                    Entry::Older(_) => "\0older",
                                })
                                .show(|ui, index| {
                                    let entry = entries[index];
                                    let response = match entry {
                                        Entry::Separator => {
                                            ui.row()
                                                .w_fill()
                                                .h(SEPARATOR_ROW)
                                                .items_center()
                                                .children(|ui| {
                                                    ui.row()
                                                        .w_fill()
                                                        .h(1)
                                                        .bg(look.border)
                                                        .children(|_| {});
                                                });
                                            return;
                                        }
                                        Entry::Older(count) => {
                                            ui.row()
                                                .w_fill()
                                                .h(LABEL_ROW)
                                                .px(8)
                                                .pt(6)
                                                .pb(4)
                                                .children(|ui| {
                                                    ui.text(
                                                        assets::t("sidebar.olderProjects")
                                                            .replace("{n}", &count.to_string()),
                                                    )
                                                    .text_size(look.size * 12. / 14.)
                                                    .font_medium()
                                                    .muted()
                                                    .truncate()
                                                    .w_fill();
                                                });
                                            return;
                                        }
                                        Entry::Quick => quick_entry(
                                            ui,
                                            &look,
                                            quick_label,
                                            active == Some(index),
                                            cwd.is_empty(),
                                        ),
                                        Entry::Project(at) => {
                                            let candidate = &candidates[at];
                                            project_entry(
                                                ui,
                                                &look,
                                                candidate,
                                                active == Some(index),
                                                path_key(&candidate.path) == cwd,
                                            )
                                        }
                                    };
                                    if moved && response.hovered() {
                                        hovered = Some(index);
                                    }
                                    if response.clicked() {
                                        chosen = Some(index);
                                    }
                                });
                            if let Some(index) = hovered {
                                state.active = Some(index);
                            }
                            if std::mem::take(&mut state.reveal)
                                && let Some(index) = state.active
                            {
                                ui.scroll_to_row(&list, index);
                            }
                        });
                    }
                    ui.separator();
                    ui.column().w_fill().p(4).children(|ui| {
                        let response =
                            ui.action_row(assets::t("composer.addFolder"), None, |ui, response| {
                                ui.row()
                                    .w_fill()
                                    .h(32)
                                    .px(8)
                                    .gap(8)
                                    .items_center()
                                    .rounded(4)
                                    .bg(if response.hovered() {
                                        look.hover
                                    } else {
                                        look.hover.alpha(0.)
                                    })
                                    .children(|ui| {
                                        let icon = assets::icon_color_at(
                                            ui,
                                            "folder-plus",
                                            false,
                                            look.muted,
                                            16.,
                                        );
                                        ui.image(&icon).size(16, 16);
                                        ui.text(assets::t("composer.addFolder"))
                                            .text_size(look.size)
                                            .truncate()
                                            .w_fill();
                                    });
                            });
                        add_folder = response.clicked();
                    });
                });
            });
        let choice = chosen.and_then(|index| match state.entries.get(index) {
            Some(Entry::Quick) => Some(String::new()),
            Some(Entry::Project(at)) => state.candidates.get(*at).map(|c| c.path.clone()),
            _ => None,
        });
        state.open = open && choice.is_none() && !add_folder;
        if !state.open {
            state.candidates = Vec::new();
            state.entries = Vec::new();
            state.built = None;
        }
        self.product.project_picker = state;
        if let Some(next) = choice {
            self.select_new_cwd(next);
        }
        // The system's folder dialog runs beside the window, which keeps drawing; the folder
        // arrives in a later frame.
        if add_folder {
            ui.show_file_dialog(ADD_FOLDER, cpui::FileDialog::open_folder());
        }
        if let Some([path]) = ui.file_dialog_result(ADD_FOLDER) {
            let path = path.to_string_lossy().into_owned();
            self.action("projects.add", json!({"path":path}));
            self.select_new_cwd(path);
        }
        width
    }
    /// The trigger: folder, name and chevron, or the quick chat icon; the name is in its
    /// tooltip only when cut short.
    fn project_trigger(&mut self, ui: &mut Ui<'_>, available: f32) -> (Response, f32) {
        let look = look(ui);
        let cwd = self.product.cwd.clone();
        let quick = cwd.is_empty();
        let key = path_key(&cwd);
        let project = self.project_by_key(&key);
        let home = self.project_home();
        let name = if quick {
            assets::t("composer.quickChat").to_owned()
        } else {
            project
                .map(|project| project.name.clone())
                .or_else(|| Some(basename(&cwd).to_owned()).filter(|name| !name.is_empty()))
                .unwrap_or_else(|| tilde(&cwd, home))
        };
        let missing = project.is_some_and(|project| !project.exists);
        // The tray under the card speaks quieter than the card: 13-pixel muted captions.
        let size = ui.theme().text_size(13.);
        let name_font = if quick {
            Font::ui(size)
        } else {
            Font::ui(size).weight(FontWeight::MEDIUM)
        };
        let icon_size = 14.;
        // px-2, the icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + icon_size + 6. + 6. + 12. + 8.;
        let fonts = ui.font_system();
        let mut name_width = fonts.measure(name_font, &name).ceil() + 1.;
        if !quick {
            name_width = name_width.min(PROJECT_NAME_MAX);
        }
        name_width = name_width.min((available - chrome).max(16.));
        let width = chrome + name_width;
        let open = self.product.project_picker.open;
        let mut trigger = None;
        ui.row().w(width).children(|ui| {
            trigger = Some(
                ui.action_row(assets::t("composer.project"), None, |ui, response| {
                    ui.row()
                        .w_fill()
                        .h(28)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(6)
                        .bg(if open || response.hovered() {
                            look.hover
                        } else {
                            look.hover.alpha(0.)
                        })
                        .children(|ui| {
                            if !quick && !missing {
                                assets::project_folder(ui, icon_size);
                            } else {
                                let icon = assets::icon_color_at(
                                    ui,
                                    if missing {
                                        "folder-x"
                                    } else {
                                        "message-square"
                                    },
                                    false,
                                    if missing {
                                        look.muted.alpha(0.7)
                                    } else {
                                        look.muted
                                    },
                                    icon_size,
                                );
                                ui.image(&icon).size(icon_size, icon_size);
                            }
                            let text = ui.text(&name).truncate().w(name_width);
                            if quick {
                                text.text_size(13.).text_color(look.muted);
                            } else {
                                text.text_size(13.)
                                    .font_medium()
                                    .text_color(look.foreground.alpha(0.7));
                            }
                            let chevron = assets::icon_color_at(
                                ui,
                                "chevron-down",
                                false,
                                look.muted.alpha(0.7),
                                12.,
                            );
                            ui.image(&chevron).size(12, 12);
                        });
                }),
            );
        });
        let trigger = trigger.expect("the trigger row runs its children");
        assets::tooltip_if_clipped(ui, &trigger, &name, name_font, name_width);
        (trigger, width)
    }
}

#[derive(Clone, Copy)]
enum PlaceAction {
    Files,
    Folder,
    Editor,
    Terminal,
    CopyPath,
    History,
    Changes,
}

/// A 28-pixel tray trigger: what `draw` puts in, of `text` wide with a 14-pixel icon, then a
/// chevron, as the new conversation's.
fn place_trigger(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    text: f32,
    draw: impl FnOnce(&mut Ui<'_>),
) -> Response {
    // px-2, the icon, gap-1.5 between the parts, and the 12-pixel chevron.
    let width = 8. + 14. + 6. + text + 6. + 12. + 8.;
    let mut trigger = None;
    ui.row().w(width).children(|ui| {
        trigger = Some(ui.action_row(label, None, |ui, response| {
            ui.row()
                .w_fill()
                .h(28)
                .px(8)
                .gap(6)
                .items_center()
                .rounded(6)
                .bg(row_background(look, response.hovered()))
                .children(|ui| {
                    draw(ui);
                    let chevron = assets::icon_color_at(
                        ui,
                        "chevron-down",
                        false,
                        look.muted.alpha(0.7),
                        12.,
                    );
                    ui.image(&chevron).size(12, 12);
                });
        }));
    });
    trigger.expect("the trigger row runs its children")
}

/// The menu above a tray trigger: `items` as icon, text key and the action it asks for.
fn place_menu(
    ui: &mut Ui<'_>,
    look: &Look,
    trigger: &Response,
    items: &[(&str, &'static str, PlaceAction)],
    action: &mut Option<PlaceAction>,
) {
    ui.dropdown_menu(trigger)
        .side(cpui::Side::Top)
        .align(cpui::Align::Start)
        .children(|ui| {
            for &(icon, key, choice) in items {
                let icon = assets::icon_color_at(ui, icon, false, look.muted, 16.);
                if ui.menu_item(assets::t(key)).icon(&icon).clicked() {
                    *action = Some(choice);
                }
            }
        });
}

fn row_background(look: &Look, active: bool) -> Color {
    if active {
        look.hover
    } else {
        look.hover.alpha(0.)
    }
}

fn check(ui: &mut Ui<'_>, look: &Look) {
    let icon = assets::icon_color_at(ui, "check", false, look.foreground, 14.);
    ui.image(&icon).size(14, 14);
}

fn quick_entry(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    active: bool,
    selected: bool,
) -> Response {
    ui.action_row(label, None, |ui, _| {
        ui.row()
            .w_fill()
            .h(QUICK_ROW)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(4)
            .bg(row_background(look, active))
            .children(|ui| {
                let icon = assets::icon_color_at(ui, "message-square", false, look.muted, 16.);
                ui.image(&icon).size(16, 16);
                ui.text(label).text_size(look.size).truncate().w_fill();
                if selected {
                    check(ui, look);
                }
            });
    })
}

fn project_entry(
    ui: &mut Ui<'_>,
    look: &Look,
    candidate: &Candidate,
    active: bool,
    selected: bool,
) -> Response {
    let response = ui.action_row(&candidate.name, None, |ui, _| {
        ui.row()
            .w_fill()
            .h(PROJECT_ROW)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(4)
            .bg(row_background(look, active))
            .children(|ui| {
                assets::project_folder(ui, 20.);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(&candidate.name)
                        .text_size(look.size)
                        .font_medium()
                        .truncate()
                        .w_fill();
                    ui.text(&candidate.tilde)
                        .mono()
                        .text_size(11.)
                        .muted()
                        .truncate()
                        .w_fill();
                });
                if candidate.pinned {
                    let icon = assets::icon_color_at(ui, "pin", false, look.muted.alpha(0.6), 12.);
                    ui.image(&icon)
                        .size(12, 12)
                        .aria_label(assets::t("sidebar.pin"));
                }
                if selected {
                    check(ui, look);
                }
            });
    });
    // The row's 8-pixel insets, the 20-pixel mark and its 10-pixel gap, and the pin and check
    // with their gaps.
    let room = response.rect().w
        - 16.
        - 30.
        - if candidate.pinned { 22. } else { 0. }
        - if selected { 24. } else { 0. };
    assets::tooltip_if_clipped(
        ui,
        &response,
        &candidate.tilde,
        Font::mono(ui.theme().text_size(11.)),
        room,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(path: &str, threads: u32, at: Option<i64>) -> Project {
        Project {
            path: path.into(),
            name: basename(path).into(),
            exists: true,
            pinned: false,
            hidden: false,
            added: true,
            thread_count: threads,
            root_thread_count: threads,
            last_activity_at: at,
            last_root_activity_at: at,
        }
    }

    fn names(list: &[Candidate], entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Quick => "quick".into(),
                Entry::Separator => "-".into(),
                Entry::Older(n) => format!("older {n}"),
                Entry::Project(at) => list[*at].name.clone(),
            })
            .collect()
    }

    #[test]
    fn projects_split_into_recent_and_older_by_the_activity_window_and_search_every_term() {
        let now = 100 * DAY;
        let mut pinned = project("C:/old-pinned", 3, Some(DAY));
        pinned.pinned = true;
        let mut hidden = project("C:/hidden", 1, Some(now));
        hidden.hidden = true;
        let mut gone = project("C:/gone", 1, Some(now));
        gone.exists = false;
        let projects = vec![
            project("C:/Users/a/work/alpha", 1, Some(now - DAY)),
            project("C:/Users/a/work/beta", 2, Some(now - 30 * DAY)),
            project("C:/Users/a/empty", 0, None),
            project("C:/Users/a/current", 1, Some(DAY)),
            pinned,
            hidden,
            gone,
            project("C:/Users/a/.arco/worktrees/1a2b/alpha", 1, Some(now)),
            project("C:/Users/a/.arco/scratch/s1", 1, Some(now)),
            project("C:/work/.orchestra/run", 1, Some(now)),
        ];
        let info = AppInfo {
            version: String::new(),
            protocol_version: 0,
            platform: "windows".into(),
            hostname: String::new(),
            home_dir: "C:/Users/a".into(),
            data_dir: "C:/Users/a/.arco".into(),
            remote_client: false,
        };
        let list = candidates(&projects, Some(&info), "c:/users/a/current", 14, now);
        assert_eq!(
            names(&list, &entries(&list, "", "Quick chat")),
            [
                "quick",
                "-",
                "old-pinned",
                "alpha",
                "current",
                "empty",
                "-",
                "older 1",
                "beta"
            ]
        );
        assert_eq!(list[1].tilde, "~/work/alpha");
        let all = candidates(&projects, Some(&info), "", 0, now);
        assert_eq!(
            names(&all, &entries(&all, "", "Quick chat")),
            [
                "quick",
                "-",
                "old-pinned",
                "alpha",
                "beta",
                "current",
                "empty"
            ]
        );
        assert_eq!(
            names(&list, &entries(&list, "  WORK  al ", "Quick chat")),
            ["alpha"]
        );
        assert_eq!(
            names(&list, &entries(&list, "~/work", "Quick chat")),
            ["alpha", "beta"]
        );
        assert_eq!(
            names(&list, &entries(&list, "quick", "Quick chat")),
            ["quick"]
        );
        assert_eq!(names(&list, &entries(&list, "快速", "快速对话")), ["quick"]);
        assert!(entries(&list, "nothing-matches", "Quick chat").is_empty());
        let rows = entries(&list, "", "Quick chat");
        assert_eq!(step(&rows, None, true), Some(0));
        assert_eq!(step(&rows, Some(0), true), Some(2));
        assert_eq!(step(&rows, Some(5), true), Some(8));
        assert_eq!(step(&rows, Some(8), true), Some(0));
        assert_eq!(step(&rows, Some(0), false), Some(8));
        assert_eq!(step(&[], None, true), None);
    }

    #[test]
    fn three_hundred_projects_filter_in_one_pass_over_cached_lowercase_text() {
        let now = 100 * DAY;
        let projects: Vec<_> = (0..300)
            .map(|i| project(&format!("D:/Code/Repo-{i:03}"), 1, Some(now - i * DAY)))
            .collect();
        let list = candidates(&projects, None, "", 14, now);
        assert_eq!(list.len(), 300);
        assert!(
            list.iter()
                .all(|candidate| candidate.hay.contains("d:/code/repo-"))
        );
        let started = std::time::Instant::now();
        for query in ["r", "re", "rep", "repo-2", "repo-29", "repo-299"] {
            entries(&list, query, "Quick chat");
        }
        assert!(started.elapsed() < std::time::Duration::from_millis(50));
        assert_eq!(
            names(&list, &entries(&list, "REPO-29", "Quick chat")),
            (290..300)
                .map(|i| format!("Repo-{i:03}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(tilde("C:\\Users\\A\\x", "c:\\users\\a"), "~\\x");
        assert_eq!(tilde("D:/x", "C:/Users/a"), "D:/x");
    }
}
