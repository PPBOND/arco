use crate::{Conversation, assets};
use cpui::{Key, Response, Ui};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Trigger {
    command: bool,
    call: Option<Call>,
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
            call: None,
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
    if !starts_name(&before[..start]) {
        return None;
    }
    let query = &before[start + 1..];
    Some(Trigger {
        command: false,
        call: None,
        query: query.to_lowercase(),
        start,
        end: caret,
    })
}
/// Whether an @ after this text names something. Inside a word it belongs to an address. Chinese,
/// Japanese and Korean go on without a space.
fn starts_name(before: &str) -> bool {
    before.chars().next_back().is_none_or(|c| {
        c.is_whitespace()
            || matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'
                | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}')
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
#[derive(Clone, PartialEq, Hash)]
enum Entry {
    /// An agent that gets a task of its own, by its id.
    Agent(String),
    Skill,
    Workflow(String),
    Team(String, Option<String>),
    Command,
    File(String),
}
impl Entry {
    fn tab(&self) -> usize {
        match self {
            Self::Agent(_) => 1,
            Self::File(_) => 2,
            Self::Skill => 3,
            Self::Workflow(_) | Self::Command => 4,
            Self::Team(..) => TEAM_TAB,
        }
    }

    fn launch(&self) -> Option<(&str, Option<&str>)> {
        match self {
            Self::Workflow(id) => Some((id, None)),
            Self::Team(id, role) => Some((id, role.as_deref())),
            _ => None,
        }
    }
}
const TEAM_TAB: usize = 5;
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
    pasted: bool,
    workflows: bool,
    teams: suggestions::Teams,
    headings: usize,
    choices: Vec<Choice>,
    active: usize,
    accept: bool,
    pub(crate) targets: Vec<arco_proto::MentionTarget>,
    calls: Calls,
    /// Says why there are no agents to choose, and offers to change that.
    calls_off: bool,
    panel: Panel,
    tab: usize,
    pub(crate) commands: Option<Vec<arco_proto::SlashCommand>>,
    pub(crate) fetching_commands: bool,
    pub(crate) error_commands: String,
    pub(crate) targets_loaded: bool,
    targets_pending: bool,
    error: String,
    file_error: String,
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
            state.file_error.clear();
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
                    state.file_error = error;
                }
            }
        } else {
            state.targets_pending = false;
            state.targets_loaded = true;
            state.targets_at = Some(Instant::now());
            match result.and_then(|value| {
                serde_json::from_value::<arco_proto::rpc::AgentMentionsResult>(value)
                    .map_err(|error| error.to_string())
            }) {
                Ok(result) => {
                    state.targets = result.targets;
                    state.error.clear();
                }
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

/// The model that the next message goes to, where that is not the one of the conversation.
pub(crate) struct Selection {
    pub target: arco_proto::conversation::Target,
    initial_refreshed: bool,
    /// The message that is on its way there.
    pub(crate) sending: Option<crate::application::Switching>,
    pub send_error: Option<String>,
    pub phase: String,
    poll: Option<Instant>,
}

impl Selection {
    pub(crate) fn new(target: arco_proto::conversation::Target) -> Self {
        Self {
            target,
            initial_refreshed: false,
            sending: None,
            send_error: None,
            phase: String::new(),
            poll: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct UsageView {
    owner: Option<(String, u64)>,
    opened_after: u64,
    edit: bool,
    invalid_budget: bool,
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

#[path = "completions/agents.rs"]
mod agents;
pub(crate) use agents::calls_in;
use agents::*;
#[path = "completions/offers.rs"]
mod offers;
use offers::Panel;
#[path = "completions/keyboard.rs"]
mod keyboard;
#[path = "completions/tags.rs"]
mod tags;
pub(crate) use tags::{call_label, ink, wash};
#[path = "completions/routes.rs"]
mod routes;
#[path = "completions/suggestions.rs"]
mod suggestions;
use routes::*;
#[path = "completions/accounting.rs"]
mod accounting;
#[path = "completions/usage.rs"]
mod usage;
