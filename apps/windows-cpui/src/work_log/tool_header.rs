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
        command,
        |ui| {
            caption_label(ui, caption, failed);
        },
        |ui| {
            change_counts(ui, summary);
            status(ui, tool.call.status, command, running, exit);
        },
    );
    (response, kind)
}
fn caption_label(ui: &mut Ui<'_>, caption: &str, failed: bool) {
    let ink = ui.theme().foreground.mix(ui.theme().background, 0.16);
    ui.text(caption)
        .text_size(14.)
        .line_height(21.)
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
fn status(ui: &mut Ui<'_>, status: ToolStatus, command: bool, running: bool, exit: Option<i32>) {
    match status {
        ToolStatus::Completed if command => {
            let scale = ui.theme().text_scale;
            let color = crate::work_header::token("successForeground");
            let check = assets::icon_color_at(ui, "check", false, color, 14. * scale);
            ui.image(&check).size(14. * scale, 14. * scale);
            ui.text(assets::t("notify.finished")).text_size(12.).muted();
        }
        ToolStatus::InProgress if running && command => {
            ui.text(assets::t("status.running")).text_size(12.).muted();
        }
        ToolStatus::Pending => {
            ui.text(assets::t("item.pending"))
                .text_size(12.)
                .text_color(crate::work_header::token("warningForeground"));
        }
        ToolStatus::Cancelled => {
            ui.text(assets::t("item.stop.cancelled"))
                .text_size(12.)
                .muted();
        }
        ToolStatus::Failed => {
            if let Some(code) = exit {
                ui.text(assets::t("item.exitCode").replace("{code}", &code.to_string()))
                    .text_size(12.)
                    .text_color(crate::work_header::token("errorForeground"));
            }
            let scale = ui.theme().text_scale;
            let icon = assets::icon_color_at(
                ui,
                "x",
                false,
                crate::work_header::token("error"),
                12. * scale,
            );
            ui.image(&icon)
                .size(12. * scale, 12. * scale)
                .aria_label(assets::t("item.failed"));
        }
        _ => {}
    }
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
