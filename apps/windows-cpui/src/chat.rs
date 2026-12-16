use crate::{Conversation, application::Pending, assets};
use arco_proto::{ContentBlock, Question, RequestBody, RequestResolution, ThreadStatus};
use cpui::{Key, Ui};
use serde_json::json;
use std::time::{Duration, Instant};

mod switch_menu;
pub(crate) use switch_menu::{SwitchMenu, switch_row_link};

pub(crate) struct DraftWarmup {
    generation: u64,
    agent: String,
    cwd: String,
    options: std::collections::BTreeMap<String, String>,
    at: Instant,
}

impl Conversation {
    /// Start only the runtime the user is composing for, never every installed agent.
    fn warm_typed_draft(&mut self) {
        let (Some(runtime), Some(core)) = (&self.core_runtime, self.core.upgrade()) else {
            return;
        };
        let Some(agent) = self.composer_agent() else {
            return;
        };
        let thread = self.product.thread.as_ref();
        if self.warmup_blocked(agent, &thread) {
            return;
        }
        let cwd = thread
            .and_then(|t| t.cwd.as_ref())
            .unwrap_or(&self.product.cwd);
        // A new scratch directory is only known after Send. Never resume a saved Claude
        // session or start inside a worktree that has not yet been created.
        if agent.id == "claude"
            && (thread.is_some() || cwd.is_empty() || self.product.new_options.loading())
        {
            return;
        }
        let options = if agent.id == "claude" {
            self.product.new_options.submitted(&self.product.options)
        } else {
            Default::default()
        };
        if self.draft_warmup.as_ref().is_some_and(|last| {
            last.generation == self.generation
                && last.agent == agent.id
                && last.cwd == *cwd
                && last.options == options
                && last.at.elapsed() < Duration::from_secs(30)
        }) {
            return;
        }
        let id = agent.id.clone();
        let native = thread.map(|t| t.native_id.clone());
        let cwd = cwd.clone();
        self.draft_warmup = Some(DraftWarmup {
            generation: self.generation,
            agent: id.clone(),
            cwd: cwd.clone(),
            options: options.clone(),
            at: Instant::now(),
        });
        runtime.spawn(async move {
            let _ = tokio::time::timeout(
                Duration::from_secs(10),
                core.warm_draft(&id, &cwd, native.as_deref(), &options),
            )
            .await;
        });
    }

    fn warmup_blocked(
        &self,
        agent: &arco_proto::AgentInfo,
        thread: &Option<&arco_proto::ThreadSummary>,
    ) -> bool {
        !self.product.connected
            || self.opening
            || self.selecting_codex()
            || self.wants_new_worktree()
            || self.product.pending_sends.contains(&self.selected)
            || self.product.recovery.contains_key(&self.selected)
            || !agent.installed
            || agent.error.is_some()
            || agent.auth.state == arco_proto::AuthState::Required
            || thread.is_some_and(|t| t.live || !t.resumable || t.id != self.selected)
            || !matches!(agent.id.as_str(), "claude" | "antigravity" | "codex")
                && !arco_core::registry::is_codex_profile(&agent.id)
    }
}

#[path = "composer_style.rs"]
mod composer_style;
pub(crate) use composer_style::{busy as busy_button, send as send_button};
#[path = "new_worktree.rs"]
pub(crate) mod new_worktree;
#[path = "project_picker.rs"]
pub(crate) mod project_picker;

#[cfg(test)]
thread_local! {
    /// What the next attachment dialog picks in tests, which have no system dialog.
    static PICKED_ATTACHMENT_FILES: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> = const { std::cell::RefCell::new(None) };
    static ATTACHMENT_DIALOG_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Opens the system's file dialog for `owner`'s attachments; it runs beside the window, which
/// keeps drawing, and [`picked_attachment_files`] returns the files in a later frame.
fn pick_attachment_files(ui: &mut Ui<'_>, owner: &str) {
    #[cfg(test)]
    ATTACHMENT_DIALOG_SHOWN.set(true);
    ui.show_file_dialog(("composer-attach", owner), cpui::FileDialog::open_files());
}

/// The files picked for `owner` in the dialog that closed this frame; one opened for another
/// conversation stays there.
fn picked_attachment_files(ui: &Ui<'_>, owner: &str) -> Vec<std::path::PathBuf> {
    #[cfg(test)]
    if ATTACHMENT_DIALOG_SHOWN.replace(false)
        && let Some(paths) = PICKED_ATTACHMENT_FILES.with_borrow_mut(Option::take)
    {
        return paths;
    }
    ui.file_dialog_result(("composer-attach", owner))
        .map(<[_]>::to_vec)
        .unwrap_or_default()
}

mod ratings;
use ratings::{
    ModelChip, chip_model, group_label, model_description, model_rating, name_parts, split_models,
};

mod picker;
use picker::{
    PickerEntry, PickerLook, flyout_row, flyout_width, more_row, picker_head, picker_row,
    picker_width,
};

mod model_catalog;
pub(crate) use model_catalog::ModelCatalog;
use model_catalog::{MoreModels, more_models};

mod controls;
use controls::{access_control, effort_control, picker_foot, switch_row};

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

mod usage;
use usage::{quota_card, speed_meter, usage_meter};

fn append_path_hint(draft: &mut String, path: &str) {
    if !draft.is_empty() && !draft.chars().next_back().is_some_and(char::is_whitespace) {
        draft.push(' ');
    }
    draft.push('@');
    draft.push_str(path);
    draft.push(' ');
}

/// What a queued message carries besides its text, such as "Image ×2 · notes.md", so that one
/// with no text can still be told apart.
fn attachment_summary(content: &[ContentBlock]) -> Option<String> {
    let images = content
        .iter()
        .filter(|part| matches!(part, ContentBlock::Image { .. }))
        .count();
    let mut parts = Vec::new();
    match images {
        0 => {}
        1 => parts.push(assets::t("item.image").to_owned()),
        n => parts.push(format!("{} ×{n}", assets::t("item.image"))),
    }
    for part in content {
        if let ContentBlock::File { name, path } = part {
            let name = name
                .as_deref()
                .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path));
            parts.push(name.to_owned());
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn question_answers(
    questions: &[Question],
    selected: &std::collections::BTreeMap<String, Vec<String>>,
    free: &std::collections::HashMap<String, String>,
) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    questions
        .iter()
        .map(|question| {
            let mut answer = selected.get(&question.id).cloned().unwrap_or_default();
            if question.allow_free_text
                && let Some(text) = free
                    .get(&question.id)
                    .map(|text| text.trim())
                    .filter(|text| !text.is_empty())
            {
                answer.push(text.into());
            }
            (!answer.is_empty()).then(|| (question.id.clone(), answer))
        })
        .collect()
}

mod composer;
mod inspection;
mod model;
mod new_thread;
mod options;
mod queue;

/// Request controls are shared by the main dock and an inspector's timeline.
pub(crate) fn request_form(
    ui: &mut Ui<'_>,
    key: (String, String),
    request: &arco_proto::InteractionRequest,
    forms: &mut std::collections::HashMap<(String, String), crate::application::AnswerDraft>,
    disabled: bool,
) -> Option<RequestResolution> {
    let mut resolution = None;
    ui.global_key(("request-form", &key), |ui| {
        ui.card()
            .w_fill()
            .mx(16)
            .p(16)
            .gap(8)
            .disabled(disabled)
            .children(|ui| {
                ui.text(&request.title).font_medium().selectable();
                // A long command or patch scrolls inside the card, so the title and the choices
                // stay in view.
                if let Some(detail) = &request.detail {
                    ui.scroll().w_fill().max_h(240).children(|ui| {
                        ui.text(detail).w_fill().selectable();
                    });
                }
                match &request.body {
                    RequestBody::Permission { options } => {
                        ui.row().w_fill().gap(8).flex_wrap().children(|ui| {
                            for option in options {
                                if ui.button(&option.label).clicked() {
                                    resolution = Some(RequestResolution::Selected {
                                        option_id: option.id.clone(),
                                    });
                                }
                            }
                        });
                    }
                    RequestBody::Questions { questions } => {
                        let draft = forms.entry(key.clone()).or_default();
                        resolution = answer_questions(ui, questions, draft);
                    }
                }
            });
    });
    resolution
}

fn answer_questions(
    ui: &mut Ui<'_>,
    questions: &[Question],
    draft: &mut crate::application::AnswerDraft,
) -> Option<RequestResolution> {
    let mut resolution = None;
    for question in questions {
        ui.text(&question.text).w_fill();
        let chosen = draft.selected.entry(question.id.clone()).or_default();
        for choice in &question.choices {
            let mut value = chosen.contains(&choice.label);
            if ui.checkbox(&mut value, &choice.label).changed() {
                if !question.multi_select {
                    chosen.clear();
                }
                if value {
                    chosen.push(choice.label.clone());
                } else {
                    chosen.retain(|s| s != &choice.label);
                }
            }
            if let Some(description) = &choice.description {
                ui.text(description).text_sm().muted();
            }
        }
        if question.allow_free_text {
            ui.text_input(draft.free.entry(question.id.clone()).or_default())
                .placeholder(crate::assets::t("request.otherPlaceholder"))
                .w_fill();
        }
    }
    let answers = question_answers(questions, &draft.selected, &draft.free);
    if ui
        .button(crate::assets::t("request.submit"))
        .disabled(answers.is_none())
        .clicked()
        && let Some(answers) = answers
    {
        resolution = Some(RequestResolution::Answered { answers });
    }
    if ui
        .button(crate::assets::t("common.cancel"))
        .ghost()
        .clicked()
    {
        resolution = Some(RequestResolution::Cancelled);
    }
    resolution
}

#[cfg(test)]
mod tests;
