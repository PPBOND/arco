use super::*;

pub(super) fn toggle(
    ui: &mut Ui<'_>,
    tool: &Tool,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    (running, step): (bool, bool),
    state: &mut Disclosure,
) -> bool {
    let command = tool.call.kind == ToolKind::Execute;
    let expandable = !tool.call.content.is_empty() && !completion_placeholder(&tool.call)
        || tool.call.input.is_some()
        || tool.call.output.is_some()
        || (command && !tool.call.title.is_empty());
    let expanded = expandable.then_some(state.expanded);
    // Resolve the bounded summary and copy action together. Do not flatten
    // a multiline script into a command the shell never actually ran.
    let short = if command && expanded == Some(true) {
        tool.short_command()
    } else {
        None
    };
    let line = match (command, expanded, short) {
        (true, Some(true), Some(text)) => text,
        (true, Some(true), None) => tool.caption(),
        (true, _, _) if step => tool.command_line(),
        _ => "",
    };
    let header = |ui: &mut Ui<'_>| {
        render(
            ui,
            tool,
            projection,
            ordinal,
            (running, step),
            expanded,
            line,
        )
    };
    let response = if expanded == Some(true) {
        ui.row().w_fill().gap(3).items_center().children(|ui| {
            let response = ui.column().w_fill().children(header);
            if let Some(text) = short {
                ui.key("copy-command", |ui| crate::painting::copy_code(ui, text));
            }
            if tool.call.input.is_some() || tool.call.output.is_some() {
                raw_toggle(ui, state);
            }
            response
        })
    } else {
        header(ui)
    };
    if response.clicked() && expandable {
        state.expanded = !state.expanded;
    }
    state.expanded && expandable
}
fn identity(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "file-text",
        ToolKind::Edit => "file-pen",
        ToolKind::Delete => "trash-2",
        ToolKind::Move => "folder-input",
        ToolKind::Search => "search",
        ToolKind::Execute => "terminal",
        ToolKind::Think => "lightbulb",
        ToolKind::Fetch => "globe",
        ToolKind::Agent => "bot",
        ToolKind::Mcp => "plug",
        ToolKind::Other => "wrench",
    }
}
fn render(
    ui: &mut Ui<'_>,
    tool: &Tool,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    (running, step): (bool, bool),
    expanded: Option<bool>,
    line: &str,
) -> cpui::Response {
    let icon = identity(tool.call.kind);
    let failed = tool.call.status == ToolStatus::Failed;
    let command = tool.call.kind == ToolKind::Execute;
    let summary = tool.summary();
    let numbered;
    let caption = if command {
        let label = assets::t("custom.command");
        if let Some(n) = projection.command_number(ordinal) {
            numbered = format!("{label} {n}");
            &numbered
        } else {
            label
        }
    } else {
        tool.caption()
    };
    let exit = if failed {
        crate::tool_terminal::exit_code(&tool.call)
    } else {
        None
    };
    let hint = description(
        tool,
        if command { caption } else { &tool.call.title },
        summary,
        running,
        exit,
    );
    let mut hint = hint;
    if !line.is_empty() && expanded == Some(true) {
        hint.to_mut().push_str(" · ");
        hint.to_mut().push_str(line);
    }
    let header = crate::work_header::Header {
        hint: Some(&hint),
        name: &tool.call.title,
        icon: Some((icon, icon_ink(ui, tool.call.status, running))),
        expanded,
        clock: tool.clock.as_deref(),
    };
    let changed = summary.0 + summary.1 > 0;
    let after = if changed { 86. } else { 0. } + status_room(tool);
    let file = if step { super::words::file(tool) } else { None };
    let response = header.show_step(
        ui,
        !step,
        after,
        |ui, ink| {
            if !line.is_empty() {
                let verb = assets::t(if running { "now.run" } else { "group.ranName" });
                if let Some(verb) = verb.strip_suffix("{name}") {
                    // Reserve the verb before ellipsizing the script. Otherwise
                    // flex layout wraps two CJK glyphs onto separate lines.
                    let verb = verb.trim_end();
                    let font = cpui::Font::ui(ui.theme().text_size(13.));
                    let width = ui.font_system().measure(font, verb).ceil() + 2.;
                    ui.column().w(width).min_w(width).children(|ui| {
                        ui.text(verb).text_size(13.).line_height(20.).truncate();
                    });
                }
                let quiet = ui.theme().muted_foreground;
                ui.text(line)
                    .mono()
                    .text_size(12.5)
                    .line_height(20.)
                    .text_color(if failed {
                        crate::work_header::token("errorForeground")
                    } else {
                        quiet
                    })
                    .truncate();
                return;
            }
            if let Some((name, folder)) = &file {
                caption_label(ui, name, failed, ink);
                if !folder.is_empty() {
                    ui.text(folder).text_size(12.).muted().truncate();
                }
                return;
            }
            let short = tool.caption();
            // An icon says what kind of step it is. Without one the words do.
            let phrase = if running {
                Some(super::words::now(tool))
            } else {
                (!step).then(|| super::words::done(tool)).flatten()
            };
            let shown = phrase
                .as_deref()
                .unwrap_or(if short.is_empty() { caption } else { short });
            caption_label(ui, shown, failed, ink);
        },
        |ui| {
            change_counts(ui, summary);
            if completion_placeholder(&tool.call) {
                ui.text(assets::t("notify.finished"))
                    .text_size(11.5)
                    .muted();
            } else {
                status(ui, tool.call.status, tool.duration.as_deref());
            }
        },
    );
    response
}
/// The icon says how the step went. It only moves beside the composer.
pub(super) fn icon_ink(ui: &Ui<'_>, status: ToolStatus, running: bool) -> cpui::Color {
    match status {
        ToolStatus::Failed => crate::work_header::token("error"),
        ToolStatus::Pending => crate::work_header::token("warningForeground"),
        _ if running => crate::activity::ink(ui),
        _ => ui.theme().muted_foreground,
    }
}
/// The room [`status`] needs at the end of a long row.
pub(super) fn status_room(tool: &Tool) -> f32 {
    match tool.call.status {
        ToolStatus::Completed if tool.duration.is_none() && !completion_placeholder(&tool.call) => {
            0.
        }
        ToolStatus::InProgress => 0.,
        _ => 78.,
    }
}
pub(super) fn caption_label(ui: &mut Ui<'_>, caption: &str, failed: bool, ink: cpui::Color) {
    ui.text(caption)
        .text_size(13.)
        .line_height(20.)
        .text_color(if failed {
            crate::work_header::token("errorForeground")
        } else {
            ink
        })
        .truncate();
}
fn description<'a>(
    tool: &Tool,
    title: &'a str,
    summary: (u64, u64),
    running: bool,
    exit: Option<i32>,
) -> std::borrow::Cow<'a, str> {
    let mut hint = std::borrow::Cow::Borrowed(title);
    if tool.call.kind == ToolKind::Execute && !tool.caption().is_empty() {
        hint.to_mut().push_str(" · ");
        hint.to_mut().push_str(tool.caption());
    }
    if tool.call.status == ToolStatus::Completed {
        hint.to_mut().push_str(" · ");
        hint.to_mut().push_str(assets::t("notify.finished"));
    }
    if let Some(time) = &tool.duration {
        hint.to_mut().push_str(" · ");
        hint.to_mut().push_str(time);
    }
    if running {
        hint.to_mut().push_str(" · ");
        hint.to_mut().push_str(assets::t("status.running"));
    }
    if summary.0 + summary.1 > 0 {
        hint.to_mut()
            .push_str(&format!(" · +{} −{}", summary.0, summary.1));
    }
    match tool.call.status {
        ToolStatus::Pending => {
            hint.to_mut().push_str(" · ");
            hint.to_mut().push_str(assets::t("item.pending"));
        }
        ToolStatus::Cancelled => {
            hint.to_mut().push_str(" · ");
            hint.to_mut().push_str(assets::t("item.stop.cancelled"));
        }
        ToolStatus::Failed => {
            hint.to_mut().push_str(" · ");
            hint.to_mut().push_str(assets::t("item.failed"));
            if let Some(code) = exit {
                hint.to_mut().push_str(" · ");
                hint.to_mut()
                    .push_str(&assets::t("item.exitCode").replace("{code}", &code.to_string()));
            }
        }
        _ => {}
    }
    hint
}
fn change_counts(ui: &mut Ui<'_>, summary: (u64, u64)) {
    if summary.0 + summary.1 > 0 {
        let addition = crate::work_header::token("diffAdditionForeground");
        let deletion = crate::work_header::token("diffDeletionForeground");
        ui.rich_text::<()>(|rich| {
            rich.text(format!("+{}", summary.0)).text_color(addition);
            rich.text(" ");
            rich.text(format!("−{}", summary.1)).text_color(deletion);
        })
        .text_size(12.5)
        .tabular_nums(true);
    }
}
pub(super) fn status(ui: &mut Ui<'_>, status: ToolStatus, duration: Option<&str>) {
    let theme = ui.theme();
    if status == ToolStatus::Completed {
        if let Some(time) = duration {
            ui.text(time).text_size(11.5).tabular_nums(true).muted();
        }
        return;
    }
    let (label, ink) = match status {
        ToolStatus::Pending => (
            assets::t("item.pending"),
            crate::work_header::token("warningForeground"),
        ),
        ToolStatus::Cancelled => (assets::t("item.stop.cancelled"), theme.muted_foreground),
        ToolStatus::Failed => (
            assets::t("item.failed"),
            crate::work_header::token("errorForeground"),
        ),
        _ => return,
    };
    ui.row()
        .items_center()
        .gap(4)
        .px(5)
        .py(1)
        .rounded(5)
        .bg(ink.alpha(0.09))
        .children(|ui| {
            ui.text(label).text_size(11.5).text_color(ink);
        });
}
pub(super) fn details(
    ui: &mut Ui<'_>,
    tool: &mut Tool,
    group: impl std::hash::Hash,
    load: Option<&ToolLoad>,
    options: crate::tool_log::Options<'_>,
    state: &Disclosure,
) -> BodyResult {
    crate::work_header::divider(ui);
    ui.column()
        .w_fill()
        .pl(10)
        .pr(14)
        .pt(8)
        .pb(12)
        .gap(10)
        .children(|ui| {
            if state.raw && (tool.call.input.is_some() || tool.call.output.is_some()) {
                tool.show_raw(ui, &group);
                return BodyResult::default();
            }
            body(ui, tool, &group, load, options, false)
        })
}
fn raw_toggle(ui: &mut Ui<'_>, state: &mut Disclosure) {
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    let label = assets::t("item.raw");
    let ink = if state.raw {
        theme.accent
    } else {
        theme.muted_foreground
    };
    let icon = assets::icon_color_at(ui, "code", false, ink, 14.);
    let clicked = ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(14.)
            .icon_only()
            .tooltip(label)
            .ghost()
            .small()
            .expanded(state.raw)
            .clicked()
    });
    if clicked {
        state.raw = !state.raw;
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
}
