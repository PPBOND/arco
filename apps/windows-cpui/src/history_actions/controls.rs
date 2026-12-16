use super::*;

#[cfg(test)]
pub(crate) fn row(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
) -> Option<Action> {
    message_row(ui, index, projection, ordinal, caps, inset, false)
}

pub(crate) fn row_with_message(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
    body: &cpui::Response,
) -> Option<Action> {
    message_row(ui, index, projection, ordinal, caps, inset, body.hovered())
}

pub(super) fn message_button(
    ui: &mut Ui<'_>,
    name: &str,
    label: &str,
    (target, icon_size): (f32, f32),
) -> bool {
    let icon = assets::icon_color_at(ui, name, false, ui.theme().muted_foreground, icon_size);
    let mut theme = ui.theme();
    theme.control_height_sm = target;
    // A ghost button lights with `muted`, which is the page color itself in a light theme; the
    // original's ghost buttons light with `accent`.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(icon_size)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    })
}

pub(crate) fn message_row(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
    body_hovered: bool,
) -> Option<Action> {
    let mut action = None;
    let user = index.users.get(&ordinal);
    let end = index.ends.get(&ordinal);
    let fallback = index.fallback(ordinal, caps.running) && !projection.is_preamble(ordinal);
    if user.is_none() && end.is_none() && !fallback {
        return None;
    }
    // The original fades the user strip in over 120 ms while the message is hovered; hovering
    // or focusing the strip itself shows it at once.
    let opacity = if user.is_some() {
        let on = body_hovered || ui.input().touch;
        crate::fade::toward(ui, ("message-actions", ordinal), on)
    } else {
        1.
    };
    ui.row()
        .w_fill()
        // The message text starts at inset + 20 and ends at inset + 24, as each row's padding.
        .pl(inset + 20.)
        .pr(inset + 24.)
        .pt(if user.is_some() { 4. } else { 2. })
        .gap(if user.is_some() { 6. } else { 8. })
        .items_center()
        .opacity(opacity)
        .hover(|style| style.opacity(1.))
        .focus_within(|style| style.opacity(1.))
        .children(|ui| {
            if let Some(item) = user {
                action = user_actions(ui, index, item, caps);
            } else {
                action = answer_actions(ui, index, projection, ordinal, caps, end);
            }
        });
    action
}

fn user_actions(ui: &mut Ui<'_>, index: &Index, item: &Item, caps: &Caps) -> Option<Action> {
    let mut action = None;
    ui.spacer();
    if let Some(ts) = item.ts {
        ui.text(crate::tool_log::clock(ts)).text_size(12.).muted();
    }
    if message_button(ui, "copy", assets::t("common.copy"), (20., 12.))
        && let ItemKind::UserMessage { content } = &item.kind
    {
        ui.copy_text(
            content
                .iter()
                .filter_map(|part| {
                    if let ContentBlock::Text { text } = part {
                        Some(crate::user_message::copy_text(text))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    if caps.idle
        && caps.edit.rewind_files
        && message_button(ui, "undo-2", assets::t("history.rewindFiles"), (20., 12.))
    {
        action = Some(Action::Rewind(item.clone()));
    }
    if caps.idle
        && caps.edit.rollback_conversation
        && index.editable(item, caps.has_more)
        && message_button(ui, "pencil", assets::t("history.rollback"), (20., 12.))
    {
        action = Some(Action::Edit(item.clone()));
    }
    action
}
fn answer_actions(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    end: Option<&Item>,
) -> Option<Action> {
    let mut action = None;
    let latest = index
        .ends
        .last_key_value()
        .is_some_and(|(n, _)| *n == ordinal);
    let copy = index.has_answer(ordinal, projection);
    let mut duration = None;
    let mut tokens = None;
    if let Some(end) = end
        && let ItemKind::TurnEnd {
            stop_reason,
            duration_ms,
            usage,
        } = &end.kind
    {
        let finished = copy
            && !caps.running
            && latest
            && index.settled.last().copied() > projection.last_work();
        show_stop_reason(ui, stop_reason, finished);
        duration = duration_ms
            .map(|ms| assets::t("item.turnEnd").replace("{duration}", &format_duration(ms)));
        tokens = usage
            .as_ref()
            .filter(|usage| usage.input.is_some() || usage.output.is_some())
            .map(|usage| {
                assets::t("item.turnTokens")
                    .replace("{input}", &format_tokens(usage.input))
                    .replace("{output}", &format_tokens(usage.output))
            });
    }
    let fork = end.filter(|_| caps.idle).and_then(|end| {
        let turn = end.turn_id.as_deref().filter(|_| caps.fork.at_turn);
        let whole = caps.fork.whole && latest;
        (turn.is_some() || whole).then_some(turn)
    });
    if copy || fork.is_some() {
        let opacity = if ui.input().touch {
            1.
        } else if end.is_some() && latest {
            0.75
        } else {
            0.6
        };
        action = answer_buttons(ui, index, projection, ordinal, copy, fork, opacity);
    }
    show_metadata(ui, duration, tokens);
    action
}

fn show_metadata(ui: &mut Ui<'_>, duration: Option<String>, tokens: Option<String>) {
    if let Some(meta) = duration.as_ref().or(tokens.as_ref()) {
        let color = ui.theme().muted_foreground.alpha(0.75);
        let text = ui.text(meta).text_size(11.).text_color(color);
        if duration.is_some()
            && let Some(tokens) = tokens
        {
            text.tooltip(tokens);
        }
    }
}
fn show_stop_reason(ui: &mut Ui<'_>, stop_reason: &arco_proto::StopReason, finished: bool) {
    let stop = match stop_reason {
        arco_proto::StopReason::EndTurn if finished => Some("notify.finished"),
        arco_proto::StopReason::EndTurn => None,
        arco_proto::StopReason::Cancelled => Some("item.stop.cancelled"),
        arco_proto::StopReason::MaxTokens => Some("item.stop.max_tokens"),
        arco_proto::StopReason::Refusal => Some("item.stop.refusal"),
        arco_proto::StopReason::Error => Some("item.stop.error"),
    };
    if let Some(stop) = stop {
        ui.text(assets::t(stop))
            .text_size(11.)
            .font_medium()
            .text_color(crate::work_header::token(
                if *stop_reason == arco_proto::StopReason::Error {
                    "errorForeground"
                } else if *stop_reason == arco_proto::StopReason::EndTurn {
                    "secondaryLabel"
                } else {
                    "warningForeground"
                },
            ));
    }
}

fn answer_buttons(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    copy: bool,
    fork: Option<Option<&str>>,
    opacity: f32,
) -> Option<Action> {
    let mut action = None;
    ui.row()
        .gap(2)
        .items_center()
        .opacity(opacity)
        .hover(|style| style.opacity(1.))
        .focus_within(|style| style.opacity(1.))
        .children(|ui| {
            if copy && message_button(ui, "copy", assets::t("item.copyAnswer"), (24., 14.)) {
                ui.copy_text(index.answer(ordinal, projection));
            }
            if let Some(turn) = fork
                && message_button(ui, "git-fork", assets::t("item.forkFromHere"), (24., 14.))
            {
                action = Some(Action::Fork(turn.map(str::to_owned)));
            }
        });
    action
}
