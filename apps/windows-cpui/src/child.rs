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
    pub list: Option<String>,
    pub sheet_opened: bool,
    opening: bool,
    preparing: bool,
    replaying: bool,
    loading: bool,
    has_more: bool,
    seq: u64,
    snapshot_seq: u64,
    history_before: Option<u64>,
    pending: Vec<(u64, ThreadEvent)>,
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
#[derive(PartialEq, Eq)]
enum ErrorKind {
    Open,
    History,
    Directory,
    Response(String),
}
impl State {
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
            struct Bytes(usize);
            impl std::io::Write for Bytes {
                fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                    self.0 = self.0.saturating_add(bytes.len());
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut bytes = Bytes(0);
            let _ = serde_json::to_writer(&mut bytes, &event);
            self.pending_bytes = self.pending_bytes.saturating_add(bytes.0);
            if self.pending.len() >= 512 || self.pending_bytes > 4 * 1024 * 1024 {
                self.pending.clear();
                self.pending_bytes = 0;
                self.resync = true;
                return false;
            }
            self.pending.push((seq, event));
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
            ThreadEvent::TextDelta { item_id, delta } => self.timeline.delta(&item_id, &delta),
            _ => {}
        }
        false
    }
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
    revision: Option<(u64, u64, u64)>,
}
impl Directory {
    fn refresh(
        &mut self,
        parent: &str,
        clock: u64,
        generation: u64,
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
        self.revision = Some(revision);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Failed,
    ChildError,
    Cancelled,
    Running,
    Completed,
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
    } else if running
        || matches!(
            status,
            Some(ThreadStatus::Running | ThreadStatus::AwaitingInput)
        )
    {
        Some(Outcome::Running)
    } else if call.is_some_and(|c| c.status == ToolStatus::Completed) {
        Some(Outcome::Completed)
    } else {
        None
    }
}
pub(crate) fn outcome_icon(
    ui: &mut Ui<'_>,
    status: Option<ThreadStatus>,
    call: Option<&ToolCall>,
    running: bool,
) {
    let Some(outcome) = outcome(status, call, running) else {
        return;
    };
    if outcome == Outcome::Running {
        let mut theme = ui.theme();
        theme.muted_foreground = crate::work_header::token("infoForeground");
        ui.with_theme(theme, |ui| {
            ui.spinner().size(14.);
        });
        return;
    }
    let (icon, token, label) = match outcome {
        Outcome::Failed => ("circle-alert", "error", assets::t("item.launchFailed")),
        Outcome::ChildError => ("circle-alert", "error", assets::t("item.failed")),
        Outcome::Cancelled => ("ban", "mutedForeground", assets::t("item.stop.cancelled")),
        Outcome::Completed => ("circle-check", "success", assets::t("notify.finished")),
        Outcome::Running => unreachable!(),
    };
    let mut label = label.to_owned();
    if outcome == Outcome::Failed
        && let Some(code) = call.and_then(|c| {
            c.content.iter().find_map(|c| match c {
                arco_proto::ToolContent::Terminal { exit_code, .. } => *exit_code,
                _ => None,
            })
        })
    {
        label.push_str(" · ");
        label.push_str(&assets::t("item.exitCode").replace("{code}", &code.to_string()));
    }
    let image = assets::icon_color_at(ui, icon, false, crate::work_header::token(token), 14.);
    ui.image(&image).size(14., 14.).aria_label(label);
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
    pub(crate) fn close_child(&mut self) {
        self.history.cancel(crate::history_load::Lane::Child);
        self.child = State {
            epoch: self.child.epoch + 1,
            ..Default::default()
        };
        self.sync_subscriptions();
    }
    pub(crate) fn open_child(&mut self, id: String, from_parent: Option<String>) {
        if id == self.selected {
            return;
        }
        if self.child.id == id {
            return;
        }
        self.close_child();
        self.recent
            .mark_dirty(&id, crate::hot_sessions::DirtyReason::Resync);
        self.workspace.open = false;
        self.child.id = id;
        self.child.from_parent = from_parent;
        self.reload_child();
    }
    pub(crate) fn reload_child(&mut self) {
        self.history.cancel(crate::history_load::Lane::Child);
        if let Some(parent) = self.child.list.clone() {
            self.open_children(parent);
            return;
        }
        if self.child.id.is_empty() {
            return;
        }
        let epoch = self.child.epoch + 1;
        let bookmark = self.child.restore.or(self.child.bookmark);
        let disclosures = std::mem::take(&mut self.child.disclosures);
        self.child = State {
            epoch,
            id: self.child.id.clone(),
            from_parent: self.child.from_parent.clone(),
            opening: true,
            restore: bookmark,
            bookmark,
            disclosures,
            sheet_opened: self.child.sheet_opened,
            ..Default::default()
        };
        self.child.timeline.inline_requests = true;
        self.sync_subscriptions();
        self.rpc(
            "threads.open",
            json!({"threadId":self.child.id,"limit":crate::backend::OPEN_PAGE_LIMIT,"deferTerminalOutput":true}),
            Pending::Child {
                epoch,
                read: Read::Open,
            },
        );
    }
    pub(crate) fn open_children(&mut self, parent: String) {
        self.close_child();
        self.workspace.open = false;
        self.child.list = Some(parent.clone());
        self.child.directory_started = self.product.catalog_clock;
        self.child_directory_page();
    }
    fn child_directory_page(&mut self) {
        let Some(parent) = self.child.list.clone() else {
            return;
        };
        if self.child.loading {
            return;
        }
        self.child.loading = true;
        self.child.clear_error(ErrorKind::Directory);
        self.rpc("threads.list",json!({"parentId":parent,"includeChildren":true,"includeInternal":true,"includeArchived":true,"limit":200,"cursor":self.child.cursor}),Pending::Child{epoch:self.child.epoch,read:Read::Directory{started:self.product.catalog_clock}});
    }
    pub(crate) fn child_event(&mut self, seq: u64, event: ThreadEvent) {
        if ((!self.child.opening && !self.child.preparing) || self.child.replaying)
            && seq <= self.child.seq
        {
            return;
        }
        if (self.child.opening || self.child.preparing) && !self.child.replaying {
            self.child.event(seq, event);
            return;
        }
        if seq != self.child.seq + 1 {
            self.reload_child();
            return;
        }
        if let ThreadEvent::Summary { thread } = &event {
            self.upsert(vec![thread.clone()]);
        }
        if let ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } = &event {
            if let arco_proto::ItemKind::Request(request) = &item.kind
                && request.resolution.is_some()
            {
                self.child
                    .clear_error(ErrorKind::Response(request.request_id.clone()));
                self.product
                    .question_drafts
                    .remove(&(self.child.id.clone(), item.id.clone()));
            }
        }
        if self.child.event(seq, event) {
            self.reload_child();
        }
    }
    pub(crate) fn child_reply(&mut self, epoch: u64, read: Read, value: Value) {
        if epoch != self.child.epoch || !self.child.visible() {
            return;
        }
        match read {
            Read::Respond { id } => {
                self.child.responding.remove(&id);
                self.child.clear_error(ErrorKind::Response(id));
            }
            Read::Directory { started } => {
                self.child.loading = false;
                match serde_json::from_value::<arco_proto::rpc::ThreadsListResult>(value) {
                    Ok(page) => {
                        self.child.clear_error(ErrorKind::Directory);
                        for thread in &page.threads {
                            self.child.directory.members.insert(thread.id.clone());
                        }
                        self.child.cursor = page.next_cursor;
                        self.upsert_page(page.threads, started);
                        self.child.directory.revision = None;
                    }
                    Err(error) => self.child.fail(ErrorKind::Directory, error.to_string()),
                }
            }
            Read::Open => match serde_json::from_value::<ThreadOpenResult>(value) {
                Ok(open) => {
                    if self.child.resync {
                        self.reload_child();
                        return;
                    }
                    self.upsert(vec![open.thread]);
                    self.child.preparing = true;
                    self.child.seq = open.seq;
                    self.child.snapshot_seq = open.seq;
                    self.child.history_before = open.items.iter().map(|item| item.ordinal).min();
                    self.child.has_more = open.has_more;
                    self.start_child_history(epoch, crate::history_load::Kind::Open, open.items);
                }
                Err(error) => self.child_rejected(epoch, Read::Open, "decode", error.to_string()),
            },
            Read::Earlier => {
                self.child.pinned = self.child.bookmark.map(|bookmark| (bookmark, 2));
                match serde_json::from_value::<ThreadItemsResult>(value) {
                    Ok(page) => {
                        self.child.clear_error(ErrorKind::History);
                        if let Some(before) = page.items.iter().map(|item| item.ordinal).min() {
                            self.child.history_before = Some(before);
                        }
                        self.child.has_more = page.has_more && !page.items.is_empty();
                        self.child.preparing = true;
                        self.start_child_history(
                            epoch,
                            crate::history_load::Kind::Earlier,
                            page.items,
                        );
                    }
                    Err(error) => {
                        self.child.loading = false;
                        self.child.fail(ErrorKind::History, error.to_string());
                    }
                }
            }
            Read::Tool {
                id,
                ordinal,
                revision,
            } => {
                if self
                    .child
                    .timeline
                    .tools
                    .get(&id)
                    .is_none_or(|tool| tool.revision != revision)
                {
                    self.child.loads.insert(
                        id,
                        ToolLoad::Failed(
                            "Tool output changed. Retry reading the current output.".into(),
                        ),
                    );
                    return;
                }
                match serde_json::from_value::<ThreadItemsResult>(value) {
                    Ok(page) => {
                        if let Some(item) = page.items.into_iter().find(|item| {
                            item.id == id
                                && item.ordinal == ordinal
                                && matches!(item.kind, arco_proto::ItemKind::ToolCall(_))
                        }) {
                            self.child_set_item(item);
                            self.child.loads.remove(&id);
                        } else {
                            self.child.loads.insert(
                                id,
                                ToolLoad::Failed(
                                    "Tool output no longer matches this history snapshot.".into(),
                                ),
                            );
                        }
                    }
                    Err(error) => {
                        self.child
                            .loads
                            .insert(id, ToolLoad::Failed(error.to_string()));
                    }
                }
            }
        }
    }
    pub(crate) fn child_rejected(&mut self, epoch: u64, read: Read, code: &str, message: String) {
        if epoch != self.child.epoch || !self.child.visible() {
            return;
        }
        if code == "history_changed" {
            self.reload_child();
            return;
        }
        match read {
            Read::Tool { id, .. } => {
                self.child.loads.insert(id, ToolLoad::Failed(message));
            }
            Read::Respond { id } => {
                self.child.responding.remove(&id);
                self.child.fail(ErrorKind::Response(id), message);
            }
            Read::Earlier => {
                self.history.cancel(crate::history_load::Lane::Child);
                self.child.preparing = false;
                self.child.loading = false;
                self.child.fail(ErrorKind::History, message);
            }
            Read::Directory { .. } => {
                self.child.loading = false;
                self.child.fail(ErrorKind::Directory, message);
            }
            Read::Open => {
                self.history.cancel(crate::history_load::Lane::Child);
                self.child.preparing = false;
                self.child.opening = false;
                self.child.pending.clear();
                self.child.pending_bytes = 0;
                self.child.resync = false;
                self.child.fail(ErrorKind::Open, message);
            }
        }
    }
    fn child_set_item(&mut self, item: arco_proto::Item) {
        if let arco_proto::ItemKind::Request(request) = &item.kind
            && request.resolution.is_some()
        {
            self.child
                .clear_error(ErrorKind::Response(request.request_id.clone()));
            self.product
                .question_drafts
                .remove(&(self.child.id.clone(), item.id.clone()));
        }
        self.child.timeline.set(item);
    }
    pub(crate) fn child_set_prepared(
        &mut self,
        item: arco_proto::Item,
        prepared: crate::timeline::Prepared,
    ) {
        if let arco_proto::ItemKind::Request(request) = &item.kind
            && request.resolution.is_some()
        {
            self.child
                .clear_error(ErrorKind::Response(request.request_id.clone()));
            self.product
                .question_drafts
                .remove(&(self.child.id.clone(), item.id.clone()));
        }
        self.child.timeline.set_history(item, prepared);
    }
    pub(crate) fn child_apply_history_item(
        &mut self,
        seq: Option<u64>,
        item: arco_proto::Item,
        prepared: crate::timeline::Prepared,
    ) {
        if let Some(seq) = seq {
            if seq <= self.child.seq {
                return;
            }
            if seq != self.child.seq + 1 {
                self.reload_child();
                return;
            }
            self.child.seq = seq;
            if self.child.pinned.is_none() {
                self.child.pinned = self.child.bookmark.map(|bookmark| (bookmark, 2));
            }
        }
        self.child_set_prepared(item, prepared);
    }
    pub(crate) fn child_history_current(&mut self, epoch: u64) -> bool {
        if epoch != self.child.epoch || !self.child.visible() {
            return false;
        }
        if self.child.resync {
            self.reload_child();
            return false;
        }
        true
    }
    pub(crate) fn take_child_history_events(&mut self) -> Vec<(u64, ThreadEvent)> {
        self.child.pending_bytes = 0;
        std::mem::take(&mut self.child.pending)
    }
    pub(crate) fn replay_child_history_event(&mut self, seq: u64, event: ThreadEvent) {
        let epoch = self.child.epoch;
        self.child.replaying = true;
        self.child_event(seq, event);
        if self.child.epoch == epoch {
            self.child.replaying = false;
        }
    }
    pub(crate) fn child_history_finished(&mut self, kind: crate::history_load::Kind) {
        self.child.preparing = false;
        if kind == crate::history_load::Kind::Open {
            self.child.opening = false;
            self.child.clear_error(ErrorKind::Open);
        } else {
            self.child.loading = false;
        }
    }
    pub(crate) fn child_history_failed(&mut self, kind: crate::history_load::Kind, error: String) {
        self.child.preparing = false;
        self.child.loading = false;
        if kind == crate::history_load::Kind::Open {
            self.child.opening = false;
            self.child.pending.clear();
            self.child.pending_bytes = 0;
            self.child.fail(ErrorKind::Open, error);
        } else {
            self.reload_child();
            self.status = error;
        }
    }
    #[cfg(test)]
    pub(crate) fn child_history_timeline(&self) -> &Timeline {
        &self.child.timeline
    }
    pub(crate) fn poll_child_final(&mut self, waker: &cpui::Waker) -> bool {
        self.child.timeline.poll_final_messages(waker)
    }
    pub(crate) fn child_ui(&mut self, ui: &mut Ui<'_>) {
        let mut close = false;
        let mut back = false;
        let mut full = false;
        let mut navigate = None;
        let mut older = false;
        let mut retry = false;
        let mut requests = Vec::new();
        let mut editor = None;
        let mut link = None;
        let mut toggle = None;
        let mut responses = Vec::new();
        let id = self.child.id.clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as i64;
        let summary = self
            .product
            .catalog_ids
            .get(&id)
            .and_then(|&at| self.catalog.get(at));
        let cwd = summary
            .and_then(|thread| thread.cwd.clone())
            .unwrap_or_default();
        if let Some(parent) = &self.child.list {
            self.child.directory.refresh(
                parent,
                self.product.catalog_clock,
                self.generation,
                self.child.directory_started,
                &self.product.catalog_changes,
                &self.catalog,
                &self.timeline,
            );
        }
        ui.column().fill().gap(0).children(|ui| {
            // Web: the child list header is `ps-4`; a single session's is `ps-2` with the back
            // button or an 8px spacer before the agent icon.
            ui.row()
                .w_fill()
                .h(48)
                .pl(if self.child.list.is_some() { 16 } else { 8 })
                .pr(crate::chrome::CAPTION_WIDTH)
                .gap(8)
                .items_center()
                .drag_window()
                .children(|ui| {
                    if self.child.from_parent.is_some() {
                        back = assets::button(ui, "arrow-left", assets::t("drawer.backToList"));
                    } else if self.child.list.is_none() {
                        ui.row().w(8).children(|_| {});
                    }
                    let agent = summary
                        .map(|t| t.agent_id.as_str())
                        .unwrap_or_else(|| id.split(':').next().unwrap_or("codex"));
                    let image = assets::icon_color_at(
                        ui,
                        if self.child.list.is_some() {
                            "corner-down-right"
                        } else {
                            agent
                        },
                        self.child.list.is_none(),
                        ui.theme().muted_foreground,
                        16.,
                    );
                    ui.image(&image).size(16, 16);
                    let title = self
                        .child
                        .list
                        .as_ref()
                        .map(|parent| {
                            assets::t("drawer.children").replace(
                                "{n}",
                                &self
                                    .child
                                    .directory
                                    .children
                                    .len()
                                    .max(
                                        self.product
                                            .catalog_ids
                                            .get(parent)
                                            .and_then(|&at| self.catalog.get(at))
                                            .map_or(0, |parent| parent.child_count as usize),
                                    )
                                    .to_string(),
                            )
                        })
                        .unwrap_or_else(|| {
                            summary
                                .map(|t| crate::single_line(&t.title))
                                .unwrap_or_else(|| assets::t("drawer.child").into())
                        });
                    ui.text(title)
                        .w_fill()
                        .truncate()
                        .font_medium()
                        .text_size(14.);
                    if summary.is_some_and(|t| t.status == ThreadStatus::Running) {
                        ui.spinner().size(14.);
                    }
                    if self.child.list.is_none() {
                        let icon = assets::icon_color_at(
                            ui,
                            "external-link",
                            false,
                            ui.theme().muted_foreground,
                            14.,
                        );
                        // Web `size="xs" variant="ghost-muted"`: 24px, muted, `bg-accent` hover.
                        let mut theme = ui.theme();
                        theme.control_height_sm = 24.;
                        theme.font_size_sm = 12.;
                        theme.radius = theme.radius_sm;
                        theme.spacing = 5.6;
                        theme.foreground = theme.muted_foreground;
                        theme.muted = assets::color(&assets::current_palette()["accent"]);
                        full = ui.with_theme(theme, |ui| {
                            ui.button(assets::t("drawer.openFull"))
                                .icon(&icon)
                                .icon_size(14.)
                                .small()
                                .ghost()
                                .clicked()
                        });
                    }
                    close = assets::button(ui, "x", assets::t("common.close"));
                });
            ui.separator();
            if !self.child.error.is_empty() {
                ui.text(&self.child.error).selectable();
                retry = ui
                    .button(assets::t("common.retry"))
                    .ghost()
                    .disabled(!self.product.connected)
                    .clicked();
            }
            if let Some(parent) = &self.child.list {
                ui.request_repaint_after(std::time::Duration::from_secs(30));
                let parent = parent.clone();
                self.child.directory.refresh(
                    &parent,
                    self.product.catalog_clock,
                    self.generation,
                    self.child.directory_started,
                    &self.product.catalog_changes,
                    &self.catalog,
                    &self.timeline,
                );
                let directory = &self.child.directory;
                let loading = self.child.loading;
                let more = self.child.cursor.is_some();
                let count = directory.children.len();
                ui.list(count + 1)
                    .estimated_row_height(40)
                    .fill()
                    .row_key(|at| {
                        directory
                            .children
                            .get(at)
                            .map(String::as_str)
                            .unwrap_or("footer")
                    })
                    .show(|ui, at| {
                        ui.column().w_fill().px(8).children(|ui| {
                            if at == count {
                                if loading {
                                    ui.spinner();
                                } else if more {
                                    older = ui
                                        .button(assets::t("sidebar.loadOlder"))
                                        .ghost()
                                        .disabled(!self.product.connected)
                                        .clicked();
                                } else if count == 0 {
                                    // Web: `px-2 py-6 text-center text-sm` muted.
                                    ui.row().w_fill().px(8).py(24).children(|ui| {
                                        ui.text(assets::t("drawer.noChildren"))
                                            .muted()
                                            .text_align(cpui::Align::Center)
                                            .w_fill();
                                    });
                                }
                                return;
                            }
                            let child =
                                &self.catalog[self.product.catalog_ids[&directory.children[at]]];
                            let call = directory.calls.get(&child.id).and_then(|(ordinal, id)| {
                                self.timeline.tools.get(id).map(|tool| (*ordinal, tool))
                            });
                            let running = call.is_some_and(|(ordinal, tool)| {
                                work_log::is_running(
                                    tool.call.status,
                                    ordinal,
                                    work_log::cutoff(
                                        self.product.thread.as_ref(),
                                        self.timeline.last_end,
                                    ),
                                )
                            });
                            if ui
                                .action_row(&child.title, None, |ui, response| {
                                    let theme = ui.theme();
                                    ui.row()
                                        .w_fill()
                                        .h(40)
                                        .px(8)
                                        .gap(10)
                                        .items_center()
                                        .rounded(6)
                                        .bg(if response.hovered() {
                                            assets::color(&assets::current_palette()["accent"])
                                                .alpha(0.6)
                                        } else {
                                            theme.background
                                        })
                                        .children(|ui| {
                                            let image = assets::icon_color_at(
                                                ui,
                                                &child.agent_id,
                                                true,
                                                ui.theme().muted_foreground,
                                                16.,
                                            );
                                            ui.image(&image).size(16, 16);
                                            ui.text(&child.title)
                                                .text_size(14.)
                                                .w_fill()
                                                .truncate();
                                            if let Some(link) = &child.parent
                                                && link.call_id.is_none()
                                            {
                                                ui.text(assets::t(match link.confidence {
                                                    arco_proto::LinkConfidence::Exact => {
                                                        "drawer.link.exact"
                                                    }
                                                    arco_proto::LinkConfidence::Prompt => {
                                                        "drawer.link.prompt"
                                                    }
                                                    arco_proto::LinkConfidence::Heuristic => {
                                                        "drawer.link.heuristic"
                                                    }
                                                }))
                                                .text_size(11.)
                                                .text_color(theme.muted_foreground.alpha(0.8));
                                            }
                                            outcome_icon(
                                                ui,
                                                Some(child.status),
                                                call.map(|(_, tool)| &tool.call),
                                                running,
                                            );
                                            ui.text(relative_time(
                                                child.updated_at,
                                                now,
                                                &self.product.prefs,
                                            ))
                                            .w(32.)
                                            .text_size(12.)
                                            .tabular_nums(true)
                                            .muted();
                                        });
                                })
                                .clicked()
                            {
                                navigate = Some(child.id.clone());
                            }
                        });
                    });
                return;
            }
            if self.child.opening {
                ui.spinner();
            }
            let group = id.as_str();
            let epoch = self.child.epoch;
            let child = &mut self.child;
            child
                .timeline
                .projection
                .set_running(work_projection::running(summary));
            ui.global_key(("child-timeline", epoch, group), |ui| {
                let projection = &child.timeline.projection;
                let actions = &child.timeline.actions;
                let rows = &child.timeline.rows;
                let caps = crate::history_actions::Caps {
                    running: work_projection::running(summary),
                    ..Default::default()
                };
                let mut view = timeline_view::View {
                    projection,
                    requests: &child.timeline.requests,
                    forms: &mut self.product.question_drafts,
                    responses: &mut responses,
                    responding: Some(&child.responding),
                    rows: &child.timeline.rows,
                    thoughts: &mut child.timeline.thoughts,
                    thought_rows: &child.timeline.thought_rows,
                    folds: &mut child.timeline.user_folds,
                    tools: work_log::Tools {
                        tools: &mut child.timeline.tools,
                        rows: &child.timeline.tool_rows,
                        disclosures: &mut child.disclosures,
                        loads: &mut child.loads,
                        requests: &mut requests,
                        selected: group,
                        connected: self.product.connected,
                        cwd: &cwd,
                        wrap: self.product.prefs["codeWrap"] != false,
                        open_file: &mut editor,
                        catalog: &self.catalog,
                        catalog_ids: &self.product.catalog_ids,
                        navigate: &mut navigate,
                        active_child: None,
                        agents: &self.product.agents,
                        unobserved_before: work_log::cutoff(summary, child.timeline.last_end),
                    },
                    math: &mut self.math,
                    images: &mut self.inline_images,
                    cwd: &cwd,
                    group,
                };
                let more = child.has_more as usize;
                let busy = child.loading || child.opening || child.preparing;
                let list = ui
                    .list(projection.len() + more)
                    .estimated_row_height(40)
                    .fill()
                    .stick_to_end()
                    .row_key(|at| {
                        if at < more {
                            (0, 0, 0)
                        } else {
                            projection.at(at - more).unwrap().key()
                        }
                    })
                    .show(|ui, at| {
                        if at < more {
                            crate::history_load::older_row(ui, busy);
                            return;
                        }
                        ui.column().w_fill().children(|ui| {
                            let visible = projection.at(at - more).unwrap();
                            let (paint, body) =
                                view.row_with_response(ui, visible, 0., &mut toggle);
                            if let Some(action) = paint {
                                match action {
                                    PaintAction::Picture(picture) => {
                                        self.viewer.open(ui, picture);
                                    }
                                    PaintAction::Link(target) => link = Some(target),
                                }
                            }
                            if let work_projection::Visible::Item { ordinal, part, .. } = visible {
                                let position = crate::timeline::raw_position(rows, ordinal, part);
                                if rows
                                    .get(position + 1)
                                    .is_none_or(|next| next.ordinal != ordinal)
                                {
                                    let _ = crate::history_actions::row_with_message(
                                        ui,
                                        actions,
                                        projection,
                                        ordinal,
                                        child.has_more,
                                        &caps,
                                        0.,
                                        &body,
                                    );
                                }
                            }
                            if at + 1 == projection.len() + more {
                                ui.column().h(32).children(|_| {});
                            }
                        });
                    });
                if ui.input().scroll != 0. || ui.input().pressed {
                    child.pinned = None;
                }
                let (top, _) = ui.top_row(&list);
                let input = ui.input();
                let scrolling =
                    input.scroll < 0. || input.down || input.touch_scroll || !input.keys.is_empty();
                let wheel_at_top = top <= more + 1 && list.hovered() && input.scroll < 0.;
                let metrics = ui
                    .scroll_metrics(&list)
                    .map(|metrics| (metrics.offset, metrics.viewport));
                let upward = child.upward.reached(
                    child.epoch,
                    metrics,
                    scrolling,
                    std::time::Instant::now(),
                );
                older |=
                    child.has_more && !busy && self.product.connected && (upward || wheel_at_top);
                if let Some((ordinal, part, y)) = child.restore {
                    if projection.contains(ordinal) || !child.has_more && !child.opening {
                        ui.set_top_row(&list, projection.position(ordinal, part) + more, y);
                        child.restore = None;
                    } else if !child.opening && !child.loading {
                        older = true;
                    }
                } else if let Some(((ordinal, part, y), frames)) = child.pinned {
                    if projection.contains(ordinal) {
                        ui.set_top_row(&list, projection.position(ordinal, part) + more, y);
                    }
                    child.pinned =
                        (frames > 1).then_some(((ordinal, part, y), frames.saturating_sub(1)));
                }
                if child.restore.is_none() {
                    if ui.is_scrolled_to_end(&list) {
                        child.bookmark = None;
                    } else {
                        let (at, y) = ui.top_row(&list);
                        if let Some(visible) = at.checked_sub(more).and_then(|at| projection.at(at))
                        {
                            let (ordinal, part) = visible.anchor();
                            child.bookmark = Some((ordinal, part, y));
                        }
                    }
                }
                let at_end = ui.is_scrolled_to_end(&list);
                let revision = child.timeline.live_revision;
                if at_end || child.seen.0 != child.epoch {
                    child.seen = (child.epoch, revision);
                }
                if !at_end && crate::jump_latest_button(ui, 24., revision > child.seen.1) {
                    child.restore = None;
                    child.pinned = None;
                    child.bookmark = None;
                    ui.scroll_to_end(&list);
                }
            });
            child
                .timeline
                .sync_document_selection(ui, ("conversation", group));
        });
        if close {
            self.close_child();
            return;
        }
        if full {
            self.close_child();
            self.open(id);
            return;
        }
        if back && let Some(parent) = self.child.from_parent.clone() {
            self.open_children(parent);
            return;
        }
        if let Some(next) = navigate {
            let parent = self.child.list.clone();
            self.open_child(next, parent);
            return;
        }
        if retry {
            self.reload_child();
            return;
        }
        if let Some(ordinal) = toggle {
            self.child.timeline.projection.toggle(ordinal);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if let Some((ordinal, part)) = self.child.timeline.user_folds.code.take() {
            self.child.timeline.toggle_code(ordinal, part);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if older {
            self.child_earlier();
        }
        for (id, ordinal, revision) in requests {
            self.rpc(
                "threads.items",
                json!({"threadId":self.child.id,"before":ordinal+1,"limit":1}),
                Pending::Child {
                    epoch: self.child.epoch,
                    read: Read::Tool {
                        id,
                        ordinal,
                        revision,
                    },
                },
            );
        }
        for (request_id, resolution) in responses {
            self.child
                .clear_error(ErrorKind::Response(request_id.clone()));
            self.child.responding.insert(request_id.clone());
            self.rpc(
                "threads.respond",
                json!({"threadId":id,"requestId":request_id,"resolution":resolution}),
                Pending::Child {
                    epoch: self.child.epoch,
                    read: Read::Respond { id: request_id },
                },
            );
        }
        if let Some(link) = link {
            self.open_link_at(&link, cwd.clone());
        }
        if let Some(path) = editor {
            self.action(
                "workspace.openExternal",
                json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
    }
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
        // The original child drawer uses the window breakpoint, independent of the workspace.
        let narrow = ui.window_size().0 < 768.;
        if !self.child.visible() || !narrow || self.product.settings_page.is_some() {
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
