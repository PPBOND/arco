use super::*;

pub(crate) fn show(
    app: &mut Conversation,
    ui: &mut Ui<'_>,
    trigger: &Response,
    cwd: &str,
    branch: &str,
) {
    let slot = &mut app.product.worktrees.project_picker.branch_panel;
    if !trigger.clicked() && slot.as_ref().is_none_or(|p| !p.open) {
        return;
    }
    let mut p = slot.take().unwrap_or_default();
    if p.owner != app.selected || p.cwd != cwd || p.branch != branch {
        *p = Panel {
            owner: app.selected.clone(),
            cwd: cwd.into(),
            branch: branch.into(),
            ..Default::default()
        };
    }
    let runtime = app.core_runtime.as_ref();
    if trigger.clicked() {
        toggle(&mut p, ui, runtime);
    }
    if !p.open {
        p.close();
        *slot = Some(p);
        return;
    }
    p.drawn = true;
    let waiting = p.local.is_some();
    p.poll();
    let refresh_branch =
        waiting && p.local.is_none() && p.data.as_ref().is_some_and(|d| d.branch != branch);
    if p.local.is_none() && std::mem::take(&mut p.refresh_remote) {
        p.query(ui, runtime);
    }
    let (mut open, action) = popover(ui, trigger, &p, branch, &app.product.prefs);
    if !handle_action(ui, &mut p, runtime, cwd, &action) {
        open = false;
    }
    if !open {
        p.close();
    }
    *slot = Some(p);
    if refresh_branch {
        app.request_worktrees(cwd);
    }
    match action {
        Action::Changes => app.show_workspace("changes"),
        Action::History => app.show_workspace("history"),
        Action::Commit(id) => {
            app.show_workspace("history");
            app.open_commit(id);
        }
        Action::Browser(url) => app.open_link(&url),
        _ => {}
    }
}

fn toggle(p: &mut Panel, ui: &mut Ui<'_>, runtime: Option<&Handle>) {
    p.open = !p.open;
    if p.checked
        .is_some_and(|at| at.elapsed() >= Duration::from_secs(60))
    {
        p.request = None;
        p.checked = None;
    }
    if p.open
        && p.updated
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(4))
    {
        p.refresh(ui, runtime);
    }
}

fn popover(
    ui: &mut Ui<'_>,
    trigger: &Response,
    p: &Panel,
    branch: &str,
    prefs: &serde_json::Value,
) -> (bool, Action) {
    let w = words::get(assets::language(prefs));
    let mut open = true;
    let (width, height) = ui.window_size();
    let mut action = Action::None;
    ui.popover(trigger)
        .open(&mut open)
        .side(cpui::Side::Top)
        .align(cpui::Align::Start)
        .compact()
        .w((width - 24.).clamp(1., 436.))
        .dialog(assets::t("changes.gitTitle"))
        .children(|ui| {
            ui.column().w_fill().p(14).gap(12).children(|ui| {
                let current = p.data.as_ref().map_or(branch, |d| d.branch.as_str());
                header(ui, p, w, current, width, &mut action);
                if p.list {
                    branches(ui, p, w, height, &mut action);
                    return;
                }
                fetched_label(ui, p, w, prefs);
                steps(ui, p, w, &mut action);
                summary(ui, p, w);
                if height >= 430. || p.data.as_ref().is_some_and(|d| d.forge.is_some()) {
                    requests(ui, p, w, &mut action);
                }
                footer(ui, &mut action);
            });
        });
    (open, action)
}

fn header(ui: &mut Ui<'_>, p: &Panel, w: &Words, current: &str, width: f32, action: &mut Action) {
    ui.row().w_fill().items_center().gap(6).children(|ui| {
        let label = if p.list {
            assets::t("git.back")
        } else {
            current
        };
        ui.row().w_fill().min_w(0).children(|ui| {
            let r = branch_button(ui, p, w, label, width);
            ui.tooltip(&r, w.branches);
            if r.clicked() {
                *action = Action::Branches;
            }
        });
        if p.local.is_some() || p.listing.is_some() {
            ui.row().w(28).h(28).center().children(|ui| {
                crate::activity::loading(ui, 14.);
            });
        } else if !p.list && assets::button(ui, "refresh-cw", assets::t("changes.refresh")) {
            *action = Action::Refresh;
        }
        if assets::button(ui, "external-link", assets::t("changes.gitTitle")) {
            *action = Action::Changes;
        }
    });
}

fn branch_button(ui: &mut Ui<'_>, p: &Panel, w: &Words, label: &str, width: f32) -> Response {
    ui.action_row(if p.list { label } else { w.branches }, None, |ui, r| {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(28)
            .items_center()
            .px(4)
            .rounded(6)
            .gap(6)
            .bg(theme.muted.alpha(if r.hovered() { 1. } else { 0. }))
            .children(|ui| {
                icon(
                    ui,
                    if p.list { "arrow-left" } else { "git-branch" },
                    theme.muted_foreground,
                    15.,
                );
                ui.row()
                    .max_w((width - 195.).clamp(60., 210.))
                    .children(|ui| {
                        ui.text(label).text_size(14.).font_semibold().truncate();
                    });
                if !p.list {
                    icon(ui, "chevron-down", theme.muted_foreground, 12.);
                }
            });
    })
}
fn branches(ui: &mut Ui<'_>, p: &Panel, w: &Words, height: f32, action: &mut Action) {
    ui.text(if p.outgoing { w.ahead } else { w.branches })
        .text_sm()
        .muted();
    if let Some(names) = &p.names {
        if names.is_empty() {
            ui.text(assets::t("worktree.noBranches")).text_sm().muted();
        }
        ui.list(names.len())
            .row_height(30)
            .w(cpui::Sizing::FILL)
            .h((names.len() as f32 * 30.).min((height - 214.).clamp(60., 280.)))
            .show(|ui, i| {
                let (name, target) = &names[i];
                if ui.menu_item(name).clicked() {
                    *action = Action::Commit(target.clone());
                }
            });
        if p.outgoing
            && p.data
                .as_ref()
                .and_then(|d| d.counts)
                .is_some_and(|(a, _)| a > names.len())
            && ui.menu_item(assets::t("git.history")).clicked()
        {
            *action = Action::History;
        }
    } else if p.listing.is_none() {
        ui.text(w.failed).text_sm().muted();
    }
}
fn fetched_label(ui: &mut Ui<'_>, p: &Panel, w: &Words, prefs: &serde_json::Value) {
    let fetched = p.data.as_ref().and_then(|d| d.fetched).map(|time| {
        let millis =
            |t: SystemTime| t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        format!(
            "{} · {}",
            w.fetch,
            crate::child::relative_time(millis(time), crate::wall_time::now_ms(), prefs)
        )
    });
    ui.text(
        fetched
            .as_deref()
            .unwrap_or(if p.data.is_some() { w.never } else { "—" }),
    )
    .text_size(12.)
    .muted();
}
fn footer(ui: &mut Ui<'_>, action: &mut Action) {
    ui.separator();
    ui.row().w_fill().gap(6).children(|ui| {
        for (glyph, key, choice) in [
            ("git-diff", "changes.title", Action::Changes),
            ("history", "git.history", Action::History),
        ] {
            ui.row().w_fill().children(|ui| {
                let image =
                    assets::icon_color_at(ui, glyph, false, ui.theme().muted_foreground, 15.);
                if ui.menu_item(assets::t(key)).icon(&image).clicked() {
                    *action = choice;
                }
            });
        }
    });
}
fn handle_action(
    ui: &mut Ui<'_>,
    p: &mut Panel,
    runtime: Option<&Handle>,
    cwd: &str,
    action: &Action,
) -> bool {
    match action {
        Action::Refresh => {
            p.refresh(ui, runtime);
            p.refresh_remote = p.request.is_some() && p.remote.is_none();
        }
        Action::Branches => toggle_branches(ui, p, runtime, cwd),
        Action::Outgoing(range) => {
            let range = *range;
            p.list = true;
            p.outgoing = true;
            p.names = None;
            if let Some(runtime) = runtime {
                let path = cwd.to_owned();
                p.listing = Some(Job::start(runtime, ui, async move {
                    range.commits(Path::new(&path)).await.ok()
                }));
            }
        }
        Action::Lookup => p.query(ui, runtime),
        Action::None => {}
        _ => return false,
    }
    true
}
fn toggle_branches(ui: &mut Ui<'_>, p: &mut Panel, runtime: Option<&Handle>, cwd: &str) {
    p.list = !p.list;
    if !p.list {
        p.listing = None;
        p.names = None;
        p.outgoing = false;
    }
    if p.list
        && p.names.is_none()
        && p.listing.is_none()
        && let Some(runtime) = runtime
    {
        let path = cwd.to_owned();
        p.listing = Some(Job::start(runtime, ui, async move {
            branch_card::branches(Path::new(&path))
                .await
                .ok()
                .map(|names| {
                    names
                        .into_iter()
                        .map(|name| {
                            let target = format!("refs/heads/{name}");
                            (name, target)
                        })
                        .collect()
                })
        }));
    }
}
