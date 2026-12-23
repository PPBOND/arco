use crate::{Conversation, assets};
use cpui::{Key, Response, Ui};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Trigger {
    command: bool,
    query: String,
    start: usize,
    end: usize,
}
fn trigger(text: &str, caret: usize) -> Option<Trigger> {
    let before = text.get(..caret)?;
    if let Some(query) = before.strip_prefix('/')
        && !query.chars().any(char::is_whitespace)
    {
        return Some(Trigger {
            command: true,
            query: query.to_lowercase(),
            start: 0,
            end: caret,
        });
    }
    // Stop at the current token even for a large pasted draft.
    let (start, '@') = before
        .char_indices()
        .rev()
        .find(|&(_, c)| c == '@' || c.is_whitespace())?
    else {
        return None;
    };
    if start > 0 && !before[..start].chars().next_back()?.is_whitespace() {
        return None;
    }
    let query = &before[start + 1..];
    Some(Trigger {
        command: false,
        query: query.to_lowercase(),
        start,
        end: caret,
    })
}
fn matches(path: &str, query: &str) -> bool {
    // Keep full Unicode case mapping for names that need it. The common
    // ASCII path requires neither a lowercase copy nor a separator copy.
    let normalized = (!path.is_ascii()).then(|| path.to_lowercase());
    let slash = |c| if c == '\\' { '/' } else { c };
    let mut input = normalized
        .as_deref()
        .unwrap_or(path)
        .chars()
        .map(|c| slash(c.to_ascii_lowercase()));
    query
        .chars()
        .map(slash)
        .all(|wanted| input.by_ref().any(|c| c == wanted))
}

#[derive(Default)]
struct MentionContext {
    prefix: String,
    in_code: bool,
}

impl MentionContext {
    // The query can change on every keystroke while its Markdown context
    // stays the same. Compare bytes exactly, including same-length edits.
    fn outside_code(&mut self, prefix: &str) -> bool {
        let parity = || {
            !prefix
                .bytes()
                .filter(|&b| b == b'`')
                .count()
                .is_multiple_of(2)
        };
        if !(256..=64 * 1024).contains(&prefix.len()) {
            return !parity();
        }
        if self.prefix != prefix {
            self.in_code = parity();
            self.prefix.clear();
            self.prefix.push_str(prefix);
        }
        !self.in_code
    }
}
#[derive(Clone)]
struct Choice {
    label: String,
    detail: String,
    insert: String,
    kind: Entry,
}
#[derive(Clone)]
enum Entry {
    Skill,
    Command,
    File(String),
    Model(arco_proto::conversation::Target),
    Load(String),
}
impl Entry {
    fn tab(&self) -> usize {
        match self {
            Self::Model(_) | Self::Load(_) => 1,
            Self::File(_) => 2,
            Self::Skill => 3,
            Self::Command => 4,
        }
    }
}
#[derive(PartialEq)]
struct Owner {
    generation: u64,
    thread: String,
    agent: String,
    cwd: String,
    model: String,
    capabilities: Option<(Option<String>, bool, bool)>,
}
#[derive(Default)]
pub(crate) struct State {
    owner: Option<std::rc::Rc<Owner>>,
    input: Option<Response>,
    context: MentionContext,
    targets_at: Option<Instant>,
    pub(crate) epoch: u64,
    request: u64,
    trigger: Option<Trigger>,
    dismissed: Option<Trigger>,
    pasted: Option<Trigger>,
    choices: Vec<Choice>,
    active: usize,
    accept: bool,
    pub(crate) targets: Vec<arco_proto::MentionTarget>,
    pub(crate) models: Option<Vec<arco_proto::conversation::ModelTarget>>,
    pub(crate) epoch_models: Option<u64>,
    tab: usize,
    pub(crate) commands: Option<Vec<arco_proto::SlashCommand>>,
    pub(crate) fetching_commands: bool,
    pub(crate) error_commands: String,
    pub(crate) targets_loaded: bool,
    targets_pending: bool,
    error: String,
    files: Vec<String>,
    file_due: Option<Instant>,
    files_pending: bool,
    pub(crate) dirty: bool,
    reveal: bool,
}
impl State {
    pub(crate) fn accepts_cached_targets(&self) -> bool {
        !self.targets_loaded
            || !self
                .owner
                .as_ref()
                .is_some_and(|owner| arco_proto::harness_of(&owner.agent) == "antigravity")
    }

    pub(crate) fn completing(&self) -> bool {
        self.trigger.is_some()
    }
}

impl Conversation {
    pub(crate) fn completion_reply(
        &mut self,
        epoch: u64,
        request: u64,
        files: bool,
        result: Result<Value, String>,
    ) {
        let owner = self.completion_owner();
        let state = &mut self.product.completions;
        if state.epoch != epoch
            || state.owner.as_ref() != Some(&owner)
            || (files && state.request != request)
        {
            return;
        }
        if files {
            state.files_pending = false;
            match result {
                Ok(value) => {
                    state.files = value["paths"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(30)
                        .map(str::to_owned)
                        .collect();
                }
                Err(error) => {
                    state.files.clear();
                    state.error = error;
                }
            }
        } else {
            state.targets_pending = false;
            state.targets_loaded = true;
            state.targets_at = Some(Instant::now());
            match result {
                Ok(value) => match serde_json::from_value::<Vec<arco_proto::MentionTarget>>(
                    value["targets"].clone(),
                ) {
                    Ok(targets) => state.targets = targets,
                    Err(error) => state.error = error.to_string(),
                },
                Err(error) => state.error = error,
            }
        }
        state.dirty = true;
    }
    pub(crate) fn invalidate_completions(&mut self) {
        self.product.completions.dirty = true;
    }
}

#[path = "completions/tests.rs"]
#[cfg(test)]
mod tests;

pub(crate) struct Selection {
    pub target: arco_proto::conversation::Target,
    pub(crate) access_mode: Option<arco_proto::ConfigOption>,
    pub preview: Option<(Value, arco_proto::conversation::Preview)>,
    pub notice_shown: bool,
    initial_refreshed: bool,
    pub send_generation: Option<u64>,
    pub send_error: Option<String>,
    pub(crate) confirmed: bool,
    details: bool,
    pub history_pages: u8,
    pub undo: bool,
    excerpt_page: usize,
    pub query: (usize, String),
    pub phase: String,
    poll: Option<Instant>,
}

impl Selection {
    pub(crate) fn new(
        target: arco_proto::conversation::Target,
        start: usize,
        query: String,
    ) -> Self {
        Self {
            target,
            access_mode: None,
            preview: None,
            notice_shown: false,
            initial_refreshed: false,
            confirmed: false,
            send_generation: None,
            send_error: None,
            details: false,
            history_pages: 0,
            undo: false,
            excerpt_page: 0,
            query: (start, query),
            phase: String::new(),
            poll: None,
        }
    }
}

impl Selection {
    pub(crate) fn update_access_mode(
        &mut self,
        rows: &[arco_proto::conversation::ModelTarget],
        source: Option<&arco_proto::ThreadSummary>,
        options: &[arco_proto::ConfigOption],
    ) {
        if self.target.agent_id != "dario" {
            return;
        }
        self.access_mode = rows
            .iter()
            .find(|row| row.target.same_model(&self.target))
            .and_then(|row| row.access_mode.clone());
        if let Some(mode) = &mut self.access_mode {
            let selected = self.target.permission_mode.as_deref().or_else(|| {
                arco_core::Core::suggested_handoff_mode(
                    &source?.agent_id,
                    options,
                    &self.target.agent_id,
                )
            });
            if let Some(value) = selected.filter(|v| mode.choices.iter().any(|c| c.value == *v)) {
                mode.current_value.clear();
                mode.current_value.push_str(value);
            }
        }
    }

    fn selected_dario_mode(&self, preview: &arco_proto::conversation::Preview) -> Option<&str> {
        let mode = self.target.permission_mode.as_deref()?;
        if self.target.agent_id != "dario"
            || !preview.requires_access
            || preview.destination
                != format!("dario · {}", self.target.account.as_deref().unwrap_or("?"))
        {
            return None;
        }
        let mut access = Self::target_access(preview);
        let value = access.next()?.strip_prefix("Target selected · mode=")?;
        (access.next().is_none() && value.strip_suffix(" (elevated)").unwrap_or(value) == mode)
            .then_some(mode)
    }

    pub(crate) fn can_send_without_review(
        &self,
        preview: &arco_proto::conversation::Preview,
    ) -> bool {
        !preview.warning && Self::can_transfer_preview(preview) && self.compatible_access(preview)
    }

    pub(crate) fn can_confirm_review(&self, preview: &arco_proto::conversation::Preview) -> bool {
        Self::can_transfer_preview(preview)
            && (self.compatible_access(preview)
                || self.selected_dario_mode(preview).is_some()
                || (self.target.agent_id == "dario"
                    && self.target.account.is_none()
                    && self.target.permission_mode.is_none()
                    && preview.destination == "dario · ?"
                    && preview.requires_access
                    && {
                        let mut access = Self::target_access(preview);
                        matches!(
                            access.next(),
                            Some(
                                "Target updated · mode=default"
                                    | "Target default · mode=default"
                                    | "Target · mode=default"
                                    | "Target updated · mode=plan"
                                    | "Target default · mode=plan"
                                    | "Target · mode=plan"
                            )
                        ) && access.next().is_none()
                    })
                || (self.target.agent_id == "goose"
                    && self.target.account.is_none()
                    && preview.destination == "goose · ?"
                    && Self::target_access(preview).eq(["Target updated · mode=approve"]))
                || self.target.account.as_ref().is_some_and(|account| {
                    preview.destination == format!("{} · {account}", self.target.agent_id)
                        && preview.access.iter().any(|label| {
                            label.starts_with("Target · ")
                                || label.starts_with("Target default · ")
                                || label.starts_with("Target updated · ")
                        })
                        && !preview
                            .access
                            .iter()
                            .any(|label| label == "Target permissions unknown")
                }))
    }

    fn can_transfer_preview(preview: &arco_proto::conversation::Preview) -> bool {
        preview.tokens <= preview.available
            && (preview.text.is_empty()
                || !preview
                    .access
                    .iter()
                    .any(|label| label.starts_with("Earlier source · ")))
    }

    fn target_access(
        preview: &arco_proto::conversation::Preview,
    ) -> impl Iterator<Item = &str> + Clone {
        preview.access.iter().map(String::as_str).filter(|label| {
            !label.starts_with("Source · ") && !label.starts_with("Earlier source · ")
        })
    }

    fn compatible_access(&self, preview: &arco_proto::conversation::Preview) -> bool {
        let target = &self.target;
        if preview.requires_access {
            let account = target.account.as_deref();
            if preview.destination != format!("{} · {}", target.agent_id, account.unwrap_or("?")) {
                return false;
            }
            let mut access = Self::target_access(preview).peekable();
            if access.peek().is_none() {
                return false;
            }
            if target.agent_id == "dario" {
                // Only a single reviewed Manual or Plan mode can proceed silently.
                // Auto, edits and bypass require an explicit selection and confirmation.
                let mode = access.next();
                return access.next().is_none()
                    && matches!(
                        (target.permission_mode.as_deref(), mode),
                        (
                            None,
                            Some(
                                "Target inherited · mode=default" | "Target inherited · mode=plan"
                            )
                        ) | (Some("default"), Some("Target selected · mode=default"))
                            | (Some("plan"), Some("Target selected · mode=plan"))
                    );
            }
            if target.agent_id == "goose" {
                // Goose ACP may omit account identity. Match the exact reviewed mode, including
                // for a previously used destination, and never infer safety from an unknown mode.
                return matches!(
                    access.next(),
                    Some(
                        "Target inherited · mode=auto (elevated)"
                            | "Target inherited · mode=approve"
                            | "Target default · mode=approve"
                            | "Target · mode=approve"
                    )
                ) && access.next().is_none();
            }
            let inherited = access
                .clone()
                .all(|label| label.starts_with("Target inherited · "));
            if account.is_none() {
                // AGY does not identify the current sign-in.
                let default_mode = matches!(
                    access.next(),
                    Some("Target default · mode=default" | "Target · mode=default")
                ) && access.next().is_none();
                if arco_proto::harness_of(&target.agent_id) != "antigravity"
                    || !(inherited || default_mode)
                {
                    return false;
                }
            } else if !inherited
                && access.any(|label| {
                    !(label.starts_with("Target · ") || label.starts_with("Target default · "))
                        || label.contains("(elevated)")
                })
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn dismiss_review(&mut self) {
        self.confirmed = false;
        self.preview = None;
        self.details = false;
        self.send_generation = None;
        self.notice_shown = false;
        self.excerpt_page = 0;
    }
}

#[derive(Default)]
pub(crate) struct UsageView {
    owner: Option<(String, u64)>,
    opened_after: u64,
    edit: bool,
    details: bool,
    confirm_reset: bool,
    confirm_repeat: bool,
    confirm_close: Option<i64>,
    history_page: usize,
    model_page: usize,
    totals_page: usize,
    segment_page: usize,
    turn_page: usize,
    models: bool,
    model: Option<(String, String)>,
    pub error: String,
}

impl UsageView {
    pub(crate) fn accepts(&self, request: u64) -> bool {
        self.owner.is_some() && request > self.opened_after
    }
}

fn page_controls(
    ui: &mut Ui<'_>,
    label: &str,
    page: &mut usize,
    total: usize,
    size: usize,
    zh: bool,
) -> usize {
    let pages = total.div_ceil(size);
    *page = (*page).min(pages.saturating_sub(1));
    if pages > 1 {
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(format!(
                "{label}  {}–{} / {total}",
                *page * size + 1,
                ((*page + 1) * size).min(total)
            ))
            .text_size(12.)
            .muted()
            .w_fill()
            .truncate();
            for (go_back, icon, action) in [
                (true, "arrow-left", if zh { "上一页" } else { "Previous" }),
                (false, "arrow-right", if zh { "下一页" } else { "Next" }),
            ] {
                let mark = assets::icon_color_at(ui, icon, false, ui.theme().muted_foreground, 13.);
                let disabled = if go_back {
                    *page == 0
                } else {
                    *page + 1 == pages
                };
                if ui
                    .button(format!("{label} · {action}"))
                    .small()
                    .ghost()
                    .icon(&mark)
                    .icon_size(13.)
                    .icon_only()
                    .disabled(disabled)
                    .tooltip(action)
                    .clicked()
                {
                    if go_back {
                        *page = page.saturating_sub(1);
                    } else {
                        *page = (*page + 1).min(pages - 1);
                    }
                }
            }
        });
    }
    *page * size
}

fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, digit) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[path = "completions/keyboard.rs"]
mod keyboard;
#[path = "completions/routes.rs"]
mod routes;
#[path = "completions/suggestions.rs"]
mod suggestions;
use routes::*;
#[path = "completions/handoff.rs"]
mod handoff;
use handoff::*;
#[path = "completions/accounting.rs"]
mod accounting;
#[path = "completions/usage.rs"]
mod usage;
