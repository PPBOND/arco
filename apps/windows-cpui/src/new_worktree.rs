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
    branches_pending: Option<(String, u64)>,
    created: Option<Created>,
    /// The request that creates a worktree for this page.
    pub(crate) creating: Option<u64>,
    pub(crate) first_send: Option<Box<crate::application::FirstSend>>,
    /// The run location menu is open.
    menu: bool,
    /// Why the last worktree could not be created, shown above the composer.
    pub(crate) error: Option<String>,
}

impl State {
    fn leave_creation(&mut self) {
        // The old request can still refresh its repository, but cannot hold this composer.
        self.creating = None;
        self.first_send = None;
    }

    pub(crate) fn project_changed(&mut self) {
        self.leave_creation();
        self.base = None;
        self.error = None;
        self.branches = None;
        self.branches_pending = None;
        self.menu = false;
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

#[path = "new_worktree/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "new_worktree/controls.rs"]
mod controls;
#[path = "new_worktree/creation.rs"]
mod creation;
