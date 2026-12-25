//! The branch popover. The host reads the repository. Work starts on open, never on idle frames.
use crate::{
    Conversation,
    application::{Asked, answer},
    assets,
};
use arco_proto::rpc::{
    BranchCommitsResult, BranchOverview, BranchRequestResult, CommitRange, Forge,
    GitBranchesResult, MergeState, PullRequest, PullRequestFailure,
};
use cpui::{Color, Response, Ui};
use serde_json::json;
use std::time::{Duration, Instant};

#[path = "branch_words.rs"]
mod words;
use words::Words;

type Lookup = Result<Option<PullRequest>, PullRequestFailure>;
type Choices = Vec<(String, String)>;

/// What the list under the title shows: a name and what to open for each.
enum Listing {
    Branches(Asked<GitBranchesResult>),
    Commits(Asked<BranchCommitsResult>),
}

impl Listing {
    fn poll(&mut self) -> Option<Option<Choices>> {
        Some(match self {
            Self::Branches(asked) => asked.poll()?.ok().map(|result| {
                let branch = |name: String| {
                    let target = format!("refs/heads/{name}");
                    (name, target)
                };
                result.branches.into_iter().map(branch).collect()
            }),
            Self::Commits(asked) => asked.poll()?.ok().map(|result| {
                let commit = |commit: arco_proto::rpc::BranchCommit| {
                    let short: String = commit.id.chars().take(8).collect();
                    (format!("{short}  {}", commit.title), commit.id)
                };
                result.commits.into_iter().map(commit).collect()
            }),
        })
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    cwd: String,
    owner: String,
    branch: String,
    open: bool,
    drawn: bool,
    list: bool,
    local: Option<Asked<BranchOverview>>,
    data: Option<BranchOverview>,
    updated: Option<Instant>,
    failed: bool,
    outgoing: bool,
    names: Option<Choices>,
    listing: Option<Listing>,
    remote: Option<Asked<BranchRequestResult>>,
    request: Option<Lookup>,
    checked: Option<Instant>,
    refresh_remote: bool,
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    Refresh,
    Branches,
    Outgoing(CommitRange),
    Changes,
    History,
    Lookup,
    Browser(String),
    Commit(String),
}

impl Panel {
    #[cfg(test)]
    pub(crate) fn sample(owner: &str, cwd: &str, dark: bool) -> Box<Self> {
        Box::new(Self {
            cwd: cwd.into(),
            owner: owner.into(),
            branch: "main".into(),
            updated: Some(Instant::now()),
            data: Some(BranchOverview {
                branch: "main".into(),
                changed: if dark { 3 } else { 0 },
                conflicts: if dark { 1 } else { 0 },
                upstream: Some("origin/main".into()),
                published: true,
                counts: Some(if dark { (2, 1) } else { (0, 0) }),
                fetched_at: None,
                forge: Some(if dark {
                    Forge::GitHub("org/app".into())
                } else {
                    Forge::GitLab("org/app".into())
                }),
                cli_available: dark,
                outgoing: None,
            }),
            request: dark.then(|| {
                Ok(Some(PullRequest {
                    number: 126,
                    title: "Review branch changes".into(),
                    merge: MergeState::Conflict,
                }))
            }),
            checked: Some(Instant::now()),
            names: Some(vec![
                ("main".into(), "refs/heads/main".into()),
                ("release".into(), "refs/heads/release".into()),
            ]),
            ..Default::default()
        })
    }
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        !self.open
            && self.names.is_none()
            && self.local.is_none()
            && self.remote.is_none()
            && self.listing.is_none()
    }
    pub(crate) fn end_frame(&mut self) {
        if self.open && !std::mem::take(&mut self.drawn) {
            self.close();
        }
    }
    fn close(&mut self) {
        self.open = false;
        self.list = false;
        self.outgoing = false;
        self.names = None;
        self.listing = None;
        self.remote = None;
        self.local = None;
        self.refresh_remote = false;
        self.drawn = false;
    }
    fn refresh(&mut self, app: &mut Conversation) {
        if self.local.is_none() {
            self.failed = false;
            self.local = Some(app.ask("workspace.branch", json!({"cwd": self.cwd})));
        }
    }
    fn query(&mut self, app: &mut Conversation) {
        let known = self.data.as_ref();
        if self.remote.is_none() && known.is_some_and(|d| d.cli_available && d.forge.is_some()) {
            let params = json!({"cwd": self.cwd});
            self.remote = Some(app.ask("workspace.branchRequest", params));
        }
    }
    fn poll(&mut self) {
        if let Some(result) = answer(&mut self.local) {
            self.failed = result.is_err();
            if self.failed {
                self.data = None;
                self.updated = None;
                self.remote = None;
                self.request = None;
                self.refresh_remote = false;
            }
            if let Ok(data) = result {
                if self
                    .data
                    .as_ref()
                    .is_none_or(|d| d.forge != data.forge || d.branch != data.branch)
                {
                    self.request = None;
                    self.checked = None;
                    self.remote = None;
                    self.refresh_remote = false;
                }
                self.data = Some(data);
                self.updated = Some(Instant::now());
            }
        }
        if let Some(result) = answer(&mut self.remote) {
            self.request = Some(match result {
                Ok(BranchRequestResult {
                    failure: Some(failure),
                    ..
                }) => Err(failure),
                Ok(result) => Ok(result.request),
                Err(_) => Err(PullRequestFailure::Failed),
            });
            self.checked = Some(Instant::now());
        }
        if let Some(names) = self.listing.as_mut().and_then(Listing::poll) {
            self.listing = None;
            self.names = names;
        }
    }
}

fn icon(ui: &mut Ui<'_>, name: &str, color: Color, size: f32) {
    let image = assets::icon_color_at(ui, name, false, color, size);
    ui.image(&image).size(size, size);
}

#[cfg(test)]
#[test]
fn closing_leaves_nothing_that_waits() {
    let (_, local) = Asked::new();
    let (_, listing) = Asked::new();
    let (_, remote) = Asked::new();
    let mut panel = Panel {
        open: true,
        list: true,
        local: Some(local),
        listing: Some(Listing::Branches(listing)),
        remote: Some(remote),
        ..Default::default()
    };
    panel.end_frame();
    assert!(panel.idle());
}

fn steps(ui: &mut Ui<'_>, p: &Panel, w: &Words, action: &mut Action) {
    let steps = step_labels(p, w);
    ui.row().w_fill().gap(0).children(|ui| {
        for (i, (glyph, title, value)) in steps.iter().enumerate() {
            if step_button(ui, i, glyph, title, value) {
                *action = step_action(p, i);
            }
        }
    });
}

fn step_labels(p: &Panel, w: &Words) -> [(&'static str, &'static str, String); 5] {
    let d = p.data.as_ref();
    let request = p
        .request
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .and_then(Option::as_ref);
    let dash = "—".to_owned();
    let label = match d.and_then(|o| o.forge.as_ref()) {
        Some(Forge::GitLab(_)) => "MR",
        Some(Forge::GitHub(_)) => "PR",
        None => "PR / MR",
    };
    [
        (
            "pencil",
            w.changes,
            d.map(|v| v.changed.to_string())
                .unwrap_or_else(|| dash.clone()),
        ),
        (
            "git-commit-horizontal",
            w.ahead,
            d.and_then(|v| v.counts)
                .map(|c| c.0.to_string())
                .unwrap_or_else(|| dash.clone()),
        ),
        (
            "arrow-up",
            w.remote,
            d.map(|v| if v.published { w.published } else { w.local })
                .unwrap_or("—")
                .into(),
        ),
        (
            "git-fork",
            label,
            request
                .map(|r| format!("#{}", r.number))
                .unwrap_or_else(|| dash.clone()),
        ),
        (
            "git-branch",
            w.merge,
            request.map(|r| w.status(r.merge)).unwrap_or("—").into(),
        ),
    ]
}

fn step_button(ui: &mut Ui<'_>, i: usize, glyph: &str, title: &str, value: &str) -> bool {
    let mut clicked = false;
    let t = ui.theme();
    ui.column().w_fill().min_w(0).children(|ui| {
        let r = ui.action_row(title, None, |ui, r| {
            let color = if r.hovered() {
                t.accent
            } else {
                t.muted_foreground
            };
            ui.column().w_fill().items_center().gap(4).children(|ui| {
                ui.row().w_fill().items_center().gap(0).children(|ui| {
                    for left in [true, false] {
                        if !left {
                            ui.row()
                                .size(26, 26)
                                .center()
                                .rounded(13)
                                .border(1, t.border_strong)
                                .children(|ui| icon(ui, glyph, color, 13.));
                        }
                        ui.row()
                            .w_fill()
                            .h(1)
                            .bg(if (left && i == 0) || (!left && i == 4) {
                                t.border.alpha(0.)
                            } else {
                                t.border_strong
                            })
                            .children(|_| {});
                    }
                });
                ui.text(title).text_size(12.).text_color(color).truncate();
                ui.text(value).text_size(12.).font_medium().truncate();
            });
        });
        clicked = r.clicked();
    });
    clicked
}
fn step_action(p: &Panel, i: usize) -> Action {
    let d = p.data.as_ref();
    let request = p
        .request
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .and_then(Option::as_ref);
    match i {
        0 => Action::Changes,
        1 => d
            .and_then(|o| o.outgoing.clone())
            .map_or(Action::History, Action::Outgoing),
        2 => d
            .filter(|o| o.published)
            .and_then(|o| o.upstream.clone())
            .map_or(Action::History, Action::Commit),
        _ => match d.and_then(|o| o.forge.as_ref()) {
            Some(forge) if request.is_some() => {
                Action::Browser(forge.page(request.map(|r| r.number)))
            }
            Some(forge) if d.is_some_and(|o| !o.cli_available) => Action::Browser(forge.page(None)),
            Some(_) => Action::Lookup,
            None => Action::None,
        },
    }
}

fn summary(ui: &mut Ui<'_>, p: &Panel, w: &Words) {
    let theme = ui.theme();
    let palette = assets::current_palette();
    let bad = assets::color(&palette["errorForeground"]);
    let warn = assets::color(&palette["warningForeground"]);
    let good = assets::color(&palette["successForeground"]);
    let (headline, detail, color) = if p.failed {
        (w.failed, assets::t("common.retry").into(), bad)
    } else if let Some(d) = &p.data {
        upstream_status(d, w, bad, warn, good, &theme)
    } else {
        (
            assets::t("common.loading"),
            String::new(),
            theme.muted_foreground,
        )
    };
    ui.row()
        .w_fill()
        .p(12)
        .gap(10)
        .rounded(12)
        .bg(theme.muted)
        .items_center()
        .children(|ui| {
            ui.row()
                .size(32, 32)
                .rounded(10)
                .bg(theme.surface)
                .border(1, theme.border)
                .center()
                .children(|ui| {
                    icon(
                        ui,
                        if headline == w.synced {
                            "circle-check"
                        } else {
                            "circle-alert"
                        },
                        color,
                        16.,
                    );
                });
            ui.column().w_fill().min_w(0).gap(3).children(|ui| {
                ui.text(headline).text_size(13.).font_semibold().truncate();
                ui.text(&detail)
                    .text_size(12.)
                    .muted()
                    .truncate()
                    .w_fill()
                    .tooltip(&detail);
            });
        });
}

fn upstream_status(
    d: &BranchOverview,
    w: &Words,
    bad: cpui::Color,
    warn: cpui::Color,
    good: cpui::Color,
    theme: &cpui::Theme,
) -> (&'static str, String, cpui::Color) {
    let name = d.upstream.as_deref().unwrap_or("");
    let detail = match d.counts {
        Some((a, b)) => format!("{name}   ·   ↑ {a} {}   ↓ {b} {}", w.lead, w.behind),
        None if !name.is_empty() => format!("{name} · {}", w.unknown),
        None => w.no_upstream.into(),
    };
    if d.conflicts > 0 {
        (w.conflict, format!("{} · {detail}", d.conflicts), bad)
    } else if d.changed > 0 {
        (w.dirty, detail, warn)
    } else {
        match d.counts {
            Some((0, 0)) => (w.synced, detail, good),
            Some((_, 0)) => (w.push, detail, warn),
            Some((0, _)) => (w.pull, detail, warn),
            Some(_) => (w.diverged, detail, warn),
            None => (
                if d.published { w.unknown } else { w.local },
                detail,
                theme.muted_foreground,
            ),
        }
    }
}

fn requests(ui: &mut Ui<'_>, p: &Panel, w: &Words, action: &mut Action) {
    let Some(data) = &p.data else { return };
    let Some(forge) = &data.forge else {
        ui.text(w.no_forge).text_sm().muted().w_fill();
        return;
    };
    let cli = forge.cli();
    let platform = match forge {
        Forge::GitHub(_) => "GitHub",
        Forge::GitLab(_) => "GitLab",
    };
    let request = p
        .request
        .as_ref()
        .and_then(|v| v.as_ref().ok())
        .and_then(Option::as_ref);
    let theme = ui.theme();
    ui.column().w_fill().gap(7).children(|ui| {
        ui.text(w.requests).text_size(13.).font_medium();
        let message = if p.remote.is_some() {
            assets::t("common.loading").into()
        } else if !data.cli_available || matches!(p.request, Some(Err(PullRequestFailure::Missing)))
        {
            format!("{} {cli}", w.install)
        } else {
            match &p.request {
                Some(Ok(Some(r))) => format!("#{} · {} · {}", r.number, w.status(r.merge), r.title),
                Some(Ok(None)) => w.none.into(),
                Some(Err(PullRequestFailure::Timeout)) => w.timeout.into(),
                Some(Err(_)) => format!("{cli} · {}", w.auth),
                None => format!("{platform} · {}", data.branch),
            }
        };
        let error = !data.cli_available
            || matches!(p.request, Some(Err(_)))
            || request.is_some_and(|r| r.merge == MergeState::Conflict);
        let color = if error { theme.warning } else { theme.accent };
        ui.column()
            .w_fill()
            .rounded(10)
            .p(10)
            .gap(7)
            .bg(color.alpha(0.075))
            .children(|ui| {
                request_details(ui, &message, error);
                request_buttons(ui, p, w, error, platform, action);
            });
    });
}

fn request_details(ui: &mut Ui<'_>, message: &str, error: bool) {
    let theme = ui.theme();
    ui.row().w_fill().gap(7).items_center().children(|ui| {
        icon(
            ui,
            if error { "triangle-alert" } else { "git-fork" },
            if error {
                theme.warning
            } else {
                theme.muted_foreground
            },
            14.,
        );
        ui.text(message)
            .text_size(12.)
            .truncate()
            .w_fill()
            .tooltip(message);
    });
}
fn request_buttons(
    ui: &mut Ui<'_>,
    p: &Panel,
    w: &Words,
    error: bool,
    platform: &str,
    action: &mut Action,
) {
    let Some(data) = &p.data else { return };
    let Some(forge) = data.forge.as_ref() else {
        return;
    };
    let request = p
        .request
        .as_ref()
        .and_then(|v| v.as_ref().ok())
        .and_then(Option::as_ref);
    ui.row().w_fill().gap(8).children(|ui| {
        if data.cli_available
            && p.remote.is_none()
            && (p.request.is_none()
                || error
                || p.checked
                    .is_some_and(|at| at.elapsed() > Duration::from_secs(60)))
            && ui.button(w.query).small().outline().clicked()
        {
            *action = Action::Lookup;
        }
        if ui
            .button(format!("{} {platform}", w.open))
            .small()
            .ghost()
            .clicked()
        {
            *action = Action::Browser(forge.page(request.map(|r| r.number)));
        }
    });
}

#[path = "branch_panel/card.rs"]
mod card;
pub(super) use card::show;
