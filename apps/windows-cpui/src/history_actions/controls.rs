use super::*;
use std::rc::Rc;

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
    if user.is_some_and(|item| is_news(item)) {
        return None;
    }
    let end = index.ends.get(&ordinal);
    let fallback = index.fallback(ordinal, caps.running) && !projection.is_preamble(ordinal);
    let closing = caps.after_answer.is_some() && index.closing(ordinal);
    if user.is_none() && end.is_none() && !fallback && !closing {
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
        .pl(inset + crate::conversation_view::ROW_PAD)
        .pr(inset + crate::conversation_view::ROW_PAD)
        // The end of the turn, which takes this line over, stands 6 below the answer.
        .pt(if closing { 10 } else { 4 })
        .gap(6)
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

/// Whether Arco tells of child sessions there. Nobody copies that, or goes on writing it.
fn is_news(item: &Item) -> bool {
    let ItemKind::UserMessage { from, .. } = &item.kind else {
        return false;
    };
    matches!(from, Some(MessageSource::Arco { .. }))
}

fn user_actions(ui: &mut Ui<'_>, index: &Index, item: &Item, caps: &Caps) -> Option<Action> {
    let mut action = None;
    ui.spacer();
    if let Some(ts) = item.ts {
        // Windows resolves the local time zone for each conversion. Keep the
        // result for this visible row, including while its controls fade.
        let clock = ui.local(("user-clock", ts), || Rc::new(crate::tool_log::clock(ts)));
        ui.text(clock.as_str()).text_size(12.).muted();
    }
    if message_button(ui, "copy", assets::t("common.copy"), (20., 12.))
        && let ItemKind::UserMessage { content, .. } = &item.kind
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
    let mut ended = false;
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
            && caps.after_answer.is_none()
            && latest
            && index.settled.last().copied() > projection.last_work();
        ended = show_stop_reason(ui, stop_reason, finished);
        let language = assets::current_language();
        duration = duration_ms.map(|ms| {
            ui.local(("duration", language, ms), || {
                Rc::new(assets::t("item.turnEnd").replace("{duration}", &format_duration(ms)))
            })
        });
        tokens = usage
            .as_ref()
            .filter(|usage| usage.input.is_some() || usage.output.is_some())
            .map(|usage| {
                ui.local(("tokens", language, usage.input, usage.output), || {
                    Rc::new(
                        assets::t("item.turnTokens")
                            .replace("{input}", &format_tokens(usage.input))
                            .replace("{output}", &format_tokens(usage.output)),
                    )
                })
            });
    } else if let Some(name) = &caps.after_answer
        && index.closing(ordinal)
    {
        // The answer is complete. How long the turn took shows here once it is over.
        ended = show_stop_reason(ui, &arco_proto::StopReason::EndTurn, true);
        duration = Some(Rc::new(assets::t("now.run").replace("{name}", name)));
    }
    let first = !show_metadata(ui, ended, duration, tokens) && !ended;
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
        // Its icon stands below the first letter of the answer.
        let inset = if first { -5. } else { 0. };
        let buttons = (copy, fork, opacity, inset);
        action = answer_buttons(ui, index, projection, ordinal, buttons);
    }
    action
}

/// How long the turn took, after its outcome.
fn show_metadata(
    ui: &mut Ui<'_>,
    ended: bool,
    duration: Option<Rc<String>>,
    tokens: Option<Rc<String>>,
) -> bool {
    let Some(meta) = duration.as_ref().or(tokens.as_ref()) else {
        return false;
    };
    let color = ui.theme().muted_foreground;
    if ended {
        ui.text("·").text_size(FOOTER).text_color(color.alpha(0.7));
    }
    let text = ui.text(meta);
    let text = text
        .text_size(FOOTER)
        .tabular_nums(true)
        .text_color(color.alpha(0.9));
    if duration.is_some()
        && let Some(tokens) = tokens
    {
        text.tooltip(tokens);
    }
    true
}

const FOOTER: f32 = 12.;

/// How the turn ended. Returns whether there was anything to say.
fn show_stop_reason(ui: &mut Ui<'_>, stop_reason: &arco_proto::StopReason, finished: bool) -> bool {
    use arco_proto::StopReason;
    let (key, icon, tint, ink) = match stop_reason {
        StopReason::EndTurn if finished => (
            "notify.finished",
            "circle-check",
            "success",
            "secondaryLabel",
        ),
        StopReason::EndTurn => return false,
        StopReason::Cancelled => ("item.stop.cancelled", "ban", WARNING, WARNING),
        StopReason::MaxTokens => ("item.stop.max_tokens", "triangle-alert", WARNING, WARNING),
        StopReason::Refusal => ("item.stop.refusal", "ban", WARNING, WARNING),
        StopReason::Error => (
            "item.stop.error",
            "circle-alert",
            "error",
            "errorForeground",
        ),
    };
    let icon = assets::icon_color_at(ui, icon, false, crate::work_header::token(tint), 14.);
    ui.image(&icon).size(14, 14);
    ui.text(assets::t(key))
        .text_size(FOOTER)
        .text_color(crate::work_header::token(ink));
    true
}

const WARNING: &str = "warningForeground";

fn answer_buttons(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    (copy, fork, opacity, inset): (bool, Option<Option<&str>>, f32, f32),
) -> Option<Action> {
    let mut action = None;
    ui.row()
        .ml(inset)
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
