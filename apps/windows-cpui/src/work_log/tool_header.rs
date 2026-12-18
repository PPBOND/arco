use super::*;

pub(super) fn toggle(
    ui: &mut Ui<'_>,
    tool: &Tool,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    running: bool,
    state: &mut Disclosure,
) -> Option<(&'static str, bool)> {
    let command = tool.call.kind == ToolKind::Execute;
    let expandable = !tool.call.content.is_empty()
        || tool.call.input.is_some()
        || tool.call.output.is_some()
        || (command && !tool.call.title.is_empty());
    let (response, kind) = render(
        ui,
        tool,
        projection,
        ordinal,
        running,
        expandable.then_some(state.expanded),
    );
    if response.clicked() && expandable {
        state.expanded = !state.expanded;
    }
    (state.expanded && expandable).then_some((kind, command))
}
fn identity(kind: ToolKind) -> (&'static str, &'static str) {
    match kind {
        ToolKind::Read => ("file-text", "read"),
        ToolKind::Edit => ("file-pen", "edit"),
        ToolKind::Delete => ("trash-2", "delete"),
        ToolKind::Move => ("folder-input", "move"),
        ToolKind::Search => ("search", "search"),
        ToolKind::Execute => ("terminal", "execute"),
        ToolKind::Think => ("lightbulb", "think"),
        ToolKind::Fetch => ("globe", "fetch"),
        ToolKind::Agent => ("bot", "agent"),
        ToolKind::Mcp => ("plug", "mcp"),
        ToolKind::Other => ("wrench", "other"),
    }
}
fn render(
    ui: &mut Ui<'_>,
    tool: &Tool,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    running: bool,
    expanded: Option<bool>,
) -> (cpui::Response, &'static str) {
    let (icon, kind) = identity(tool.call.kind);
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
    let exit = if failed { exit_code(tool) } else { None };
    let hint = description(
        tool,
        if command { caption } else { &tool.call.title },
        summary,
        running,
        exit,
    );
    let response = crate::work_header::Header {
        hint: Some(&hint),
        name: &tool.call.title,
        shown: caption,
        icon,
        spinning: running,
        icon_color: crate::work_header::token(if failed { "error" } else { "iconMuted" }),
        expanded,
        clock: tool.clock.as_deref(),
    }
    .tool(
        ui,
        |ui| {
            let short = tool.caption();
            if command && !short.is_empty() {
                command_label(ui, short, tool.call.status, running);
            } else {
                caption_label(ui, caption, failed);
            }
        },
        |ui| {
            change_counts(ui, summary);
            status(ui, tool.call.status, tool.duration.as_deref());
        },
    );
    (response, kind)
}
fn command_label(ui: &mut Ui<'_>, short: &str, status: ToolStatus, running: bool) {
    let theme = ui.theme();
    let label = match (assets::current_language(), status) {
        ("zh", ToolStatus::Completed | ToolStatus::Failed) => "运行了",
        ("zh-Hant", ToolStatus::Completed | ToolStatus::Failed) => "執行了",
        ("en", ToolStatus::Completed | ToolStatus::Failed) => "Ran",
        _ if running => assets::t("status.running"),
        _ => assets::t("custom.command"),
    };
    ui.row().w_fill().items_center().gap(7).children(|ui| {
        ui.text(label)
            .text_size(13.)
            .text_color(theme.foreground.mix(theme.muted_foreground, 0.12));
        ui.text(short)
            .mono()
            .text_size(12.5)
            .text_color(theme.muted_foreground.mix(theme.foreground, 0.16))
            .w_fill()
            .truncate();
    });
}

fn caption_label(ui: &mut Ui<'_>, caption: &str, failed: bool) {
    let ink = ui.theme().foreground.mix(ui.theme().background, 0.16);
    ui.text(caption)
        .text_size(13.)
        .line_height(20.)
        .text_color(if failed {
            crate::work_header::token("errorForeground")
        } else {
            ink
        })
        .w_fill()
        .truncate();
}
fn exit_code(tool: &Tool) -> Option<i32> {
    tool.call.content.iter().find_map(|c| {
        if let ToolContent::Terminal { exit_code, .. } = c {
            *exit_code
        } else {
            None
        }
    })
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
        .text_size(12.)
        .font(cpui::FontKind::Mono)
        .tabular_nums(true);
    }
}
fn status(ui: &mut Ui<'_>, status: ToolStatus, duration: Option<&str>) {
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
    (state, kind, command): (&mut Disclosure, &str, bool),
) -> BodyResult {
    ui.column()
        .w_fill()
        .pl(if command { 0 } else { 28 })
        .pt(4)
        .pb(6)
        .gap(8)
        .children(|ui| {
            command_preview(ui, tool, command);
            let result = body(ui, tool, group, load, options, state.raw);
            raw_toggle(ui, tool, kind, state);
            result
        })
}
fn command_preview(ui: &mut Ui<'_>, tool: &Tool, command: bool) {
    // Some providers send only a title and output. Keep the script available
    // on demand even when they omit the terminal command field.
    if command && !tool.call.title.is_empty() && !tool.call.content.iter().any(|part|
                        matches!(part, ToolContent::Terminal {command: Some(text), ..} if !text.is_empty())) {
                        ui.text(&tool.call.title).mono().text_size(13.).line_height(21.).w_fill().selectable();
                    }
}
fn raw_toggle(ui: &mut Ui<'_>, tool: &Tool, kind: &str, state: &mut Disclosure) {
    if (tool.call.input.is_some() || tool.call.output.is_some())
        && ui
            .button(format!(
                "{} ({})",
                assets::t("item.raw"),
                tool.call.name.as_deref().unwrap_or(kind)
            ))
            .ghost()
            .small()
            .expanded(state.raw)
            .clicked()
    {
        state.raw = !state.raw;
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
}
