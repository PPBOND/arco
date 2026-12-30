use super::{Question, RequestResolution, Ui, assets, question_answers};
use crate::application::AnswerDraft;
use arco_proto::InteractionRequest;

pub(super) fn card(
    ui: &mut Ui<'_>,
    request: &InteractionRequest,
    agent: Option<&str>,
    questions: &[Question],
    draft: &mut AnswerDraft,
    disabled: bool,
) -> Option<RequestResolution> {
    let zh = assets::current_language().starts_with("zh");
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let theme = super::composer_style::action_theme(ui.theme(), true);
    draft.page = draft.page.min(questions.len().saturating_sub(1));
    let current = questions.get(draft.page);
    let suggested = request
        .request_id
        .starts_with(arco_agent_api::SUGGESTED_REPLY);
    let mut result = None;
    let mut enter = false;
    let previous_input = draft.free_input.take();
    ui.column()
        .w_fill()
        .px(14)
        .pt(8)
        .pb(10)
        .gap(7)
        .rounded(14)
        .bg(theme.surface)
        .border(1, theme.border_strong)
        .disabled(disabled)
        .children(|ui| {
            let compact = ui.window_size().0 < 480. * theme.text_scale
                || ui.available_width() < 480. * theme.text_scale;
            let inline = current.filter(|q| {
                suggested
                    && !compact
                    && q.text.chars().nth(28).is_none()
                    && !q.text.contains(['\r', '\n'])
            });
            let topic = current
                .and_then(|q| q.header.as_deref())
                .filter(|h| !h.is_empty());
            let caption = topic.unwrap_or_else(|| {
                assets::t(if suggested {
                    "request.suggested"
                } else {
                    "request.waiting"
                })
            });
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                let mark = if let Some(id) = agent {
                    assets::icon_color_at(ui, id, true, theme.foreground, 16.)
                } else {
                    assets::icon_color_at(ui, "message-square-text", false, theme.accent, 16.)
                };
                ui.image(&mark).size(16, 16);
                if let Some(q) = inline {
                    ui.text(&q.text)
                        .w_fill()
                        .font_semibold()
                        .text_size(15.)
                        .selectable();
                    ui.row()
                        .px(8)
                        .py(3)
                        .rounded(7)
                        .bg(theme.muted)
                        .children(|ui| {
                            ui.text(caption).text_size(11.).muted();
                        });
                } else {
                    ui.text(caption)
                        .muted()
                        .font_medium()
                        .text_size(12.)
                        .w_fill()
                        .truncate()
                        .tooltip(caption);
                }
                if let Some(q) = current {
                    if q.optional {
                        ui.text(tr("可选", "Optional")).text_size(12.).muted();
                        if !q.multi_select
                            && draft.selected.get(&q.id).is_some_and(|v| !v.is_empty())
                            && ui
                                .button(tr("清除选择", "Clear choice"))
                                .small()
                                .ghost()
                                .clicked()
                        {
                            draft.selected.remove(&q.id);
                            draft.free.remove(&q.id);
                        }
                    }
                    if q.multi_select {
                        ui.text(tr("可多选", "Multiple")).text_size(12.).muted();
                    }
                }
                if questions.len() > 1 {
                    ui.text(format_args!("{} / {}", draft.page + 1, questions.len()))
                        .text_size(12.)
                        .tabular_nums(true)
                        .muted();
                }
                let label = assets::t("common.cancel");
                let x = assets::icon_color_at(ui, "x", false, theme.muted_foreground, 14.);
                if ui
                    .button(label)
                    .ghost()
                    .small()
                    .icon(&x)
                    .icon_size(14.)
                    .icon_only()
                    .tooltip(label)
                    .clicked()
                {
                    result = Some(RequestResolution::Cancelled);
                }
            });
            ui.key(("question", draft.page), |ui| {
                ui.scroll().max_h(238).w_fill().gap(9).children(|ui| {
                    if let Some(error) = draft.error.as_deref() {
                        ui.text(error)
                            .w_fill()
                            .text_sm()
                            .text_color(theme.danger)
                            .selectable();
                    }
                    if let Some(q) = current
                        && !matches!(
                            request.title.as_str(),
                            "" | "Claude needs an answer"
                                | "Codex has a question"
                                | "Agent question"
                        )
                        && request.title != q.text
                        && Some(&request.title) != q.header.as_ref()
                    {
                        ui.text(&request.title)
                            .w_fill()
                            .text_sm()
                            .muted()
                            .selectable();
                    }
                    if let Some(text) = request.detail.as_deref().filter(|s| !s.is_empty()) {
                        ui.text(text).w_fill().text_sm().muted().selectable();
                    }
                    if let Some(q) = current {
                        if inline.is_none() {
                            ui.text(&q.text)
                                .w_fill()
                                .font_semibold()
                                .text_size(15.)
                                .selectable();
                        }
                        let mut controls = theme;
                        controls.border_strong = theme.surface.mix(theme.foreground, 0.46);
                        ui.with_theme(controls, |ui| choices(ui, q, draft, disabled));
                    } else {
                        ui.text(&request.title).w_fill().selectable();
                    }
                });
                if let Some(q) = current.filter(|q| {
                    q.allow_free_text
                        && (q.multi_select
                            || q.choices.is_empty()
                            || (draft.free.contains_key(&q.id)
                                && draft.selected.get(&q.id).is_none_or(Vec::is_empty)))
                }) {
                    let name = if q.multi_select && !q.choices.is_empty() {
                        tr("补充或自行回答", "Add a note or write your answer")
                    } else if !q.choices.is_empty() {
                        tr("或自行回答", "Or write your own answer")
                    } else {
                        assets::t("request.otherPlaceholder")
                    };
                    // Consume Enter before the multiline editor inserts a newline. A
                    // choice, another card or the main composer keeps its own keys.
                    enter = !disabled
                        && !ui.has_overlay()
                        && !ui.input().shift
                        && ui.input().preedit.is_empty()
                        && previous_input.as_ref().is_some_and(|(page, input)| {
                            *page == draft.page && ui.is_focused(input)
                        })
                        && ui.take_key(cpui::Key::Enter);
                    let input = match draft.free.get_mut(&q.id) {
                        Some(input) => input,
                        None => draft.free.entry(q.id.clone()).or_default(),
                    };
                    let mut field = theme;
                    field.ring = theme.foreground.alpha(0.14);
                    let response = ui.with_theme(field, |ui| {
                        ui.text_input(input)
                            .w_fill()
                            .multiline(1)
                            .max_rows(3)
                            .placeholder(name)
                            .aria_label(name)
                            .response()
                    });
                    if std::mem::take(&mut draft.focus_free) && !disabled {
                        ui.focus(&response);
                    }
                    draft.free_input = Some((draft.page, response));
                }
            });
            ui.row()
                .w_fill()
                .pl(8)
                .items_center()
                .gap(6)
                .children(|ui| {
                    if let Some(q) = current
                        .filter(|q| q.allow_free_text && !q.multi_select && !q.choices.is_empty())
                    {
                        ui.with_theme(theme, |ui| own_answer(ui, q, draft, disabled));
                    }
                    ui.spacer();
                    if draft.page > 0 {
                        let name = tr("上一题", "Back");
                        let back = ui.button(name).small().outline();
                        let clicked = if compact {
                            back.icon(cpui::IconName::ChevronLeft)
                                .icon_only()
                                .tooltip(name)
                                .clicked()
                        } else {
                            back.clicked()
                        };
                        if clicked {
                            draft.page -= 1;
                            return;
                        }
                    }
                    if draft.page + 1 < questions.len() {
                        let missing = !answered(&questions[draft.page], draft);
                        if action_button(ui, tr("下一题", "Next"), !disabled && !missing)
                            || (enter && !missing)
                        {
                            draft.page += 1;
                            draft.focus_free = enter;
                        }
                    } else {
                        let ready =
                            !questions.is_empty() && questions.iter().all(|q| answered(q, draft));
                        let label = assets::t(if suggested {
                            "request.sendReply"
                        } else {
                            "request.submit"
                        });
                        if (action_button(ui, label, ready && !disabled) || (enter && ready))
                            && let Some(answers) =
                                question_answers(questions, &draft.selected, &draft.free, suggested)
                        {
                            result = Some(RequestResolution::Answered { answers });
                        }
                    }
                });
        });
    if result.is_some() {
        draft.error = None;
    }
    result
}

fn action_button(ui: &mut Ui<'_>, label: &str, ready: bool) -> bool {
    let mut look = super::composer_style::action_theme(ui.theme(), ready);
    look.radius = look.control_height_sm / 2.;
    let font = cpui::Font::ui(look.font_size_sm).weight(cpui::FontWeight::MEDIUM);
    let width = (ui.font_system().measure(font, label).ceil() + 28.).max(62.);
    ui.with_theme(look, |ui| {
        ui.button(label)
            .w(width)
            .small()
            .primary()
            .disabled(!ready)
            .clicked()
    })
}

// Keep layout allocation-free for the answers. Build the wire map only on Submit.
fn answered(q: &Question, draft: &AnswerDraft) -> bool {
    let count = draft.selected.get(&q.id).map_or(0, Vec::len);
    if count > 0 {
        return q.multi_select || count == 1;
    }
    q.optional
        || q.allow_free_text
            && draft
                .free
                .get(&q.id)
                .is_some_and(|text| !text.trim().is_empty())
}

fn choices(ui: &mut Ui<'_>, q: &Question, draft: &mut AnswerDraft, disabled: bool) {
    let theme = ui.theme();
    let chosen = draft.selected.get(&q.id).map_or(&[][..], Vec::as_slice);
    let mut picked = None;
    let active = theme.surface.mix(
        theme.foreground,
        if theme.is_dark() { 0.105 } else { 0.058 },
    );
    let hover = theme.surface.mix(
        theme.foreground,
        if theme.is_dark() { 0.055 } else { 0.032 },
    );
    if q.choices.is_empty() {
        return;
    }
    ui.column().w_fill().gap(2).children(|ui| {
        for (index, choice) in q.choices.iter().enumerate() {
            let label = &choice.label;
            let selected = chosen.contains(label);
            let fill = if selected { active } else { theme.surface };
            let clicked = ui.key(index, |ui| {
                let (changed, row) = ui
                    .row()
                    .w_fill()
                    .items_start()
                    .gap(1)
                    .px(8)
                    .py(7)
                    .rounded(8)
                    .bg(fill)
                    .hover(|s| if disabled || selected { s } else { s.bg(hover) })
                    .children_with_response(|ui| {
                        let changed = if q.multi_select {
                            let mut value = selected;
                            ui.checkbox(&mut value, "").aria_label(label).changed()
                        } else {
                            draft.radio = selected;
                            ui.radio(&mut draft.radio, true, "")
                                .aria_label(label)
                                .changed()
                        };
                        ui.column().w_fill().gap(3).children(|ui| {
                            ui.text(label)
                                .w_fill()
                                .font_medium()
                                .text_size(13.)
                                .text_color(theme.foreground);
                            if let Some(text) =
                                choice.description.as_deref().filter(|s| !s.is_empty())
                            {
                                ui.text(text).w_fill().text_size(12.).muted();
                            }
                        });
                        changed
                    });
                if row.hovered() && !disabled {
                    ui.set_cursor(cpui::CursorIcon::Pointer);
                }
                changed || row.clicked()
            });
            if clicked && !disabled {
                picked = Some((choice, selected));
            }
        }
    });
    if let Some((choice, selected)) = picked {
        let chosen = draft.selected.entry(q.id.clone()).or_default();
        if q.multi_select && selected {
            chosen.retain(|s| s != &choice.label);
        } else {
            if !q.multi_select {
                chosen.clear();
            }
            chosen.push(choice.label.clone());
        }
    }
}

fn own_answer(ui: &mut Ui<'_>, q: &Question, draft: &mut AnswerDraft, disabled: bool) {
    let theme = ui.theme();
    let label = if assets::current_language().starts_with("zh") {
        "自己填写"
    } else {
        "Custom reply"
    };
    let own = draft.free.contains_key(&q.id) && draft.selected.get(&q.id).is_none_or(Vec::is_empty);
    let ink = if own {
        theme.accent
    } else {
        theme.muted_foreground
    };
    draft.radio = own;
    let mut controls = theme;
    controls.border_strong = theme.surface.mix(theme.foreground, 0.46);
    controls.foreground = ink;
    controls.font_size = theme.text_size(13.);
    let response = ui.with_theme(controls, |ui| {
        ui.radio(&mut draft.radio, true, label)
            .aria_label(label)
            .response()
    });
    if !disabled && (response.changed() || response.clicked()) {
        draft.selected.remove(&q.id);
        draft.free.entry(q.id.clone()).or_default();
        draft.focus_free = true;
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
}
