//! Where a new conversation in a git repository runs: the project folder, another of its
//! worktrees, or a new worktree that `workspace.createWorktree` makes before the first send.

use crate::{Conversation, application::Pending, assets, sidebar::path_key};
use arco_proto::rpc::{CreateWorktreeResult, GitBranchesResult, WorktreeInfo, WorktreesResult};
use cpui::{Color, Font, FontWeight, Response, Ui};
use serde_json::{Value, json};

/// The original's `max-w-[12rem]` worktree switcher and `max-w-[14rem]` run location.
const SWITCHER_MAX: f32 = 192.;
const RUN_IN_MAX: f32 = 224.;

/// A worktree made for a start that then failed, reused when the same start is retried.
struct Created {
    cwd: String,
    base: Option<String>,
    path: String,
}

/// What the worktree switcher was asked for this frame.
enum Switch {
    Idle,
    /// Its menu was toggled: the worktrees are asked again.
    Opened,
    /// Another worktree was chosen to run in.
    To(String),
}

#[derive(Default)]
pub(crate) struct State {
    /// The next send first creates a worktree, while the project is a repository.
    pub(crate) new: bool,
    /// The branch the worktree starts from; `None` is the branch checked out in the project.
    pub(crate) base: Option<String>,
    /// `workspace.gitBranches` for a folder, or why it failed.
    branches: Option<(String, Result<GitBranchesResult, String>)>,
    branches_pending: Option<String>,
    created: Option<Created>,
    pub(crate) creating: bool,
    /// The run location menu is open.
    menu: bool,
    /// Why the last worktree could not be created, shown above the composer.
    pub(crate) error: Option<String>,
}

impl State {
    pub(crate) fn project_changed(&mut self) {
        self.base = None;
        self.error = None;
    }
    /// A conversation started; one started in the worktree made for it ends new worktree mode.
    pub(crate) fn started(&mut self, cwd: Option<&str>) {
        if self
            .created
            .as_ref()
            .is_some_and(|created| Some(created.path.as_str()) == cwd)
        {
            self.created = None;
            self.new = false;
            self.base = None;
        }
    }
}

fn worktree_label(worktree: &WorktreeInfo) -> String {
    worktree
        .branch
        .clone()
        .unwrap_or_else(|| match &worktree.head {
            Some(head) if worktree.detached => head.chars().take(7).collect(),
            _ => worktree
                .path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .to_owned(),
        })
}

/// The composer control look: the original's `composerControlClass`.
struct Look {
    hover: Color,
    foreground: Color,
    muted: Color,
    size: f32,
    /// The tray triggers' captions, quieter than the menus they open.
    caption: f32,
}

fn look(ui: &Ui<'_>) -> Look {
    let theme = ui.theme();
    Look {
        hover: assets::color(&assets::current_palette()["accent"]),
        foreground: theme.foreground,
        muted: theme.muted_foreground,
        size: theme.font_size,
        caption: theme.text_size(13.),
    }
}

fn background(look: &Look, on: bool) -> Color {
    if on { look.hover } else { look.hover.alpha(0.) }
}

fn check(ui: &mut Ui<'_>, look: &Look) {
    let icon = assets::icon_color_at(ui, "check", false, look.foreground, 14.);
    ui.image(&icon).size(14, 14);
}

/// A 28-pixel composer trigger of `width` drawn by `draw`, named `label` for assistive technology.
fn trigger(
    ui: &mut Ui<'_>,
    look: &Look,
    label: &str,
    width: f32,
    open: bool,
    draw: impl FnOnce(&mut Ui<'_>),
) -> Response {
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
                .bg(background(look, open || response.hovered()))
                .children(draw);
        }));
    });
    trigger.expect("the trigger row runs its children")
}

fn chevron(ui: &mut Ui<'_>, look: &Look) {
    let icon = assets::icon_color_at(ui, "chevron-down", false, look.muted.alpha(0.7), 12.);
    ui.image(&icon).size(12, 12);
}

impl Conversation {
    /// What `workspace.worktrees` said about `cwd`, asked of it or of another worktree.
    pub(crate) fn worktree_info(&self, cwd: &str) -> Option<&WorktreesResult> {
        self.product.worktrees.by_key(&path_key(cwd))
    }
    /// Asks `workspace.worktrees` about the new conversation's folder once, as the original's
    /// `refreshWorktrees`: the sidebar prefetches only its first projects.
    pub(crate) fn ensure_worktrees(&mut self, cwd: &str) {
        if self.worktree_info(cwd).is_none() {
            self.request_worktrees(cwd);
        }
    }
    /// Asks `workspace.worktrees` about `cwd` again; the answer replaces the cached one, which
    /// stays shown meanwhile and also when the question fails.
    pub(crate) fn request_worktrees(&mut self, cwd: &str) {
        let key = path_key(cwd);
        if self.product.worktrees_pending.contains_key(&key) {
            return;
        }
        self.rpc(
            "workspace.worktrees",
            json!({"cwd":cwd}),
            Pending::Worktrees(cwd.to_owned()),
        );
        self.product
            .worktrees_pending
            .insert(key, self.product.next);
    }

    pub(crate) fn finish_worktree_request(&mut self, cwd: &str, id: u64) -> bool {
        let key = path_key(cwd);
        if self.product.worktrees_pending.get(&key) != Some(&id) {
            return false;
        }
        self.product.worktrees_pending.remove(&key);
        true
    }
    /// The new conversation's folder, when it is an existing git repository, not a quick chat
    /// folder.
    fn new_conversation_repository(&self) -> Option<&WorktreesResult> {
        let cwd = &self.product.cwd;
        if cwd.is_empty() {
            return None;
        }
        let key = path_key(cwd);
        let project = self.project_by_key(&key);
        if project.is_some_and(|project| !project.exists) {
            return None;
        }
        let info = self.product.app_info.as_ref();
        let home = info
            .map(|info| path_key(&info.home_dir))
            .unwrap_or_default();
        let data = info
            .map(|info| path_key(&info.data_dir))
            .unwrap_or_default();
        let explicit =
            project.is_some_and(|project| project.pinned || project.hidden || project.added);
        if !explicit && crate::sidebar::model::quick(cwd, &home, &data) {
            return None;
        }
        self.worktree_info(cwd).filter(|info| info.is_repo)
    }
    /// A worktree can be made here: a repository, and not a remote client, which the core
    /// refuses `workspace.createWorktree`.
    fn can_create_worktree(&self) -> bool {
        !self
            .product
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client)
            && self.new_conversation_repository().is_some()
    }
    /// The next send of the new conversation creates a worktree first.
    pub(crate) fn wants_new_worktree(&self) -> bool {
        self.product.new_worktree.new && self.can_create_worktree()
    }
    fn request_branches(&mut self, again: bool) {
        let cwd = self.product.cwd.clone();
        let state = &self.product.new_worktree;
        let known = state
            .branches
            .as_ref()
            .is_some_and(|(owner, _)| *owner == cwd);
        if state.branches_pending.as_ref() == Some(&cwd) || known && !again {
            return;
        }
        self.product.new_worktree.branches_pending = Some(cwd.clone());
        self.rpc(
            "workspace.gitBranches",
            json!({"cwd":cwd}),
            Pending::GitBranches(cwd),
        );
    }
    pub(crate) fn git_branches_reply(&mut self, cwd: String, result: Result<Value, String>) {
        let state = &mut self.product.new_worktree;
        if state.branches_pending.as_ref() != Some(&cwd) {
            return;
        }
        state.branches_pending = None;
        let branches = result.and_then(|value| {
            serde_json::from_value::<GitBranchesResult>(value).map_err(|error| error.to_string())
        });
        state.branches = Some((cwd, branches));
    }
    /// The worktree for the first send in new worktree mode: the one made for this folder and
    /// base by an earlier attempt, or `None` after asking `workspace.createWorktree` for one, when
    /// [`Conversation::worktree_created`] sends again.
    pub(crate) fn new_worktree_path(&mut self) -> Option<String> {
        let cwd = self.product.cwd.clone();
        let state = &mut self.product.new_worktree;
        if let Some(created) = state
            .created
            .as_ref()
            .filter(|created| created.cwd == cwd && created.base == state.base)
        {
            return Some(created.path.clone());
        }
        state.creating = true;
        state.error = None;
        let mut params = json!({"cwd":cwd});
        if let Some(base) = &state.base {
            params["base"] = json!(base);
        }
        self.rpc(
            "workspace.createWorktree",
            params,
            Pending::CreateWorktree {
                cwd,
                generation: self.generation,
            },
        );
        None
    }
    pub(crate) fn worktree_created(
        &mut self,
        cwd: String,
        generation: u64,
        result: Result<Value, String>,
    ) {
        self.product.new_worktree.creating = false;
        let created = result.and_then(|value| {
            serde_json::from_value::<CreateWorktreeResult>(value).map_err(|error| error.to_string())
        });
        if let Ok(created) = &created {
            // The repository has one more worktree: ask again, so that the switcher lists it and
            // the sidebar groups its conversations under the project. A question asked before it
            // existed may still be on its way, so this one is asked regardless.
            self.product.worktrees_pending.remove(&path_key(&cwd));
            self.request_worktrees(&cwd);
            self.product.new_worktree.created = Some(Created {
                cwd: cwd.clone(),
                base: self.product.new_worktree.base.clone(),
                path: created.path.clone(),
            });
        }
        if generation != self.generation || !self.selected.is_empty() || cwd != self.product.cwd {
            return;
        }
        match created {
            Ok(created) => self.send_draft_in(None, Some(created.path)),
            Err(error) => self.product.new_worktree.error = Some(error),
        }
    }
    /// The controls after the project, as the original: the worktree to run in when the
    /// repository has several, then whether to run here or in a new worktree.
    pub(crate) fn worktree_controls(&mut self, ui: &mut Ui<'_>, budget: f32, row: f32) {
        let cwd = self.product.cwd.clone();
        if cwd.is_empty() {
            return;
        }
        self.ensure_worktrees(&cwd);
        // The cached answer is borrowed while the switcher draws; what it asks for is done after.
        let Some(info) = self.new_conversation_repository() else {
            return;
        };
        let look = look(ui);
        let mut budget = if budget < 96. { row } else { budget };
        let mut switch = None;
        if info.worktrees.len() > 1 {
            let (width, picked) = self.worktree_switcher(ui, &look, info, budget);
            switch = Some(picked);
            budget -= width + 4.;
            if budget < 96. {
                budget = row;
            }
        }
        match switch {
            Some(Switch::Opened) => self.request_worktrees(&cwd),
            Some(Switch::To(next)) => self.select_new_cwd(next),
            _ => {}
        }
        if self.can_create_worktree() {
            self.run_in(ui, &look, budget);
        }
    }
    /// The original `NewWorktreePicker`: here or a new worktree, and its base branch.
    fn run_in(&mut self, ui: &mut Ui<'_>, look: &Look, budget: f32) {
        let new = self.product.new_worktree.new;
        if new {
            self.request_branches(false);
        }
        let cwd = self.product.cwd.clone();
        // Borrowed, not copied: a repository can have hundreds of branches and this runs every
        // frame the tray shows, open or not.
        let state = &self.product.new_worktree;
        let branches = state
            .branches
            .as_ref()
            .filter(|(owner, _)| *owner == cwd)
            .map(|(_, branches)| branches);
        let current = branches
            .and_then(|branches| branches.as_ref().ok())
            .and_then(|branches| branches.current.clone());
        let chosen = state.base.clone().or_else(|| current.clone());
        let shown = chosen.clone().unwrap_or_else(|| "HEAD".into());
        let label = assets::t(if new {
            "worktree.new"
        } else {
            "worktree.local"
        });
        let fonts = ui.font_system();
        let label_width = fonts
            .measure(Font::ui(look.caption).weight(FontWeight::MEDIUM), label)
            .ceil()
            + 1.;
        let base_width = fonts.measure(Font::mono(10.), &shown).ceil() + 1.;
        // px-2, the 14-pixel icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + 14. + 6. + 6. + 12. + 8.;
        let room = (budget.min(RUN_IN_MAX) - chrome).max(24.);
        let label_width = label_width.min(room);
        let base_width = if new {
            Some(base_width.min(room - label_width - 6.))
                .filter(|width| *width >= base_width.min(24.))
        } else {
            None
        };
        let width = chrome + label_width + base_width.map_or(0., |width| width + 6.);
        let mut open = self.product.new_worktree.menu;
        let trigger = trigger(ui, look, assets::t("worktree.runIn"), width, open, |ui| {
            let icon = assets::icon_color_at(
                ui,
                if new { "git-branch-plus" } else { "folder" },
                false,
                look.muted,
                14.,
            );
            ui.image(&icon).size(14, 14);
            ui.text(label)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(label_width);
            if let Some(width) = base_width {
                ui.text(&shown)
                    .mono()
                    .text_size(10.)
                    .text_color(look.muted)
                    .truncate()
                    .w(width);
            }
            chevron(ui, look);
        });
        // Opening asks again, once the borrowed branches are no longer shown.
        let refresh = trigger.clicked() && !open;
        if trigger.clicked() {
            open = !open;
        }
        let mut choose_new = None;
        let mut choose_base = None;
        ui.popover(&trigger)
            .open(&mut open)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(288)
            .compact()
            .dialog(assets::t("worktree.runIn"))
            .children(|ui| {
                ui.column().w_fill().p(4).gap(0).children(|ui| {
                    ui.menu_label(assets::t("worktree.runIn"));
                    for (value, key, hint) in [
                        (false, "worktree.local", "worktree.localHint"),
                        (true, "worktree.new", "worktree.newHint"),
                    ] {
                        let response =
                            ui.action_row(assets::t(key), Some(value == new), |ui, response| {
                                ui.row()
                                    .w_fill()
                                    .px(8)
                                    .py(6)
                                    .gap(8)
                                    .items_center()
                                    .rounded(4)
                                    .bg(background(look, response.hovered()))
                                    .children(|ui| {
                                        ui.column().w_fill().gap(1).children(|ui| {
                                            ui.text(assets::t(key)).text_size(look.size).w_fill();
                                            ui.text(assets::t(hint))
                                                .text_size(look.size * 12. / 14.)
                                                .muted()
                                                .w_fill();
                                        });
                                        if value == new {
                                            check(ui, look);
                                        }
                                    });
                            });
                        if response.clicked() {
                            choose_new = Some(value);
                        }
                    }
                    if !new {
                        return;
                    }
                    ui.menu_separator();
                    ui.menu_label(assets::t("worktree.base"));
                    let quiet = |ui: &mut Ui<'_>, text: &str, busy: bool| {
                        ui.row()
                            .w_fill()
                            .px(10)
                            .py(8)
                            .gap(8)
                            .items_center()
                            .children(|ui| {
                                if busy {
                                    ui.spinner().size(14);
                                }
                                ui.text(text)
                                    .text_size(look.size * 12. / 14.)
                                    .muted()
                                    .w_fill();
                            });
                    };
                    let branches = match &branches {
                        None => return quiet(ui, assets::t("common.loading"), true),
                        Some(Err(error)) => return quiet(ui, error.as_str(), false),
                        Some(Ok(branches)) if branches.branches.is_empty() => {
                            return quiet(ui, assets::t("worktree.noBranches"), false);
                        }
                        Some(Ok(branches)) => branches,
                    };
                    ui.scroll().w_fill().max_h(240).gap(0).children(|ui| {
                        for branch in &branches.branches {
                            let selected = chosen.as_ref() == Some(branch);
                            // A menu row, so that Up and Down move through the branches.
                            let response = ui.menu_option_row(branch, selected, |ui, lit| {
                                ui.row()
                                    .w_fill()
                                    .h(32)
                                    .px(8)
                                    .gap(6)
                                    .items_center()
                                    .rounded(4)
                                    .bg(background(look, lit))
                                    .children(|ui| {
                                        ui.text(branch).mono().text_size(12.).truncate();
                                        if current.as_ref() == Some(branch) {
                                            ui.text(assets::t("worktree.current"))
                                                .text_size(10.)
                                                .muted();
                                        }
                                        ui.row().w_fill().children(|_| {});
                                        if selected {
                                            check(ui, look);
                                        }
                                    });
                            });
                            if response.clicked() {
                                choose_base = Some(branch.clone());
                            }
                        }
                    });
                });
            });
        let state = &mut self.product.new_worktree;
        if let Some(value) = choose_new {
            if value != state.new {
                state.new = value;
                state.error = None;
                self.product.focus_composer = true;
            }
            // Local closes the menu; new keeps it open on its base branches, as the original.
            open = value;
            if value {
                self.request_branches(false);
            }
        }
        if let Some(branch) = choose_base {
            // The project's own branch is the default, sent as no base at all.
            let state = &mut self.product.new_worktree;
            state.base = (Some(&branch) != current.as_ref()).then_some(branch);
            state.error = None;
            self.product.focus_composer = true;
            open = false;
        }
        self.product.new_worktree.menu = open;
        if refresh {
            self.request_worktrees(&cwd);
            if new {
                self.request_branches(true);
            }
        }
    }
    /// The original `WorktreePicker`: branch or short commit, with a "Worktree" tag off the main
    /// checkout. Returns its width and what the user did with it.
    fn worktree_switcher(
        &self,
        ui: &mut Ui<'_>,
        look: &Look,
        info: &WorktreesResult,
        budget: f32,
    ) -> (f32, Switch) {
        let key = path_key(&self.product.cwd);
        let current = self.product.worktrees.current(&key);
        let label = current
            .map(worktree_label)
            .unwrap_or_else(|| assets::t("worktree.badge").into());
        let badge = current.is_some_and(|worktree| !worktree.is_main);
        let fonts = ui.font_system();
        let badge_text = assets::t("worktree.badge");
        let badge_width = if badge {
            fonts.measure(Font::ui(10.), badge_text).ceil() + 1. + 6.
        } else {
            0.
        };
        // px-2, the 14-pixel icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + 14. + 6. + 6. + 12. + 8. + badge_width;
        let label_width = (fonts
            .measure(Font::ui(look.caption).weight(FontWeight::MEDIUM), &label)
            .ceil()
            + 1.)
            .min((budget.min(SWITCHER_MAX) - chrome).max(24.));
        let width = chrome + label_width;
        let trigger = trigger(ui, look, assets::t("worktree.switch"), width, false, |ui| {
            let icon = assets::icon_color_at(ui, "folder-git-2", false, look.muted, 14.);
            ui.image(&icon).size(14, 14);
            ui.text(&label)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(label_width);
            if badge {
                ui.text(badge_text).text_size(10.).muted();
            }
            chevron(ui, look);
        });
        let home = self
            .product
            .app_info
            .as_ref()
            .map(|info| info.home_dir.clone())
            .unwrap_or_default();
        let current_path = current.map(|worktree| path_key(&worktree.path));
        let mut next = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(320)
            .compact()
            .dialog(assets::t("worktree.switch"))
            .children(|ui| {
                ui.column().w_fill().p(4).gap(0).children(|ui| {
                    ui.menu_label(assets::t("worktree.switch"));
                    ui.scroll().w_fill().max_h(320).gap(0).children(|ui| {
                        for worktree in &info.worktrees {
                            let selected =
                                current_path.as_deref() == Some(&path_key(&worktree.path));
                            let label = worktree_label(worktree);
                            let path = super::project_picker::tilde(&worktree.path, &home);
                            let response = ui.menu_option_row(&label, selected, |ui, lit| {
                                ui.row()
                                    .w_fill()
                                    .px(8)
                                    .py(6)
                                    .gap(8)
                                    .items_center()
                                    .rounded(4)
                                    .bg(background(look, lit))
                                    .children(|ui| {
                                        ui.column().w_fill().gap(1).children(|ui| {
                                            ui.row().w_fill().gap(6).items_center().children(
                                                |ui| {
                                                    ui.text(&label)
                                                        .mono()
                                                        .text_size(12.)
                                                        .truncate();
                                                    for (shown, key) in [
                                                        (worktree.is_main, "worktree.main"),
                                                        (worktree.detached, "worktree.detached"),
                                                    ] {
                                                        if shown {
                                                            ui.text(assets::t(key))
                                                                .text_size(10.)
                                                                .muted();
                                                        }
                                                    }
                                                },
                                            );
                                            ui.text(&path)
                                                .mono()
                                                .text_size(11.)
                                                .muted()
                                                .truncate()
                                                .w_fill();
                                        });
                                        if selected {
                                            check(ui, look);
                                        }
                                    });
                            });
                            // The row's 8-pixel insets, and the check beside the current one.
                            let room = response.rect().w - 16. - if selected { 22. } else { 0. };
                            assets::tooltip_if_clipped(
                                ui,
                                &response,
                                &path,
                                cpui::Font::mono(ui.theme().text_size(11.)),
                                room,
                            );
                            if response.clicked() {
                                if !selected {
                                    next = Some(worktree.path.clone());
                                }
                                ui.close_popover();
                            }
                        }
                    });
                });
            });
        let switch = match next {
            Some(next) => Switch::To(next),
            None if trigger.clicked() => Switch::Opened,
            None => Switch::Idle,
        };
        (width, switch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository(app: &mut Conversation) {
        app.product.connected = true;
        app.product.cwd = "C:/repo".into();
        app.product.projects = vec![serde_json::from_value(json!({"path":"C:/repo","name":"repo","exists":true,"pinned":false,"hidden":false,"added":true,"threadCount":1,"lastActivityAt":1})).unwrap()];
        app.product.worktrees.replace(
            "C:/repo",
            0,
            WorktreesResult {
                is_repo: true,
                main_root: Some("C:/repo".into()),
                worktrees: vec![WorktreeInfo {
                    path: "C:/repo".into(),
                    branch: Some("main".into()),
                    head: None,
                    is_main: true,
                    is_current: true,
                    detached: false,
                }],
            },
        );
    }

    #[test]
    fn worktree_labels_prefer_the_branch_then_the_short_commit_then_the_folder() {
        let mut worktree = WorktreeInfo {
            path: "C:/x/.arco/worktrees/1a2b/repo".into(),
            branch: Some("feature".into()),
            head: Some("0123456789".into()),
            is_main: false,
            is_current: false,
            detached: false,
        };
        assert_eq!(worktree_label(&worktree), "feature");
        worktree.branch = None;
        worktree.detached = true;
        assert_eq!(worktree_label(&worktree), "0123456");
        worktree.head = None;
        assert_eq!(worktree_label(&worktree), "repo");
    }

    #[test]
    fn new_worktree_mode_needs_a_local_repository_and_resets_its_base_with_the_project() {
        let mut app = Conversation::default();
        app.product.new_worktree.new = true;
        assert!(!app.wants_new_worktree());
        repository(&mut app);
        assert!(app.wants_new_worktree());
        let previous = app.worktree_info("C:/repo").unwrap().clone();
        app.product
            .worktrees
            .replace("C:/repo", 0, WorktreesResult::default());
        assert!(!app.wants_new_worktree());
        app.product.worktrees.replace("C:/repo", 0, previous);
        app.product.app_info = Some(arco_proto::rpc::AppInfo {
            version: String::new(),
            protocol_version: 0,
            platform: "windows".into(),
            hostname: String::new(),
            home_dir: String::new(),
            data_dir: String::new(),
            remote_client: true,
        });
        assert!(
            !app.wants_new_worktree(),
            "remote clients cannot create one"
        );
        app.product.app_info = None;
        app.product.new_worktree.base = Some("dev".into());
        app.product.new_worktree.error = Some("old".into());
        app.select_new_cwd(String::new());
        assert!(!app.wants_new_worktree());
        assert_eq!(app.product.new_worktree.base, None);
        assert_eq!(app.product.new_worktree.error, None);
    }

    #[test]
    fn a_new_conversation_from_another_projects_menu_drops_the_base_branch() {
        let mut app = Conversation::default();
        repository(&mut app);
        app.product.new_worktree.new = true;
        app.product.new_worktree.base = Some("release-a".into());
        app.new_thread(Some("C:/repo".into()));
        assert_eq!(
            app.product.new_worktree.base.as_deref(),
            Some("release-a"),
            "the same project keeps its choice"
        );
        app.product.new_worktree.error = Some("old".into());
        app.new_thread(Some("C:/other".into()));
        assert_eq!(app.product.cwd, "C:/other");
        assert_eq!(app.product.new_worktree.base, None);
        assert_eq!(app.product.new_worktree.error, None);
    }

    #[test]
    fn a_superseded_worktree_reply_cannot_cancel_a_refresh_or_restore_a_deleted_tree() {
        let mut app = Conversation::default();
        repository(&mut app);
        app.request_worktrees("C:/repo");
        let old = app.product.next;
        app.product.worktrees_pending.remove("c:/repo");
        app.request_worktrees(r"C:\REPO");
        let new = app.product.next;
        app.receive_reply(old, json!({"isRepo": false, "worktrees": []}));
        assert!(app.worktree_info("C:/repo").unwrap().is_repo);
        assert_eq!(app.product.worktrees_pending["c:/repo"], new);
        app.receive_reply(new, json!({"isRepo":false,"worktrees":[]}));
        assert!(!app.worktree_info("C:/repo").unwrap().is_repo);
        assert!(app.product.worktrees_pending.is_empty());
    }

    #[test]
    fn a_failed_worktree_question_keeps_the_last_answer_and_a_new_conversation_asks_again() {
        let mut app = Conversation::default();
        repository(&mut app);
        app.request_worktrees("C:/repo");
        let id = app.product.next;
        app.reject_reply(id, "git".into(), "index.lock exists".into());
        assert!(
            app.worktree_info("C:/repo")
                .is_some_and(|info| info.is_repo)
        );
        assert!(app.product.worktrees_pending.is_empty());
        app.new_thread(Some("C:/repo".into()));
        assert!(
            app.product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Worktrees(cwd) if cwd == "C:/repo"))
        );
    }

    #[test]
    fn a_retried_start_reuses_the_worktree_made_for_the_same_folder_and_base() {
        let mut app = Conversation::default();
        repository(&mut app);
        app.product.new_worktree.new = true;
        app.product.new_worktree.base = Some("dev".into());
        assert_eq!(app.new_worktree_path(), None);
        let id = app.product.next;
        assert!(matches!(
            &app.product.pending[&id],
            Pending::CreateWorktree { cwd, .. } if cwd == "C:/repo"
        ));
        assert!(app.product.new_worktree.creating);
        app.product.pending.remove(&id);
        app.worktree_created(
            "C:/repo".into(),
            app.generation,
            Ok(json!({"path":"C:/home/.arco/worktrees/1a2b/repo","head":"abc"})),
        );
        assert!(!app.product.new_worktree.creating);
        assert_eq!(
            app.new_worktree_path().as_deref(),
            Some("C:/home/.arco/worktrees/1a2b/repo"),
            "the start failed; the retry reuses the worktree"
        );
        app.product.new_worktree.base = None;
        assert_eq!(app.new_worktree_path(), None, "another base makes another");
        app.product.new_worktree.creating = false;
        app.product.new_worktree.base = Some("dev".into());
        app.product
            .new_worktree
            .started(Some("C:/home/.arco/worktrees/1a2b/repo"));
        assert!(!app.product.new_worktree.new);
        assert_eq!(app.product.new_worktree.base, None);
        assert!(app.product.new_worktree.created.is_none());
        app.worktree_created("C:/repo".into(), app.generation, Err("bad base".into()));
        assert_eq!(app.product.new_worktree.error.as_deref(), Some("bad base"));
    }
}
