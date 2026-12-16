//! Local desktop branch popover. Work starts on open, never on idle frames.
use crate::{Conversation, assets};
use arco_core::workspace::branch_card::{self, Forge, Merge, Overview, Request, RequestError};
use cpui::{Color, Response, Ui};
use std::{
    future::Future,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Handle, sync::oneshot, task::JoinHandle};

#[path = "branch_words.rs"]
mod words;
use words::Words;

struct Job<T> {
    rx: oneshot::Receiver<T>,
    handle: JoinHandle<()>,
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.handle.abort();
    }
}
impl<T: Send + 'static> Job<T> {
    fn start(
        runtime: &Handle,
        ui: &Ui<'_>,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Self {
        let (tx, rx) = oneshot::channel();
        let wake = ui.waker();
        let handle = runtime.spawn(async move {
            let result = future.await;
            if tx.send(result).is_ok() {
                wake.wake();
            }
        });
        Self { rx, handle }
    }
    fn take(slot: &mut Option<Self>, failed: T) -> Option<T> {
        let value = match slot.as_mut()?.rx.try_recv() {
            Ok(result) => result,
            Err(oneshot::error::TryRecvError::Closed) => failed,
            Err(oneshot::error::TryRecvError::Empty) => return None,
        };
        *slot = None;
        Some(value)
    }
}

type Lookup = Result<Option<Request>, RequestError>;
type Choices = Vec<(String, String)>;
#[derive(Default)]
pub(crate) struct Panel {
    cwd: String,
    owner: String,
    branch: String,
    open: bool,
    drawn: bool,
    list: bool,
    local: Option<Job<Option<Overview>>>,
    data: Option<Overview>,
    updated: Option<Instant>,
    failed: bool,
    outgoing: bool,
    names: Option<Choices>,
    listing: Option<Job<Option<Choices>>>,
    remote: Option<Job<Lookup>>,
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
    Outgoing(branch_card::Range),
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
            data: Some(Overview {
                branch: "main".into(),
                changed: if dark { 3 } else { 0 },
                conflicts: if dark { 1 } else { 0 },
                upstream: Some("origin/main".into()),
                published: true,
                counts: Some(if dark { (2, 1) } else { (0, 0) }),
                fetched: None,
                forge: Some(if dark {
                    Forge::GitHub("org/app".into())
                } else {
                    Forge::GitLab("org/app".into())
                }),
                cli_available: dark,
                outgoing: None,
            }),
            request: dark.then(|| {
                Ok(Some(Request {
                    number: 126,
                    title: "Review branch changes".into(),
                    merge: Merge::Conflict,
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
    fn refresh(&mut self, ui: &Ui<'_>, runtime: Option<&Handle>) {
        if self.local.is_some() {
            return;
        }
        let Some(runtime) = runtime else {
            self.failed = true;
            return;
        };
        let cwd = self.cwd.clone();
        self.failed = false;
        self.local = Some(Job::start(runtime, ui, async move {
            branch_card::overview(Path::new(&cwd)).await.ok()
        }));
    }
    fn query(&mut self, ui: &Ui<'_>, runtime: Option<&Handle>) {
        if self.remote.is_some() {
            return;
        }
        let Some(data) = &self.data else { return };
        if !data.cli_available {
            return;
        }
        let (Some(forge), Some(runtime)) = (data.forge.clone(), runtime) else {
            return;
        };
        let branch = data.branch.clone();
        self.remote = Some(Job::start(runtime, ui, async move {
            forge.lookup(&branch).await
        }));
    }
    fn poll(&mut self) {
        if let Some(result) = Job::take(&mut self.local, None) {
            self.failed = result.is_none();
            if self.failed {
                self.data = None;
                self.updated = None;
                self.remote = None;
                self.request = None;
                self.refresh_remote = false;
            }
            if let Some(data) = result {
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
        if let Some(result) = Job::take(&mut self.remote, Err(RequestError::Failed)) {
            self.request = Some(result);
            self.checked = Some(Instant::now());
        }
        if let Some(names) = Job::take(&mut self.listing, None) {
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
fn closing_aborts_pending_read_list_and_remote_and_drops_their_receivers() {
    fn blocked<T: Send + 'static>(runtime: &Handle) -> (Job<T>, tokio::task::AbortHandle) {
        let (mut tx, rx) = oneshot::channel::<T>();
        let handle = runtime.spawn(async move {
            tx.closed().await;
        });
        let probe = handle.abort_handle();
        (Job { rx, handle }, probe)
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (local, a) = blocked(rt.handle());
    let (listing, b) = blocked(rt.handle());
    let (remote, c) = blocked(rt.handle());
    let mut panel = Panel {
        open: true,
        list: true,
        local: Some(local),
        listing: Some(listing),
        remote: Some(remote),
        ..Default::default()
    };
    panel.end_frame();
    rt.block_on(async {
        tokio::task::yield_now().await;
    });
    assert!(panel.idle() && a.is_finished() && b.is_finished() && c.is_finished());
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
            .and_then(|o| o.outgoing)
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
    d: &arco_core::workspace::branch_card::Overview,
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
        } else if !data.cli_available || matches!(p.request, Some(Err(RequestError::Missing))) {
            format!("{} {cli}", w.install)
        } else {
            match &p.request {
                Some(Ok(Some(r))) => format!("#{} · {} · {}", r.number, w.status(r.merge), r.title),
                Some(Ok(None)) => w.none.into(),
                Some(Err(RequestError::Timeout)) => w.timeout.into(),
                Some(Err(_)) => format!("{cli} · {}", w.auth),
                None => format!("{platform} · {}", data.branch),
            }
        };
        let error = !data.cli_available
            || matches!(p.request, Some(Err(_)))
            || request.is_some_and(|r| r.merge == Merge::Conflict);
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
