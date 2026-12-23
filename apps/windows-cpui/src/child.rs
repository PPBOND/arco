use crate::{
    Conversation, PaintAction,
    application::{Pending, ToolLoad},
    assets,
    timeline::Timeline,
    timeline_view, work_log, work_projection,
};
use arco_proto::{
    ThreadEvent, ThreadStatus, ToolCall, ToolStatus,
    rpc::{ThreadItemsResult, ThreadOpenResult},
};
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
    pub sheet_opened: bool,
    pub(crate) queued: usize,
    options: Vec<arco_proto::ConfigOption>,
    opening: bool,
    preparing: bool,
    replaying: bool,
    loading: bool,
    has_more: bool,
    seq: u64,
    snapshot_seq: u64,
    history_before: Option<u64>,
    pending: Vec<(u64, ThreadEvent, usize)>,
    pending_bytes: usize,
    resync: bool,
    directory: Directory,
    directory_started: u64,
    cursor: Option<String>,
    bookmark: Option<(u64, usize, f32)>,
    restore: Option<(u64, usize, f32)>,
    pinned: Option<((u64, usize, f32), u8)>,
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
    pub(crate) fn ready_to_send(&self) -> bool {
        !self.id.is_empty()
            && !self.opening
            && !self.preparing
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
    pub fn visible(&self) -> bool {
        !self.id.is_empty() || self.list.is_some()
    }
    fn event(&mut self, seq: u64, event: ThreadEvent) -> bool {
        if (self.opening || self.preparing) && !self.replaying {
            if self.resync {
                return false;
            }
            use crate::history_load::{PENDING_BYTES, PENDING_EVENTS, event_bytes};
            let bytes = event_bytes(&event);
            if self.pending.len() >= PENDING_EVENTS
                || bytes.is_none_or(|n| self.pending_bytes.saturating_add(n) > PENDING_BYTES)
            {
                self.pending.clear();
                self.pending_bytes = 0;
                self.resync = true;
                return false;
            }
            let bytes = bytes.unwrap();
            self.pending_bytes += bytes;
            self.pending.push((seq, event, bytes));
            return false;
        }
        if seq <= self.seq {
            return false;
        }
        if seq != self.seq + 1 {
            return true;
        }
        self.seq = seq;
        if self.pinned.is_none() {
            self.pinned = self.bookmark.map(|bookmark| (bookmark, 2));
        }
        match event {
            ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
                self.timeline.set_live(item)
            }
            ThreadEvent::TextDelta { item_id, delta } => self.timeline.receive(&item_id, &delta),
            ThreadEvent::Options { options } => self.options = options,
            ThreadEvent::Queue { messages } => self.queued = messages.len(),
            _ => {}
        }
        false
    }
}

pub(crate) enum Navigation {
    Open(String),
    Preview(String),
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
    calls: HashMap<String, (u64, String)>,
    call_revision: Option<(u64, u64)>,
    revision: Option<(u64, u64, u64)>,
}
impl Directory {
    fn refresh(
        &mut self,
        parent: &str,
        (clock, generation): (u64, u64),
        started: u64,
        changes: &HashMap<String, u64>,
        catalog: &[arco_proto::ThreadSummary],
        timeline: &Timeline,
    ) {
        let revision = (clock, generation, timeline.tool_revision);
        if self.revision == Some(revision) {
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
        children.sort_by_key(|t| t.created_at.unwrap_or(t.updated_at));
        self.children = children.into_iter().map(|t| t.id.clone()).collect();
        self.refresh_calls(timeline, generation);
        self.revision = Some(revision);
    }

    fn refresh_calls(&mut self, timeline: &Timeline, generation: u64) {
        let revision = (generation, timeline.tool_revision);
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

pub(crate) fn is_spawn(call: &ToolCall) -> bool {
    call.kind == arco_proto::ToolKind::Agent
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
    // Stopping the parent ends its wait. The child that Arco hosts goes on.
    let hosted = call.is_some_and(|c| c.name.as_deref() == Some(arco_proto::START_CHILD_TOOL));
    if hosted && let Some(own) = status.and_then(Outcome::of).filter(|own| own.unfinished()) {
        return Some(own);
    }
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
pub(crate) fn reported_status(thread: &arco_proto::ThreadSummary) -> Option<ThreadStatus> {
    (thread.live || thread.can_accept_direct_input.is_some() || thread.status != ThreadStatus::Idle)
        .then_some(thread.status)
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
    status: Option<ThreadStatus>,
    call: Option<&ToolCall>,
    running: bool,
    activity: Option<Outcome>,
) -> Option<&'static str> {
    let outcome = resolved_outcome(status, call, running, activity)?;
    draw_outcome(ui, outcome, call, false)
}

/// `still` for a session that runs while its parent's own mark moves beside it.
pub(crate) fn draw_outcome(
    ui: &mut Ui<'_>,
    outcome: Outcome,
    call: Option<&ToolCall>,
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
    let (icon, token, label) = match outcome {
        Outcome::Failed => ("circle-alert", "error", assets::t("item.launchFailed")),
        Outcome::ChildError => ("circle-alert", "error", assets::t("item.failed")),
        Outcome::Cancelled => ("ban", "mutedForeground", assets::t("item.stop.cancelled")),
        Outcome::Waiting => (
            "hand",
            "warningForeground",
            assets::t("status.awaiting_input"),
        ),
        Outcome::Completed => ("circle-check", "success", assets::t("notify.finished")),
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
    ui.image(&image).size(14., 14.).aria_label(label);
    Some(description)
}

/// What Arco's own child tools do. The one that starts a child shows its task instead.
pub(crate) fn tool_title(name: Option<&str>) -> Option<&'static str> {
    Some(assets::t(match name? {
        arco_proto::READ_CHILD_TOOL => "item.readChild",
        arco_proto::MESSAGE_CHILD_TOOL => "item.messageChild",
        arco_proto::STOP_CHILD_TOOL => "item.stopChild",
        _ => return None,
    }))
}

/// A run outside Arco that ended at a tool nobody could approve. Its history shows the refused
/// tool, but not that the session can go on from there.
pub(crate) fn refused(thread: &arco_proto::ThreadSummary) -> bool {
    thread.source == arco_proto::ThreadSource::Exec
        && thread.status == ThreadStatus::Error
        && !thread.live
        && thread.unseen_failure_id.is_none()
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
    ts.to_string()
}

impl Conversation {
    pub(crate) fn child_earlier(&mut self) {
        if self.child.list.is_some() {
            self.child_directory_page();
        } else if !self.child.loading
            && !self.child.opening
            && !self.child.preparing
            && let Some(before) = self.child.history_before
        {
            self.child.loading = true;
            self.child.clear_error(ErrorKind::History);
            self.rpc("threads.items",json!({"threadId":self.child.id,"before":before,"limit":200,"snapshotSeq":self.child.snapshot_seq,"deferTerminalOutput":true}),Pending::Child{epoch:self.child.epoch,read:Read::Earlier});
        }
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

#[path = "child/drawer.rs"]
mod drawer;
#[path = "child/requests.rs"]
mod requests;
