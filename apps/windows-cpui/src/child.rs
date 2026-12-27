use crate::{
    Conversation, PaintAction,
    application::{Pending, ToolLoad},
    assets,
    reading::Place,
    timeline::Timeline,
    timeline_view, work_log, work_projection,
};
use arco_proto::{ThreadEvent, ThreadStatus, ToolCall, ToolStatus};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct State {
    pub epoch: u64,
    pub id: String,
    pub from_parent: Option<String>,
    nested: Option<NestedLaunch>,
    pub list: Option<String>,
    /// The conversation whose archived children the list shows.
    unfolded: Option<String>,
    pub sheet_opened: bool,
    pub(crate) queued: usize,
    options: Vec<arco_proto::ConfigOption>,
    opening: bool,
    preparing: bool,
    loading: bool,
    has_more: bool,
    seq: u64,
    snapshot_seq: u64,
    history_before: Option<u64>,
    /// A partial page must never move the next read past rows that are still missing.
    page_cursor: Option<(Option<u64>, bool)>,
    replacement: Option<Box<Timeline>>,
    clear_selection: bool,
    pending: Vec<(u64, ThreadEvent, usize)>,
    pending_bytes: usize,
    resync: bool,
    directory: Directory,
    directory_started: u64,
    cursor: Option<String>,
    bookmark: Option<Place>,
    restore: Option<Place>,
    /// The epoch and timeline revision last seen at the end, as the conversation keeps them.
    seen: (u64, u64),
    upward: crate::history_load::Upward,
    timeline: Timeline,
    disclosures: HashMap<String, work_log::Disclosure>,
    loads: HashMap<String, ToolLoad>,
    responding: HashSet<String>,
    error: String,
    error_kind: Option<ErrorKind>,
}
struct NestedLaunch {
    parent: String,
    description: Option<String>,
    outcome: Option<Outcome>,
}
#[derive(PartialEq, Eq)]
enum ErrorKind {
    Open,
    History,
    Directory,
    Response(String),
}
impl State {
    pub(crate) fn invalidate_prefix(&mut self) {
        self.timeline.provisional = self.timeline.has_history();
        self.replacement = None;
        self.page_cursor = None;
        self.preparing = false;
        self.opening = false;
        self.loading = false;
        self.pending.clear();
        self.pending_bytes = 0;
        self.resync = false;
    }

    pub(crate) fn new_pictures(&mut self) -> &mut Vec<String> {
        &mut self.timeline.new_pictures
    }
    pub(crate) fn ready_to_send(&self) -> bool {
        !self.id.is_empty()
            && !self.opening
            && !self.preparing
            && self.replacement.is_none()
            && self.error_kind != Some(ErrorKind::Open)
    }
    fn fail(&mut self, kind: ErrorKind, message: String) {
        self.error_kind = Some(kind);
        self.error = message;
    }
    fn clear_error(&mut self, kind: ErrorKind) {
        if self.error_kind.as_ref() == Some(&kind) {
            self.error.clear();
            self.error_kind = None;
        }
    }
    fn take_page(&mut self, open: &mut arco_proto::rpc::ThreadOpenResult) {
        // Only the page sets the cursor. Pending requests can be much older.
        let before = open.items.first().map(|item| item.ordinal);
        open.merge_pending_requests();
        self.pending.retain(|(seq, event, bytes)| {
            if *seq > open.seq {
                return true;
            }
            self.pending_bytes -= bytes;
            // An edit covered by the snapshot may be outside the page it returned.
            let id = match event {
                ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => &item.id,
                ThreadEvent::TextDelta { item_id, .. } => item_id,
                _ => return false,
            };
            if let Some(first) = before
                && self.timeline.ordinal(id).is_some_and(|at| at < first)
            {
                self.timeline.provisional = true;
            }
            false
        });
        let joins = self.history_before.is_some()
            && before.is_some_and(|first| {
                self.timeline
                    .joins(first, open.has_more, &open.items, |item| {
                        (item.ordinal, item.id.as_str())
                    })
            });
        if !joins && self.timeline.has_history() {
            let mut fresh = Box::<Timeline>::default();
            fresh.inline_requests = true;
            self.replacement = Some(fresh);
        }
        if !joins || before <= self.history_before {
            self.page_cursor = Some((before, open.has_more));
        }
    }

    fn history_target(&mut self) -> &mut Timeline {
        self.replacement
            .as_deref_mut()
            .unwrap_or(&mut self.timeline)
    }

    fn finish_page(&mut self) {
        if let Some(cursor) = self.page_cursor.take() {
            (self.history_before, self.has_more) = cursor;
        }
        if let Some(fresh) = self.replacement.take() {
            self.timeline = *fresh;
            self.clear_selection = true;
            self.restore = self.restore.or(self.bookmark);
        }
        self.timeline.provisional = false;
    }

    pub fn visible(&self) -> bool {
        !self.id.is_empty() || self.list.is_some()
    }
    fn buffer_event(&mut self, seq: u64, event: ThreadEvent) {
        use crate::history_load::{PENDING_BYTES, PENDING_EVENTS, event_bytes};
        if self.resync {
            return;
        }
        let bytes = event_bytes(&event);
        if self.pending.len() >= PENDING_EVENTS
            || bytes.is_none_or(|n| self.pending_bytes.saturating_add(n) > PENDING_BYTES)
        {
            self.pending.clear();
            self.pending_bytes = 0;
            self.resync = true;
            return;
        }
        let bytes = bytes.unwrap();
        self.pending_bytes += bytes;
        self.pending.push((seq, event, bytes));
    }
}

/// What the user does with a child where another conversation shows it.
pub(crate) enum Action {
    Open(String),
    Preview(String),
    Stop(String),
    /// Puts it away, or brings it back.
    Archive(String, bool),
}

pub(crate) enum Read {
    Respond {
        id: String,
    },
    Directory {
        started: u64,
    },
    Open,
    Earlier,
    Tool {
        id: String,
        ordinal: u64,
        revision: u64,
    },
}

#[derive(Default)]
struct Directory {
    members: HashSet<String>,
    children: Vec<String>,
    /// How many of them are not archived. The others follow.
    kept: usize,
    calls: HashMap<String, (u64, String)>,
    call_revision: Option<u64>,
    revision: Option<u64>,
}
impl Directory {
    fn refresh(
        &mut self,
        parent: &str,
        clock: u64,
        started: u64,
        changes: &HashMap<String, u64>,
        catalog: &[arco_proto::ThreadSummary],
        timeline: &Timeline,
    ) {
        self.refresh_calls(timeline);
        if self.revision == Some(clock) {
            return;
        }
        let mut children: Vec<_> = catalog
            .iter()
            .filter(|t| {
                t.parent.as_ref().is_some_and(|p| p.thread_id == parent)
                    && (self.members.contains(&t.id)
                        || changes.get(&t.id).is_some_and(|&at| at > started))
            })
            .collect();
        self.kept = directory::arrange(&mut children);
        self.children = children.into_iter().map(|t| t.id.clone()).collect();
        self.revision = Some(clock);
    }

    fn refresh_calls(&mut self, timeline: &Timeline) {
        let revision = timeline.tool_summary_key();
        if self.call_revision == Some(revision) {
            return;
        }
        self.calls.clear();
        for (ordinal, id) in timeline.tool_rows.iter().rev() {
            if let Some(tool) = timeline.tools.get(id) {
                for child in &tool.call.child_thread_ids {
                    self.calls
                        .entry(child.clone())
                        .or_insert_with(|| (*ordinal, id.clone()));
                }
            }
        }
        self.call_revision = Some(revision);
    }
}

pub(crate) fn task_title<'a>(
    summary: Option<&'a arco_proto::ThreadSummary>,
    call: Option<&'a ToolCall>,
) -> &'a str {
    task_title_with_description(summary, call.and_then(task_description))
}

fn task_title_with_description<'a>(
    summary: Option<&'a arco_proto::ThreadSummary>,
    description: Option<&'a str>,
) -> &'a str {
    let title = summary.map_or("", |s| s.title.trim());
    if !title.is_empty()
        && title.chars().nth(180).is_none()
        && !title.contains(['\n', '\r'])
        && !title.eq_ignore_ascii_case("Codex thread")
        && !summary.is_some_and(|s| title == s.native_id || title == s.id)
    {
        return title;
    }
    if let Some(text) = description {
        return text;
    }
    title
        .lines()
        .find(|s| !s.trim().is_empty())
        .unwrap_or(title)
}

pub(crate) fn task_description(call: &ToolCall) -> Option<&str> {
    if call.child_thread_ids.len() == 1
        && let Some(input) = call.input.as_ref()
    {
        for key in [
            "toolSummary",
            "description",
            "taskName",
            "task_name",
            "summary",
        ] {
            if let Some(text) = input[key].as_str().map(str::trim)
                && !text.is_empty()
                && text.chars().nth(300).is_none()
                && !text.contains(['\r', '\n'])
            {
                return Some(text);
            }
        }
        if is_spawn(call) {
            let prompt = input.as_str().or_else(|| input["prompt"].as_str())?;
            let line = prompt.trim_start().lines().next()?.trim();
            return line
                .split_inclusive(['。', '！', '？', '!', '?'])
                .next()
                .filter(|s| !s.is_empty() && s.chars().nth(180).is_none());
        }
    }
    None
}

/// The words of a Markdown text, for the beginning of an answer. It can end in the middle of a mark.
pub(crate) fn excerpt(text: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser};
    let text = crate::document::close_marks(text);
    let mut words = String::new();
    for event in Parser::new_ext(
        &text,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    ) {
        match event {
            Event::Text(text) | Event::Code(text) => words.push_str(&text),
            Event::SoftBreak | Event::HardBreak | Event::Rule => words.push(' '),
            // Emphasis and links end in the middle of a sentence.
            Event::End(end) if !is_inline(end) => words.push(' '),
            _ => {}
        }
    }
    let mut line = String::with_capacity(words.len());
    for word in words.split_whitespace() {
        // Chinese and Japanese have no space behind the end of a sentence.
        if !line.is_empty() && !line.ends_with(['。', '，', '：', '；', '！', '？', '」', '、'])
        {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

fn is_inline(end: pulldown_cmark::TagEnd) -> bool {
    use pulldown_cmark::TagEnd::{Emphasis, Image, Link, Strikethrough, Strong};
    matches!(end, Emphasis | Strong | Strikethrough | Link | Image)
}

#[test]
fn an_excerpt_has_the_words_without_their_marks() {
    let text = "### 结论 **三处文案**：已改。\n\n- `a.rs` 见[文档](https://example.com)\n- 第二条 **没写完";
    assert_eq!(
        excerpt(text),
        "结论 三处文案：已改。a.rs 见文档 第二条 没写完"
    );
    assert_eq!(
        excerpt("| 项 | 结果 |\n|---|---|\n| 甲 | 好 |"),
        "项 结果 甲 好"
    );
    assert_eq!(excerpt("  "), "");
}

/// What Codex reports about a child that it runs itself, such as "started" or "completed".
fn report(call: &ToolCall) -> Option<&str> {
    let output = call
        .output
        .as_ref()
        .filter(|_| call.kind == arco_proto::ToolKind::Agent)?;
    output["agentThreadId"]
        .is_string()
        .then_some(call.title.as_str())
}

/// The line of a child says how it ended, so the report of that needs no row.
pub(crate) fn is_end(call: &ToolCall) -> bool {
    matches!(report(call), Some("completed" | "interrupted"))
}

/// Codex waits for the children that it runs itself.
pub(crate) fn is_wait(call: &ToolCall) -> bool {
    call.kind == arco_proto::ToolKind::Agent
        && matches!(call.name.as_deref(), Some("wait" | "waitAgent"))
}

pub(crate) fn is_spawn(call: &ToolCall) -> bool {
    report(call) == Some("started")
        || call.kind == arco_proto::ToolKind::Agent
            && (matches!(call.name.as_deref(), Some("spawnAgent" | "spawn_agent"))
                || matches!(call.title.as_str(), "spawnAgent" | "spawn_agent"))
}

/// A call that only starts a session. One that failed keeps its own row, which holds the reason.
pub(crate) fn is_start(call: &ToolCall) -> bool {
    !call.child_thread_ids.is_empty()
        && call.status != ToolStatus::Failed
        && (is_spawn(call) || call.name.as_deref() == Some(arco_proto::START_CHILD_TOOL))
}

fn background_receipt(call: &ToolCall) -> bool {
    let receipt = |text: &str| {
        text.trim_start()
            .starts_with("Command running in background with ID: ")
    };
    call.output.as_ref().is_some_and(|out| {
        out.as_str().is_some_and(receipt)
            || ["backgroundTaskId", "shell_id", "shellId"]
                .iter()
                .any(|key| out[*key].as_str().is_some_and(|id| !id.is_empty()))
    }) || call.content.iter().any(|block| match block {
        arco_proto::ToolContent::Text { text }
        | arco_proto::ToolContent::Terminal { output: text, .. } => receipt(text),
        _ => false,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Failed,
    ChildError,
    Cancelled,
    /// Its reply is not whole, because the agent hit the output limit.
    CutShort,
    /// The model declined the task.
    Refused,
    Waiting,
    Running,
    Completed,
}
impl Outcome {
    pub(crate) fn of(status: ThreadStatus) -> Option<Self> {
        match status {
            ThreadStatus::Running => Some(Self::Running),
            ThreadStatus::AwaitingInput => Some(Self::Waiting),
            ThreadStatus::Error => Some(Self::ChildError),
            ThreadStatus::Idle => None,
        }
    }
    /// Work that the parent's records can only repeat, never settle.
    fn unfinished(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
}
fn outcome(
    status: Option<ThreadStatus>,
    call: Option<&ToolCall>,
    running: bool,
) -> Option<Outcome> {
    if call.is_some_and(|c| c.status == ToolStatus::Failed) {
        Some(Outcome::Failed)
    } else if status == Some(ThreadStatus::Error) {
        Some(Outcome::ChildError)
    } else if call.is_some_and(|c| c.status == ToolStatus::Cancelled) {
        Some(Outcome::Cancelled)
    } else if status == Some(ThreadStatus::AwaitingInput) {
        Some(Outcome::Waiting)
    } else if running || status == Some(ThreadStatus::Running) {
        Some(Outcome::Running)
    } else if call.is_some_and(|c| {
        c.status == ToolStatus::Completed
            && crate::tool_terminal::exit_code(c).is_some_and(|code| code != 0)
    }) {
        Some(Outcome::ChildError)
    } else if let Some(c) = call.filter(|c| {
        c.kind == arco_proto::ToolKind::Agent
            && (matches!(c.name.as_deref(), Some("spawnAgent" | "spawn_agent"))
                || matches!(
                    c.title.as_str(),
                    "spawnAgent" | "spawn_agent" | "started" | "interacted" | "running"
                )
                || c.output
                    .as_ref()
                    .is_some_and(|out| out["agentThreadId"].is_string()))
    }) {
        activity(&c.title).or_else(|| c.name.as_deref().and_then(activity))
    } else if call.is_some_and(|c| {
        c.status == ToolStatus::Completed
            && (!background_receipt(c) || crate::tool_terminal::exit_code(c) == Some(0))
    }) {
        Some(Outcome::Completed)
    } else {
        None
    }
}
fn activity(kind: &str) -> Option<Outcome> {
    match kind {
        "started" | "interacted" | "running" | "spawnAgent" | "spawn_agent" => {
            Some(Outcome::Running)
        }
        "completed" => Some(Outcome::Completed),
        "failed" | "errored" => Some(Outcome::ChildError),
        "cancelled" | "interrupted" => Some(Outcome::Cancelled),
        _ => None,
    }
}

impl crate::work_projection::Projection {
    pub(crate) fn observe_child_activity(&mut self, ordinal: u64, call: &ToolCall) {
        if call.kind != arco_proto::ToolKind::Agent {
            return;
        }
        let mut record = |native: &str, kind: &str| {
            let mut matches = call.child_thread_ids.iter().filter(|id| {
                id.as_str() == native
                    || id
                        .split_once(':')
                        .is_some_and(|(_, suffix)| suffix == native)
            });
            let native = match (matches.next(), matches.next()) {
                (Some(id), None) => id.as_str(),
                (None, None) if call.child_thread_ids.is_empty() => native,
                _ => return,
            };
            if let Some(value) = activity(kind)
                && self
                    .child_activity
                    .get(native)
                    .is_none_or(|(old, _)| ordinal >= *old)
            {
                self.child_activity
                    .insert(native.to_owned(), (ordinal, value));
            }
        };
        if matches!(call.status, ToolStatus::Failed | ToolStatus::Cancelled) {
            for child in &call.child_thread_ids {
                record(
                    child,
                    if call.status == ToolStatus::Failed {
                        "failed"
                    } else {
                        "cancelled"
                    },
                );
            }
            return;
        }
        let Some(output) = &call.output else { return };
        if let Some(native) = output["agentThreadId"].as_str() {
            record(native, &call.title);
        } else if let Some(states) = output.as_object() {
            for (native, state) in states {
                if let Some(kind) = state["status"].as_str() {
                    record(native, kind);
                }
            }
        }
    }

    pub(crate) fn latest_child_outcome(&self, id: &str, parent: &str) -> Option<Outcome> {
        let local = id
            .split_once(':')
            .filter(|(agent, _)| parent.split_once(':').is_some_and(|(p, _)| p == *agent))
            .and_then(|(_, native)| self.child_activity.get(native));
        self.child_activity
            .get(id)
            .into_iter()
            .chain(local)
            .max_by_key(|(ordinal, _)| *ordinal)
            .map(|(_, value)| *value)
    }
}
/// The status of a child as far as anybody knows it. What a turn started does not run for ever
/// after it ended in a conversation that nobody runs here, which is `settled`.
pub(crate) fn known_status(
    thread: Option<&arco_proto::ThreadSummary>,
    settled: bool,
) -> Option<ThreadStatus> {
    let thread = thread?;
    let known = settled
        || thread.live
        || thread.can_accept_direct_input.is_some()
        || thread.status != ThreadStatus::Idle;
    known.then_some(thread.status)
}

/// Whether the user is told how a conversation ends. A child that an agent started tells that
/// agent, unless the user began the turn. One that the user started is theirs like any other.
pub(crate) fn tells_user(thread: &arco_proto::ThreadSummary) -> bool {
    let began = thread.last_turn.as_ref().is_some_and(|turn| turn.for_user);
    let parent = thread.parent.as_ref();
    parent.is_none_or(|parent| parent.delegated && (parent.call_id.is_none() || began))
}

/// The conversation that this one was started from, if there is one to open. That of a workflow step
/// is its run, and a damaged link can name the conversation itself.
pub(crate) fn parent_session(thread: &arco_proto::ThreadSummary) -> Option<&str> {
    let parent = thread.parent.as_ref()?.thread_id.as_str();
    (!parent.starts_with("workflow:") && parent != thread.id).then_some(parent)
}

/// Whether a conversation can be marked as finished while nobody looked. The child of an agent gets
/// that mark only where the user is told, and has it until they look, also while its parent goes on
/// with it. What an agent runs inside of its own session shows nowhere else.
pub(crate) fn keeps_unread(thread: &arco_proto::ThreadSummary) -> bool {
    let parent = thread.parent.as_ref();
    parent.is_none_or(|parent| parent.delegated)
}

/// Whether a session is at work where Arco can stop it.
pub(crate) fn stoppable(thread: &arco_proto::ThreadSummary) -> bool {
    (thread.live || thread.parent_led)
        && matches!(
            thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        )
}

/// Stops a child from a line about it. The red Stop stays with the conversation itself.
pub(crate) fn stop_button(ui: &mut Ui<'_>) -> bool {
    let label = assets::t("item.stopChild");
    let mut theme = ui.theme();
    let icon = assets::icon_color_at(ui, "composer-stop", false, theme.muted_foreground, 14.);
    // CPUI paints the hover of such a button with this color.
    theme.muted = theme.background.mix(theme.danger, 0.12);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(14.)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    })
}

/// How a child fares that Arco runs, as the child itself says.
fn own_outcome(thread: &arco_proto::ThreadSummary) -> Option<Outcome> {
    use arco_proto::StopReason;
    let now = Outcome::of(thread.status);
    // The last turn can have gone well before the agent could not be reached.
    if now.is_some_and(Outcome::unfinished) || thread.failed() {
        return now;
    }
    match thread.last_turn.as_ref().map(|turn| turn.stop_reason) {
        Some(StopReason::EndTurn) => Some(Outcome::Completed),
        Some(StopReason::Cancelled) => Some(Outcome::Cancelled),
        Some(StopReason::MaxTokens) => Some(Outcome::CutShort),
        Some(StopReason::Refusal) => Some(Outcome::Refused),
        Some(StopReason::Error) => Some(Outcome::ChildError),
        // Arco did not always keep that, but it only ever kept a reply that was complete.
        None => now.or(thread.preview.as_ref().map(|_| Outcome::Completed)),
    }
}

/// How a child fares, for a line about it. The step that started a child of Arco only says that it
/// did, and neither its end nor that of the parent is that of the child.
pub(crate) fn child_outcome(
    thread: Option<&arco_proto::ThreadSummary>,
    settled: bool,
    call: Option<&ToolCall>,
    running: bool,
    activity: Option<Outcome>,
) -> Option<Outcome> {
    let started = call.is_some_and(|c| c.name.as_deref() == Some(arco_proto::START_CHILD_TOOL));
    let parent = thread.and_then(|thread| thread.parent.as_ref());
    if !started && !parent.is_some_and(|parent| parent.delegated) {
        return resolved_outcome(known_status(thread, settled), call, running, activity);
    }
    thread.and_then(own_outcome).or_else(|| match call?.status {
        ToolStatus::Failed => Some(Outcome::Failed),
        ToolStatus::Cancelled => Some(Outcome::Cancelled),
        _ => (running && thread.is_none()).then_some(Outcome::Running),
    })
}

/// What went wrong last in a session.
pub(crate) fn failure(thread: Option<&arco_proto::ThreadSummary>) -> Option<&str> {
    thread?.last_turn.as_ref()?.error.as_deref()
}

pub(crate) fn resolved_outcome(
    status: Option<ThreadStatus>,
    call: Option<&ToolCall>,
    running: bool,
    activity: Option<Outcome>,
) -> Option<Outcome> {
    let current = outcome(status, call, running && status != Some(ThreadStatus::Idle));
    if status == Some(ThreadStatus::Idle) {
        return current
            .filter(|v| !v.unfinished())
            .or(activity.filter(|v| !v.unfinished()));
    }
    if !matches!(status, None | Some(ThreadStatus::Idle))
        || running
        || matches!(
            current,
            Some(Outcome::Failed | Outcome::Cancelled | Outcome::ChildError)
        )
    {
        current
    } else {
        activity.or(current)
    }
}
pub(crate) fn outcome_icon(
    ui: &mut Ui<'_>,
    thread: Option<&arco_proto::ThreadSummary>,
    settled: bool,
    call: Option<&ToolCall>,
    running: bool,
    activity: Option<Outcome>,
) -> Option<&'static str> {
    let outcome = child_outcome(thread, settled, call, running, activity)?;
    draw_outcome(ui, outcome, call, failure(thread), false)
}

pub(crate) fn outcome_name(outcome: Outcome) -> &'static str {
    assets::t(match outcome {
        Outcome::Failed => "item.launchFailed",
        Outcome::ChildError => "item.failed",
        Outcome::Cancelled => "item.stop.cancelled",
        Outcome::CutShort => "item.stop.max_tokens",
        Outcome::Refused => "item.stop.refusal",
        Outcome::Waiting => "status.awaiting_input",
        Outcome::Running => "status.running",
        Outcome::Completed => "notify.finished",
    })
}

/// `why` says more where the mark does not. `still` is for a session that runs while its parent's
/// own mark moves beside it.
pub(crate) fn draw_outcome(
    ui: &mut Ui<'_>,
    outcome: Outcome,
    call: Option<&ToolCall>,
    why: Option<&str>,
    still: bool,
) -> Option<&'static str> {
    if outcome == Outcome::Running {
        if still {
            crate::activity::still(ui, 14.);
        } else {
            crate::activity::working(ui, 14.);
        }
        return Some(assets::t("status.running"));
    }
    let label = outcome_name(outcome);
    let (icon, token) = match outcome {
        Outcome::Failed | Outcome::ChildError => ("circle-alert", "error"),
        Outcome::Cancelled => ("ban", "mutedForeground"),
        Outcome::CutShort => ("triangle-alert", "warningForeground"),
        Outcome::Refused => ("ban", "warningForeground"),
        Outcome::Waiting => ("hand", "warningForeground"),
        Outcome::Completed => ("circle-check", "success"),
        Outcome::Running => unreachable!(),
    };
    let description = label;
    let mut label = label.to_owned();
    if matches!(outcome, Outcome::Failed | Outcome::ChildError)
        && let Some(code) = call.and_then(crate::tool_terminal::exit_code)
    {
        label.push_str(" · ");
        label.push_str(&assets::t("item.exitCode").replace("{code}", &code.to_string()));
    }
    let image = assets::icon_color_at(ui, icon, false, crate::work_header::token(token), 14.);
    let mark = ui.image(&image).size(14., 14.).aria_label(label);
    if let Some(why) = why {
        mark.tooltip(why);
    }
    Some(description)
}

/// What a step does with a child, for Arco's own tools and for those of Codex. The one that starts
/// a child shows its task instead.
pub(crate) fn tool_title(call: &ToolCall) -> Option<String> {
    if is_wait(call) {
        return Some(assets::t("now.children").to_owned());
    }
    let key = match call.name.as_deref() {
        Some(arco_proto::READ_CHILD_TOOL) => "item.readChild",
        Some(arco_proto::MESSAGE_CHILD_TOOL) => "item.messageChild",
        Some(arco_proto::STOP_CHILD_TOOL) => "item.stopChild",
        Some(arco_proto::LIST_AGENTS_TOOL) => "item.listAgents",
        Some(arco_proto::LIST_CHILDREN_TOOL) => "item.listChildren",
        Some(arco_proto::ARCHIVE_CHILDREN_TOOL) => "item.archiveChildren",
        _ if report(call) == Some("interacted") => "item.messageChild",
        _ => return None,
    };
    Some(assets::t(key).to_owned())
}

/// A run outside Arco that ended at a tool nobody could approve. Its history shows the refused
/// tool, but not that the session can go on from there.
pub(crate) fn refused(thread: &arco_proto::ThreadSummary) -> bool {
    thread.source == arco_proto::ThreadSource::Exec
        && thread.status == ThreadStatus::Error
        && !thread.live
        && thread.unseen_failure_id.is_none()
        && !thread.failed()
}

pub(crate) fn refused_note(ui: &mut Ui<'_>, thread: &arco_proto::ThreadSummary) {
    let ink = crate::work_header::token("warningForeground");
    let icon = assets::icon_color_at(ui, "hand", false, ink, 16.);
    ui.row()
        .w_fill()
        .px(12)
        .py(8)
        .gap(8)
        .rounded(10)
        .bg(ink.alpha(0.08))
        .children(|ui| {
            ui.image(&icon).size(16, 16);
            ui.column().w_fill().gap(2).children(|ui| {
                ui.text(assets::t("thread.refused")).text_size(13.).w_fill();
                if thread.resumable {
                    ui.text(assets::t("thread.refusedContinue"))
                        .text_size(13.)
                        .muted()
                        .w_fill();
                }
            });
        });
}

pub(crate) fn drawer_width(window: f32, available: f32, saved: Option<f32>) -> f32 {
    saved
        .filter(|w| w.is_finite())
        .unwrap_or(480.)
        .clamp(340., (window * 0.72).floor().max(340.))
        .min((available - 1.).max(0.))
}

pub(crate) fn relative_time(ts: i64, now: i64, prefs: &Value) -> String {
    if ts == 0 {
        return String::new();
    }
    let seconds = ((now.saturating_sub(ts).max(0) as f64) / 1000.).round();
    let minutes = (seconds / 60.).round();
    let hours = (minutes / 60.).round();
    let days = (hours / 24.).round();
    if seconds < 45. {
        return assets::text(prefs, "time.now");
    }
    let (key, n) = if minutes < 60. {
        ("time.minutes", minutes)
    } else if hours < 24. {
        ("time.hours", hours)
    } else if days < 7. {
        ("time.days", days)
    } else if days < 30. {
        ("time.weeks", (days / 7.).round())
    } else {
        return month_day(ts, assets::language(prefs));
    };
    assets::text(prefs, key).replace("{n}", &format!("{n:.0}"))
}
#[cfg(windows)]
fn month_day(ts: i64, language: &'static str) -> String {
    use windows::{
        Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx},
        core::PCWSTR,
    };
    thread_local! {static DATES:std::cell::RefCell<HashMap<(i64,&'static str),String>>=Default::default();}
    DATES.with_borrow_mut(|cache| {
        if let Some(date) = cache.get(&(ts, language)) {
            return date.clone();
        }
        let Some(date) = crate::tool_log::local_time(ts) else {
            return String::new();
        };
        let (locale, format) = match language {
            "zh" => ("zh-CN", "M月d日"),
            "zh-Hant" => ("zh-TW", "M月d日"),
            "ja" => ("ja-JP", "M月d日"),
            "ko" => ("ko-KR", "M월 d일"),
            "de" => ("de-DE", "d. MMM"),
            "fr" => ("fr-FR", "d MMM"),
            "es" => ("es-ES", "d MMM"),
            _ => ("en-US", "MMM d"),
        };
        let locale: Vec<_> = locale.encode_utf16().chain(Some(0)).collect();
        let format: Vec<_> = format.encode_utf16().chain(Some(0)).collect();
        let mut output = [0u16; 80];
        let count = unsafe {
            GetDateFormatEx(
                PCWSTR(locale.as_ptr()),
                ENUM_DATE_FORMATS_FLAGS(0),
                Some(&date),
                PCWSTR(format.as_ptr()),
                Some(&mut output),
                None,
            )
        };
        let date = if count > 1 {
            String::from_utf16_lossy(&output[..count as usize - 1])
        } else {
            String::new()
        };
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert((ts, language), date.clone());
        date
    })
}

#[cfg(not(windows))]
fn month_day(ts: i64, _language: &'static str) -> String {
    let Ok(timestamp) = jiff::Timestamp::from_millisecond(ts) else {
        return String::new();
    };
    let date = timestamp.to_zoned(jiff::tz::TimeZone::system()).date();
    format!("{:02}-{:02}", date.month(), date.day())
}

impl Conversation {
    /// The child session that comes first: one that needs the user, or else one that works. How each
    /// of them fares is at the step that started it.
    pub(crate) fn child_in_hand(&self) -> Option<&arco_proto::ThreadSummary> {
        use crate::sidebar::model::{Mark, mark};
        let catalogue = &self.product.catalogue;
        let children = catalogue.delegated.get(&self.selected)?.iter();
        let children = children.filter_map(|id| self.catalog.get(*catalogue.ids.get(id)?));
        let ranked = children
            .filter(|child| !child.archived)
            .filter_map(|child| {
                let mark = mark(child, &self.product.prefs).filter(|mark| *mark != Mark::Unread)?;
                // The newest of several, by its start.
                let started = std::cmp::Reverse(child.created_at);
                Some(((mark, started, &child.id), child))
            });
        let first = ranked.min_by_key(|(rank, _)| *rank);
        first.map(|(_, child)| child)
    }

    pub(crate) fn stop_child(&mut self, id: &str) {
        if self.product.connected {
            self.action("threads.interrupt", json!({"threadId": id}));
        }
    }
    pub(crate) fn child_earlier(&mut self) {
        if !self.product.connected {
            return;
        }
        if self.child.list.is_some() {
            self.child_directory_page();
        } else if self.child.has_more
            && !self.child.loading
            && self.child.ready_to_send()
            && let Some(before) = self.child.history_before
        {
            self.request_child_page(before);
        }
    }
    fn request_child_page(&mut self, before: u64) {
        self.child.loading = true;
        self.child.clear_error(ErrorKind::History);
        self.rpc(
            "threads.items",
            json!({
                "threadId": self.child.id, "before": before,
                "limit": crate::backend::EARLIER_PAGE_LIMIT,
                "snapshotSeq": self.child.snapshot_seq, "deferTerminalOutput": true
            }),
            Pending::Child {
                epoch: self.child.epoch,
                read: Read::Earlier,
            },
        );
    }
    pub(crate) fn child_sheet(&mut self, ui: &mut Ui<'_>) {
        if self.product.workflows.popup.is_some() {
            self.workflow_session_dialog(ui);
            return;
        }
        // The original child drawer uses the window breakpoint, independent of the workspace.
        let narrow = ui.window_size().0 < 768.;
        if self.panel_picker
            || !self.child.visible()
            || !narrow
            || self.side_open()
            || self.product.settings_page.is_some()
        {
            ui.close_dialog("child-inspector");
            self.child.sheet_opened = false;
            return;
        }
        if !self.child.sheet_opened {
            #[cfg(windows)]
            self.cancel_voice();
            ui.open_dialog("child-inspector");
            self.child.sheet_opened = true;
        }
        let width = ui.window_size().0.min(512.);
        ui.sheet("child-inspector")
            .title(assets::t("drawer.child"))
            .edge_to_edge()
            .size(width)
            .children(|ui| self.child_ui(ui));
        if !self.child.visible() {
            ui.close_dialog("child-inspector");
        } else if !ui.is_dialog_open("child-inspector") {
            self.close_child();
        }
    }
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;

#[path = "child/directory.rs"]
pub(crate) mod directory;
#[path = "child/drawer.rs"]
mod drawer;
#[path = "child/requests.rs"]
mod requests;
