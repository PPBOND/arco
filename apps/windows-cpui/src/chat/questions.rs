use super::{Question, RequestResolution, Ui, assets, question_answers};
use crate::application::AnswerDraft;
use arco_proto::InteractionRequest;

pub(super) fn card(
    ui: &mut Ui<'_>,
    request: &InteractionRequest,
    questions: &[Question],
    draft: &mut AnswerDraft,
    disabled: bool,
) -> Option<RequestResolution> {
    let zh = assets::current_language().starts_with("zh");
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let theme = ui.theme();
    draft.page = draft.page.min(questions.len().saturating_sub(1));
    let current = questions.get(draft.page);
    let mut result = None;
    ui.column()
        .w_fill()
        .px(14)
        .py(12)
        .gap(8)
        .rounded(16)
        .bg(theme.surface)
        .border(1, theme.border_strong)
        .disabled(disabled)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                let icon =
                    assets::icon_color_at(ui, "message-square-text", false, theme.accent, 16.);
                ui.image(&icon).size(16, 16);
                let title = current
                    .and_then(|q| q.header.as_deref())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(assets::t("request.waiting"));
                ui.text(title)
                    .text_size(12.)
                    .muted()
                    .font_medium()
                    .w_fill()
                    .truncate()
                    .tooltip(title);
                if questions.len() > 1 {
                    ui.text(format_args!("{} / {}", draft.page + 1, questions.len()))
                        .text_size(12.)
                        .tabular_nums(true)
                        .muted();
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
                    let kind = if q.choices.is_empty() {
                        tr("自填", "Text")
                    } else if q.multi_select {
                        tr("多选", "Multiple")
                    } else {
                        tr("单选", "Single")
                    };
                    ui.row()
                        .px(7)
                        .py(2)
                        .rounded(10)
                        .bg(theme.surface.mix(theme.foreground, 0.055))
                        .children(|ui| {
                            ui.text(kind)
                                .text_size(11.)
                                .text_color(theme.muted_foreground.mix(theme.foreground, 0.18));
                        });
                }
            });
            ui.key(("question", draft.page), |ui| {
                ui.scroll().max_h(238).w_fill().gap(4).children(|ui| {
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
                        ui.text(&q.text)
                            .w_fill()
                            .font_semibold()
                            .text_size(15.)
                            .selectable();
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
                    let input = match draft.free.get_mut(&q.id) {
                        Some(input) => input,
                        None => draft.free.entry(q.id.clone()).or_default(),
                    };
                    ui.text_input(input)
                        .w_fill()
                        .multiline(1)
                        .max_rows(3)
                        .placeholder(name)
                        .aria_label(name)
                        .response();
                }
            });
            ui.row().w_fill().h(1).bg(theme.border).children(|_| {});
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.spacer();
                if ui
                    .button(assets::t("common.cancel"))
                    .ghost()
                    .small()
                    .clicked()
                {
                    result = Some(RequestResolution::Cancelled);
                }
                if draft.page > 0 && ui.button(tr("上一题", "Back")).small().outline().clicked()
                {
                    draft.page -= 1;
                    return;
                }
                if draft.page + 1 < questions.len() {
                    let missing = !answered(&questions[draft.page], draft);
                    if ui
                        .button(tr("下一题", "Next"))
                        .icon_end(cpui::IconName::ChevronRight)
                        .icon_end_size(14.)
                        .primary()
                        .small()
                        .disabled(missing)
                        .clicked()
                    {
                        draft.page += 1;
                    }
                } else {
                    let ready =
                        !questions.is_empty() && questions.iter().all(|q| answered(q, draft));
                    if ui
                        .button(assets::t("request.submit"))
                        .icon(cpui::IconName::Check)
                        .icon_size(14.)
                        .small()
                        .primary()
                        .disabled(!ready)
                        .clicked()
                        && let Some(answers) =
                            question_answers(questions, &draft.selected, &draft.free)
                    {
                        result = Some(RequestResolution::Answered { answers });
                    }
                }
            });
        });
    result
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
    let own = q.allow_free_text && !q.multi_select && !q.choices.is_empty();
    let custom = if assets::current_language().starts_with("zh") {
        "自己填写"
    } else {
        "Write my own answer"
    };
    let highlight = theme
        .surface
        .mix(theme.accent, if theme.is_dark() { 0.21 } else { 0.09 });
    let hover = theme.surface.mix(theme.foreground, 0.055);
    let mut picked = None;
    for index in 0..q.choices.len() + usize::from(own) {
        let choice = q.choices.get(index);
        let label = choice.map_or(custom, |c| c.label.as_str());
        let selected = match choice {
            Some(c) => chosen.contains(&c.label),
            None => chosen.is_empty() && draft.free.contains_key(&q.id),
        };
        let clicked = ui.key(index, |ui| {
            let bg = if selected {
                highlight
            } else {
                theme.surface.alpha(0.)
            };
            let (changed, row) = ui
                .row()
                .w_fill()
                .items_start()
                .gap(3)
                .px(10)
                .py(8)
                .rounded(9)
                .bg(bg)
                .hover(|s| s.bg(if disabled || selected { bg } else { hover }))
                .children_with_response(|ui| {
                    let changed = if q.multi_select {
                        let mut value = selected;
                        ui.checkbox(&mut value, "").aria_label(label).changed()
                    } else {
                        let mut state = selected;
                        ui.radio(&mut state, true, "").aria_label(label).changed()
                    };
                    ui.column().w_fill().gap(2).children(|ui| {
                        let ink = if choice.is_none() && !selected {
                            theme.muted_foreground
                        } else {
                            theme.foreground
                        };
                        ui.text(label)
                            .w_fill()
                            .text_size(13.)
                            .text_color(ink)
                            .font_medium();
                        if let Some(description) = choice
                            .and_then(|c| c.description.as_deref())
                            .filter(|s| !s.is_empty())
                        {
                            ui.text(description).w_fill().text_size(12.).muted();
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
    if let Some((choice, selected)) = picked {
        let chosen = draft.selected.entry(q.id.clone()).or_default();
        match choice {
            None => {
                chosen.clear();
                draft.free.entry(q.id.clone()).or_default();
            }
            Some(c) if q.multi_select && selected => chosen.retain(|s| s != &c.label),
            Some(c) => {
                if !q.multi_select {
                    chosen.clear();
                }
                chosen.push(c.label.clone());
            }
        }
    }
}
