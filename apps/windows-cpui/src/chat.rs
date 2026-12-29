use crate::instance::ScopedKey;
use crate::{Conversation, application::Pending, assets};
use arco_proto::{ContentBlock, Question, RequestBody, RequestResolution, ThreadStatus};
use cpui::{Key, Ui};
use serde_json::json;
use std::time::{Duration, Instant};

mod switch_menu;
pub(crate) use switch_menu::{SwitchMenu, carry_settings, switch_row_link};

pub(crate) struct DraftWarmup {
    generation: u64,
    pub(crate) agent: String,
    native: Option<String>,
    switch_version: Option<String>,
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
        let Some(agent) = self.attachment_agent() else {
            return;
        };
        let thread = self.product.thread.as_ref();
        let destination = self
            .product
            .continuity
            .routes
            .get(self.draft_owner())
            .map(|route| &route.target)
            .filter(|target| thread.is_some_and(|t| t.agent_id != target.agent_id));
        let native = thread.filter(|_| destination.is_none());
        if self.warmup_blocked(agent, &native) {
            return;
        }
        let cwd = thread
            .and_then(|t| t.cwd.as_ref())
            .unwrap_or(&self.product.cwd);
        let native = native.map(|t| &t.native_id);
        let last = self.draft_warmup.as_ref().filter(|last| {
            last.generation == self.generation
                && last.agent == agent.id
                && last.cwd == *cwd
                && last.native.as_ref() == native
                && last.switch_version.as_ref() == destination.map(|t| &t.version)
                && last.at.elapsed() < Duration::from_secs(30)
        });
        // A new scratch directory is only known after Send. Never resume a saved Claude
        // session or start inside a worktree that has not yet been created.
        let options = if let Some(target) = destination {
            if cwd.is_empty()
                || agent.auth.account != target.account
                || target.option_id != "model"
                || thread.is_none_or(|t| !t.resumable || t.id != self.selected || t.cwd.is_none())
            {
                return;
            }
            if last.is_some_and(|last| last.matches_switch(target)) {
                return;
            }
            // A returning Claude member will resume its own process. Do not start a spare.
            let claude = arco_proto::harness_of(&agent.id) == "claude";
            if claude
                && self
                    .product
                    .continuity
                    .logical
                    .by_id
                    .get(&self.selected)
                    .is_some_and(|group| {
                        group.members.iter().any(|id| {
                            id.strip_prefix(&agent.id)
                                .is_some_and(|rest| rest.starts_with(':'))
                        })
                    })
            {
                return;
            }
            switch_warmup_options(target)
        } else if arco_proto::harness_of(&agent.id) == "claude" {
            if thread.is_some() || cwd.is_empty() || self.product.new_options.loading() {
                return;
            }
            self.product.new_options.submitted(&self.product.options)
        } else {
            Default::default()
        };
        if last.is_some_and(|last| last.options == options) {
            return;
        }
        let id = agent.id.clone();
        let native = native.cloned();
        let cwd = cwd.clone();
        self.draft_warmup = Some(DraftWarmup {
            generation: self.generation,
            agent: id.clone(),
            native: native.clone(),
            switch_version: destination.map(|t| t.version.clone()),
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
            || self.wants_new_worktree()
            || self.product.pending_sends.contains(self.draft_owner())
            || self.product.recovery.contains_key(self.draft_owner())
            || !agent.installed
            || agent.error.is_some()
            || agent.auth.state == arco_proto::AuthState::Required
            || thread.is_some_and(|t| t.live || !t.resumable || t.id != self.selected)
            || !matches!(
                arco_proto::harness_of(&agent.id),
                "claude" | "antigravity" | "codex" | "dario"
            )
    }
}

const SWITCH_SETTINGS: [&str; 3] = ["speed", "effort", "ultracode"];

impl DraftWarmup {
    fn matches_switch(&self, target: &arco_proto::conversation::Target) -> bool {
        self.options.get("model") == Some(&target.model)
            && SWITCH_SETTINGS
                .iter()
                .all(|&id| self.options.get(id) == target.inference.get(id))
    }
}

fn switch_warmup_options(
    target: &arco_proto::conversation::Target,
) -> std::collections::BTreeMap<String, String> {
    let mut choices = std::collections::BTreeMap::new();
    for id in SWITCH_SETTINGS {
        if let Some(value) = target.inference.get(id) {
            choices.insert(id.into(), value.clone());
        }
    }
    choices.insert("model".into(), target.model.clone());
    choices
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
    #[cfg(windows)]
    static COPIED_FILES: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> = const { std::cell::RefCell::new(None) };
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
pub(crate) use ratings::rated;
use ratings::{
    ModelChip, about_model, chip_model, group_label, model_description, model_rating, name_parts,
    split_models,
};

mod picker;
use picker::{
    PickerEntry, PickerLook, field_row, flyout_row, flyout_width, more_row, picker_head,
    picker_loading, picker_row, picker_title, picker_width,
};

mod model_catalog;
pub(crate) use model_catalog::ModelCatalog;
use model_catalog::{MoreModels, more_models};

mod controls;
use controls::{access_control, effort_control, picker_foot, picker_keys, switch_row};

pub(crate) fn access_picker(
    ui: &mut cpui::Ui<'_>,
    option: &arco_proto::ConfigOption,
) -> Option<(String, String)> {
    access_control(ui, std::slice::from_ref(option), &[0], None, 0, 180.).0
}

mod call_panel;
pub(crate) use call_panel::{CallAction, CallPanel, Known};

pub(crate) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

mod usage;
use usage::{quota_card, quota_words, speed_meter, usage_meter};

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
    preserve_text: bool,
) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    if questions.is_empty() {
        return None;
    }
    questions
        .iter()
        .filter(|question| {
            !question.optional
                || selected
                    .get(&question.id)
                    .is_some_and(|answer| !answer.is_empty())
                || (question.allow_free_text
                    && free
                        .get(&question.id)
                        .is_some_and(|text| !text.trim().is_empty()))
        })
        .map(|question| {
            let mut answer = selected.get(&question.id).cloned().unwrap_or_default();
            if question.allow_free_text
                && (question.multi_select || answer.is_empty())
                && let Some(text) = free
                    .get(&question.id)
                    .filter(|text| !text.trim().is_empty())
            {
                answer.push(if preserve_text {
                    text.clone()
                } else {
                    text.trim().into()
                });
            }
            (!answer.is_empty() && (question.multi_select || answer.len() == 1))
                .then(|| (question.id.clone(), answer))
        })
        .collect()
}

mod composer;
mod inspection;
mod model;
mod new_thread;
mod options;
pub(crate) mod permission;
mod questions;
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
    ui.scoped_key(("request-form", &key), |ui| {
        if let RequestBody::Permission { options } = &request.body {
            let draft = forms.entry(key.clone()).or_default();
            resolution = permission::card(ui, request, options, &mut draft.expanded, disabled);
            return;
        }
        if let RequestBody::Questions { questions } = &request.body {
            let draft = forms.entry(key.clone()).or_default();
            let agent = key.0.split_once(':').map(|(agent, _)| agent);
            resolution = questions::card(ui, request, agent, questions, draft, disabled);
        }
    });
    resolution
}

#[cfg(test)]
mod tests;
