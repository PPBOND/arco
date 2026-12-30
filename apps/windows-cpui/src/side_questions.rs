use std::collections::{HashSet, VecDeque};

use arco_core::SIDE_CHAT_LIMIT;
use arco_proto::{
    AgentKind,
    rpc::{SideChatOptions, ThreadSideQuestionResult},
};
use cpui::Ui;
use serde_json::{Value, json};

use crate::{Conversation, application::Pending, assets, document::Block};

mod recent;
use recent::SavedChat;

const QUEUE_LIMIT: usize = 8;
const ENTRIES_TO_KEEP: usize = 12;
const QUESTION_BYTES: usize = 8 * 1024;
const ANSWER_BYTES: usize = 32 * 1024;
pub(crate) const SPLIT_MIN: f32 = 768.;
pub(crate) const STACK_CHAT_SHARE: f32 = 0.55;

#[derive(Default)]
pub(crate) struct State {
    panel: Option<Box<Panel>>,
    background: VecDeque<Box<Panel>>,
    recent: VecDeque<SavedChat>,
    drafts: std::collections::HashMap<String, String>,
    next: u64,
    share: Option<f32>,
}

/// The side chat beside one conversation of a split window, while another one is in the view.
#[derive(Default)]
pub(crate) struct Shown(Option<Box<Panel>>);

impl Shown {
    pub(crate) fn open(&self) -> bool {
        self.0.is_some()
    }
}

struct Entry {
    id: u64,
    question: String,
    guidance: Vec<String>,
    state: Answer,
    started: std::time::Instant,
    duration: Option<String>,
    blocks: Option<Vec<Block>>,
    preparing: Option<std::sync::mpsc::Receiver<Vec<crate::document::PreparedBlock>>>,
    archived: bool,
}

enum Answer {
    Waiting,
    Text(String),
    Error(String),
    Cancelled,
}

#[derive(Clone, Copy)]
enum Row {
    Archive,
    Current,
    Question(usize),
    Preparing(usize),
    Block(usize, usize),
    Status(usize),
}

struct Queued {
    text: String,
    follow: bool,
    inference: SideChatOptions,
}

#[derive(Clone, Copy)]
enum SideAction {
    Steer,
    SteerQueued,
    Stop,
    StopAndSend,
}

enum Control {
    Steer { text: String, queued: bool },
    Stop,
    Replace,
}

struct Panel {
    chat: u64,
    thread: String,
    previewing: bool,
    requested: bool,
    ended: bool,
    entries: Vec<Entry>,
    rows: Vec<Row>,
    draft: String,
    queue: VecDeque<Queued>,
    paused: bool,
    control: Option<Control>,
    // Owned by this pane only. Clearing, restarting or closing restores inheritance.
    inference: SideChatOptions,
    following: bool,
    focus: bool,
    input: Option<cpui::Response>,
    math: crate::Math,
    images: crate::inline_images::Images,
}

impl Panel {
    fn new(chat: u64, thread: String, entries: Vec<Entry>) -> Self {
        Self {
            chat,
            thread,
            previewing: false,
            requested: false,
            ended: false,
            entries,
            rows: Vec::new(),
            draft: String::new(),
            queue: VecDeque::new(),
            paused: false,
            control: None,
            inference: SideChatOptions::default(),
            following: true,
            focus: true,
            input: None,
            math: Default::default(),
            images: Default::default(),
        }
    }

    fn busy(&self) -> bool {
        self.entries
            .last()
            .is_some_and(|entry| matches!(entry.state, Answer::Waiting))
    }

    fn layout(&mut self) {
        self.rows.clear();
        let archived = self
            .entries
            .iter()
            .take_while(|entry| entry.archived)
            .count();
        if archived > 0 && archived < self.entries.len() {
            self.rows.push(Row::Archive);
        }
        for (index, entry) in self.entries.iter_mut().enumerate() {
            if archived > 0 && index == archived {
                self.rows.push(Row::Current);
            }
            self.rows.push(Row::Question(index));
            if let Answer::Text(text) = &entry.state {
                // Large answers are parsed by the history pool only when they enter the viewport.
                if entry.blocks.is_none() && text.len() < 2048 {
                    entry.blocks = Some(crate::document::markdown(text));
                }
                if let Some(blocks) = &entry.blocks {
                    self.rows
                        .extend((0..blocks.len()).map(|block| Row::Block(index, block)));
                } else {
                    self.rows.push(Row::Preparing(index));
                }
            }
            self.rows.push(Row::Status(index));
        }
    }

    fn archive(&mut self) {
        for entry in &mut self.entries {
            entry.archived = true;
            if matches!(entry.state, Answer::Waiting) {
                entry.state = Answer::Cancelled;
            }
        }
    }

    /// Ends the chat. The question that ended it becomes the draft unless the user already
    /// wrote one. Restarting or reopening later keeps the draft as it is then, and nothing
    /// is resent by itself.
    fn end(&mut self, question: Option<String>) {
        if let Some(question) = question.filter(|_| self.draft.trim().is_empty()) {
            self.draft = question;
        }
        self.ended = true;
        self.control = None;
        self.paused = true;
        self.archive();
    }
}

impl State {
    pub(crate) fn exchange(&mut self, other: &mut Shown) {
        std::mem::swap(&mut self.panel, &mut other.0);
    }

    /// Whether the open conversation has a side chat beside it.
    pub(crate) fn shown(&self) -> bool {
        self.panel.is_some()
    }

    pub(crate) fn background_threads(&self) -> impl Iterator<Item = &String> {
        self.background.iter().map(|panel| &panel.thread)
    }

    fn resume(&mut self, thread: &str) {
        if self.panel.is_none()
            && let Some(at) = self.background.iter().position(|p| p.thread == thread)
        {
            self.panel = self.background.remove(at);
        }
    }

    fn next_chat(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

pub(crate) fn command(message: &str) -> Option<&str> {
    command_tail(message.trim_start()).map(str::trim)
}

/// Recognizes /btw after leading whitespace has been removed, without trimming its question.
pub(crate) fn command_tail(message: &str) -> Option<&str> {
    let message = message.strip_prefix('/')?;
    if !message.get(..3)?.eq_ignore_ascii_case("btw") {
        return None;
    }
    let rest = &message[3..];
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

pub(crate) fn reserved(name: &str) -> bool {
    name.trim_start_matches('/').eq_ignore_ascii_case("btw")
}

pub(crate) fn split_width(width: f32, share: Option<f32>) -> f32 {
    ((width - 1.) * share.unwrap_or(0.60)).clamp(320., (width - 321.).max(320.))
}

mod panel;

impl Conversation {
    fn side_agent_kind(&self) -> Result<AgentKind, &'static str> {
        let labels = words(&self.product.prefs);
        let thread = self
            .product
            .thread
            .as_ref()
            .filter(|thread| thread.resumable)
            .ok_or(labels.unsupported)?;
        let agent = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == thread.agent_id && agent.installed)
            .ok_or(labels.unsupported)?;
        if agent.kind == AgentKind::Codex {
            if agent
                .version
                .as_deref()
                .is_some_and(|version| !arco_core::codex_supports_side_chat(version))
            {
                return Err(labels.codex_version);
            }
        } else if !agent.capabilities.side_question {
            return Err(labels.unsupported);
        } else if !thread.live {
            return Err(labels.resume_native);
        }
        Ok(agent.kind)
    }

    pub(crate) fn side_supported(&self) -> bool {
        self.side_agent_kind().is_ok()
    }

    pub(crate) fn builtin_side_question(&self) -> bool {
        !self.side_switch_pending() && self.side_supported()
    }

    fn side_switch_pending(&self) -> bool {
        self.product.continuity.routes.contains_key(&self.selected)
    }

    pub(crate) fn side_open(&self) -> bool {
        let Some(panel) = &self.product.side_questions.panel else {
            return false;
        };
        if panel.previewing {
            #[cfg(windows)]
            if self.browser_expanded() {
                return false;
            }
            return !self.workspace.open;
        }
        true
    }

    pub(crate) fn pause_side_for_preview(&mut self) {
        if let Some(panel) = &mut self.product.side_questions.panel {
            panel.previewing = true;
        }
    }

    pub(crate) fn open_side_chat(&mut self) {
        self.panel_picker = false;
        if self.selected.is_empty() {
            return;
        }
        // /btw checks capacity before the next frame would park the other pane's chat.
        self.close_beside_others();
        let side = &mut self.product.side_questions;
        side.resume(&self.selected);
        if let Some(panel) = &mut side.panel {
            panel.focus = true;
            panel.previewing = false;
        } else {
            let panel = side.restore_panel(&self.selected);
            side.panel = Some(Box::new(panel));
        }
        self.pause_workspace_for_side();
    }

    pub(crate) fn close_side_chat(&mut self) {
        if let Some(panel) = self.take_side_panel() {
            self.product.side_questions.retain_text(*panel);
        }
    }

    pub(crate) fn park_side_chat(&mut self) {
        let side = &mut self.product.side_questions;
        if side.panel.as_ref().is_some_and(|p| p.requested && !p.ended) {
            let mut panel = side.panel.take().unwrap();
            panel.input = None;
            panel.focus = false;
            panel.previewing = false;
            panel.images = Default::default();
            panel.math = Default::default();
            side.background.push_back(panel);
        } else {
            self.close_side_chat();
        }
    }

    pub(crate) fn resume_side_chat(&mut self, thread: &str) {
        self.product.side_questions.resume(thread);
    }

    pub(crate) fn close_background_chats(&mut self, removed: Option<&HashSet<String>>) {
        let side = &mut self.product.side_questions;
        for panel in std::mem::take(&mut side.background) {
            if removed.is_none_or(|ids| ids.contains(&panel.thread)) {
                self.release_side_chat(&panel);
            } else {
                self.product.side_questions.background.push_back(panel);
            }
        }
    }

    fn take_side_panel(&mut self) -> Option<Box<Panel>> {
        let panel = self.product.side_questions.panel.take()?;
        self.release_side_chat(&panel);
        Some(panel)
    }

    fn release_side_chat(&mut self, panel: &Panel) {
        self.forget_side_request(panel.chat);
        if panel.requested && self.product.connected {
            self.product.next += 1;
            self.request(crate::backend::Command::Rpc(
                self.product.next,
                "threads.closeSideChat",
                json!({"threadId": panel.thread, "chatId": panel.chat}),
            ));
        }
    }

    /// The side chat with this number. It waits in the background or stands beside any of the open
    /// conversations, because it goes along when its own opens in another pane.
    fn side_panel(&mut self, chat: u64) -> Option<&mut Panel> {
        let side = &mut self.product.side_questions;
        let others = self.split.others_mut();
        let beside = others.filter_map(|pane| pane.product.side_chat.0.as_mut());
        side.panel
            .iter_mut()
            .chain(&mut side.background)
            .chain(beside)
            .find(|panel| panel.chat == chat)
            .map(Box::as_mut)
    }

    fn forget_side_request(&mut self, chat: u64) {
        self.product.pending.retain(|_, pending| {
            !matches!(pending, Pending::SideQuestion { chat: owner, .. } | Pending::SideControl { chat: owner, .. } if *owner == chat)
        });
    }

    pub(crate) fn side_open_deferred(&mut self, id: u64) {
        let Some(Pending::SideQuestion { chat, entry }) = self.product.pending.remove(&id) else {
            return;
        };
        let Some(panel) = self.side_panel(chat) else {
            return;
        };
        // Only local admission can prove that no handle was opened. A remote
        // busy response or an uncertain delivery must never reset a live fork.
        panel.requested = false;
        self.side_reply(
            chat,
            entry,
            Err(("busy".into(), "Too many pending requests".into())),
        );
    }

    pub(crate) fn side_link_lost(&mut self) {
        self.product.pending.retain(|_, p| {
            !matches!(
                p,
                Pending::SideQuestion { .. } | Pending::SideControl { .. }
            )
        });
        let side = &mut self.product.side_questions;
        for mut panel in std::mem::take(&mut side.background) {
            Self::end_disconnected_panel(&mut panel, words(&self.product.prefs).offline);
            side.retain_text(*panel);
        }
        if let Some(panel) = &mut side.panel {
            Self::end_disconnected_panel(panel, words(&self.product.prefs).offline);
            panel.layout();
        }
    }

    fn end_disconnected_panel(panel: &mut Panel, offline: &str) {
        let lost = panel
            .entries
            .last_mut()
            .filter(|entry| matches!(entry.state, Answer::Waiting))
            .map(|entry| {
                entry.state = Answer::Error(offline.into());
                entry.question.clone()
            });
        panel.ended |= panel.requested;
        panel.requested = false;
        if panel.ended {
            panel.end(lost);
        }
    }

    fn clear_side_chat(&mut self) {
        if let Some(panel) = self.take_side_panel() {
            let chat = self.product.side_questions.next_chat();
            let mut next = Panel::new(chat, panel.thread, Vec::new());
            next.following = panel.following;
            self.product.side_questions.panel = Some(Box::new(next));
        }
    }

    fn restart_side_chat(&mut self) {
        let Some(mut previous) = self.take_side_panel() else {
            return;
        };
        previous.archive();
        let chat = self.product.side_questions.next_chat();
        let mut next = Panel::new(chat, previous.thread, previous.entries);
        next.following = previous.following;
        next.draft = previous.draft;
        next.queue = previous.queue;
        next.paused = !next.queue.is_empty();
        next.layout();
        self.product.side_questions.panel = Some(Box::new(next));
    }

    pub(crate) fn side_command(&mut self, message: &str, has_attachments: bool) -> bool {
        let Some(question) = command(message) else {
            return false;
        };
        let thread = &self.selected;
        if has_attachments
            || self
                .product
                .composer
                .reviews
                .get(thread)
                .is_some_and(|entries| !entries.is_empty())
            || self
                .product
                .composer
                .replies
                .get(thread)
                .is_some_and(|entries| !entries.is_empty())
            || self
                .product
                .continuity
                .recovered_blocks
                .contains_key(thread)
        {
            self.status = assets::t("side.textOnly").into();
            return true;
        }
        if self.side_switch_pending() {
            self.status = words(&self.product.prefs).finish_switch.into();
            return true;
        }
        if self.selected.is_empty() {
            self.status = words(&self.product.prefs).open_main.into();
            return true;
        }
        self.open_side_chat();
        if let Err(reason) = self.side_agent_kind() {
            self.status = self.unsupported_side_reason(reason).into();
            return true;
        }
        if question.is_empty() || self.ask_side(question, None) {
            let thread = self.selected.clone();
            self.drafts.remove(&thread);
            self.mark_draft(&thread);
        }
        true
    }

    fn unsupported_side_reason(&self, reason: &'static str) -> &'static str {
        let labels = words(&self.product.prefs);
        if reason == labels.unsupported
            && self
                .product
                .commands
                .iter()
                .any(|entry| reserved(&entry.name))
        {
            labels.conflict
        } else {
            reason
        }
    }

    fn ask_side(&mut self, question: &str, retry: Option<u64>) -> bool {
        let kind = self.side_agent_kind();
        let labels = words(&self.product.prefs);
        let Some(panel) = &self.product.side_questions.panel else {
            return false;
        };
        let error = if let Err(reason) = kind {
            Some(self.unsupported_side_reason(reason))
        } else if self.side_switch_pending() {
            Some(labels.finish_switch)
        } else if panel.ended {
            Some(labels.ended)
        } else if !self.product.connected {
            Some(labels.offline)
        } else if question.len() > QUESTION_BYTES {
            Some(labels.too_long)
        } else if panel.control.is_some() || (panel.busy() && retry.is_some()) {
            Some(labels.waiting)
        } else if panel.busy() && panel.queue.len() >= QUEUE_LIMIT {
            Some(labels.full)
        } else {
            None
        };
        if let Some(error) = error {
            self.status = error.into();
            return false;
        }
        if question.trim().is_empty() || panel.thread != self.selected {
            return false;
        }
        let follow = panel.following || kind != Ok(AgentKind::Codex);
        let queued = Queued {
            text: question.into(),
            follow,
            inference: panel.inference.clone(),
        };
        if panel.busy() {
            self.product
                .side_questions
                .panel
                .as_mut()
                .unwrap()
                .queue
                .push_back(queued);
            return true;
        }
        if !self.prepare_side_handle() {
            return false;
        }
        let chat = self.product.side_questions.panel.as_ref().unwrap().chat;
        self.dispatch_side_question(chat, retry, queued);
        true
    }

    fn resume_side_queue(&mut self) {
        if !self.product.connected || self.side_switch_pending() || !self.side_supported() {
            return;
        }
        let Some(panel) = &self.product.side_questions.panel else {
            return;
        };
        if panel.thread != self.selected
            || panel.busy()
            || panel.ended
            || panel.queue.is_empty()
            || !self.prepare_side_handle()
        {
            return;
        }
        let panel = self.product.side_questions.panel.as_mut().unwrap();
        let queued = panel.queue.pop_front().unwrap();
        panel.paused = false;
        let chat = panel.chat;
        self.dispatch_side_question(chat, None, queued);
    }

    fn control_side(&mut self, action: SideAction) {
        let steer = matches!(action, SideAction::Steer | SideAction::SteerQueued);
        let queued = matches!(action, SideAction::SteerQueued | SideAction::StopAndSend);
        let codex = self.side_agent_kind() == Ok(AgentKind::Codex);
        let labels = words(&self.product.prefs);
        let Some(panel) = &mut self.product.side_questions.panel else {
            return;
        };
        if !panel.busy()
            || panel.thread != self.selected
            || panel.control.is_some()
            || !self.product.connected
        {
            return;
        }
        let text = if queued {
            let Some(head) = panel.queue.front() else {
                return;
            };
            &head.text
        } else {
            &panel.draft
        };
        if steer && text.trim().is_empty() {
            return;
        }
        if steer && text.len() > QUESTION_BYTES {
            self.status = labels.too_long.into();
            return;
        }
        let chat = panel.chat;
        let last = panel.entries.last().unwrap();
        let entry = last.id;
        let mut params =
            json!({"threadId":panel.thread,"chatId":chat,"questionId":entry,"action":"interrupt"});
        panel.control = Some(if steer {
            if !codex {
                return;
            }
            params["action"] = json!("steer");
            params["text"] = json!(text);
            Control::Steer {
                text: text.clone(),
                queued,
            }
        } else if queued {
            Control::Replace
        } else {
            Control::Stop
        });
        self.rpc(
            "threads.controlSideChat",
            params,
            Pending::SideControl { chat, entry },
        );
    }

    pub(crate) fn side_control_reply(&mut self, chat: u64, id: u64, error: Option<String>) {
        let Some(panel) = self.side_panel(chat) else {
            return;
        };
        let Some(entry) = panel.entries.last_mut().filter(|e| e.id == id) else {
            return;
        };
        if let Some(error) = error {
            panel.control = None;
            self.status = error;
        } else if matches!(panel.control, Some(Control::Steer { .. })) {
            let Some(Control::Steer { text, queued }) = panel.control.take() else {
                unreachable!()
            };
            if queued {
                panel.queue.pop_front();
                panel.paused &= !panel.queue.is_empty();
            } else if panel.draft == text {
                panel.draft.clear();
            }
            if entry.guidance.len() == ENTRIES_TO_KEEP {
                entry.guidance.remove(0);
            }
            entry.guidance.push(text);
            panel.layout();
        }
        // A stop receipt is not a confirmed cancellation. Keep the next draft
        // pending until the original question settles.
    }

    fn prepare_side_handle(&mut self) -> bool {
        let background = &mut self.product.side_questions.background;
        if background.len() >= SIDE_CHAT_LIMIT {
            let Some(at) = background
                .iter()
                .position(|p| !p.requested || p.ended)
                .or_else(|| background.iter().position(|p| !p.busy()))
            else {
                self.report(
                    words(&self.product.prefs)
                        .capacity
                        .replace("{n}", &SIDE_CHAT_LIMIT.to_string()),
                );
                return false;
            };
            let panel = background.remove(at).unwrap();
            self.release_side_chat(&panel);
            self.product.side_questions.retain_text(*panel);
            self.sync_subscriptions();
        }
        let side = &mut self.product.side_questions;
        let panel = side.panel.as_mut().unwrap();
        // A deferred first request can be retried after another thread opened a newer handle.
        if !panel.requested && panel.chat < side.next {
            side.next += 1;
            panel.chat = side.next;
        }
        true
    }

    fn dispatch_side_question(&mut self, chat: u64, retry: Option<u64>, queued: Queued) {
        let Some(panel) = self.side_panel(chat) else {
            return;
        };
        let Queued {
            text: question,
            follow,
            inference,
        } = queued;
        let require_existing = panel.requested;
        panel.requested = true;
        // Selection order must keep increasing even when the chat moves to a lower-numbered pane.
        let entry = panel.entries.last().map_or(1, |last| last.id + 1);
        if let Some(id) = retry {
            // A retry is a new operation. Move its entry to the end and reuse the original text.
            panel.entries.retain(|entry| entry.id != id);
        }
        if panel.entries.len() == ENTRIES_TO_KEEP {
            panel.entries.remove(0);
        }
        panel.entries.push(Entry {
            id: entry,
            question: question.clone(),
            guidance: Vec::new(),
            state: Answer::Waiting,
            started: std::time::Instant::now(),
            duration: None,
            blocks: None,
            preparing: None,
            archived: false,
        });
        panel.layout();
        let mut params = json!({"threadId": panel.thread, "chatId": chat, "question": question, "follow": follow,
            "questionId":entry, "requireExisting": require_existing});
        if !inference.inherits() {
            params["inference"] = json!(inference);
        }
        self.rpc(
            "threads.sideChat",
            params,
            Pending::SideQuestion { chat, entry },
        );
    }

    pub(crate) fn side_reply(
        &mut self,
        chat: u64,
        id: u64,
        result: Result<Value, (String, String)>,
    ) {
        let connected = self.product.connected;
        let Some(panel) = self.side_panel(chat) else {
            return;
        };
        let Some(entry) = panel
            .entries
            .last_mut()
            .filter(|entry| entry.id == id && matches!(entry.state, Answer::Waiting))
        else {
            return;
        };
        let ended = result.as_ref().err().is_some_and(|(code, _)| {
            matches!(code.as_str(), "history_changed" | "delivery_unknown")
        });
        let interrupted = matches!(&result, Err((code, message)) if code == "busy" && message == arco_proto::rpc::SIDE_INTERRUPTED);
        entry.state = match result.map_err(|(_, message)| message).and_then(|value| {
            serde_json::from_value::<ThreadSideQuestionResult>(value)
                .map_err(|error| error.to_string())
        }) {
            Ok(mut result) => {
                let elapsed = entry.started.elapsed().as_millis() as u64;
                entry.duration = Some(if elapsed < 1000 {
                    "<1s".into()
                } else {
                    crate::history_actions::format_duration(elapsed)
                });
                result
                    .answer
                    .truncate(result.answer.floor_char_boundary(ANSWER_BYTES));
                Answer::Text(result.answer)
            }
            Err(_) if interrupted => Answer::Cancelled,
            Err(error) => {
                Answer::Error(error[..error.floor_char_boundary(error.len().min(2048))].to_owned())
            }
        };
        let success = matches!(entry.state, Answer::Text(_));
        let control = panel.control.take();
        if !success || control.is_some() || !connected {
            panel.paused = !panel.queue.is_empty();
        }
        let next = if let Some(Control::Replace) = control {
            // Only the original question can confirm cancellation. Keep the
            // queued message intact on failure or natural completion.
            if interrupted && connected {
                let head = panel.queue.pop_front();
                panel.paused = !panel.queue.is_empty();
                head
            } else {
                None
            }
        } else if success && connected && !panel.paused {
            panel.queue.pop_front()
        } else {
            None
        };
        if ended {
            let question = entry.question.clone();
            panel.end(Some(question));
        }
        panel.layout();
        if let Some(queued) = next {
            self.dispatch_side_question(chat, None, queued);
            return;
        }
        // A background answer has just become idle, after the other idle chats.
        let side = &mut self.product.side_questions;
        if let Some(at) = side.background.iter().position(|p| p.chat == chat) {
            let panel = side.background.remove(at).unwrap();
            side.background.push_back(panel);
        }
    }
}

mod inference;

mod answers;
mod composer;
mod selection;
use answers::Actions;

// Native-only labels in the same order as the bundled desktop locales.
macro_rules! labels {
    ($($key:ident: $row:expr,)+) => {
        struct Words { $($key: &'static str,)+ }
        const fn at(i: usize) -> Words { Words { $($key: $row[i],)+ } }
    };
}

labels! {
    follow: ["Auto","跟随","跟隨","自動","자동","Auto","Auto","Auto"],
    fast_cost: ["Fast may use more quota","Fast 可能消耗更多额度","Fast 可能消耗更多額度","Fast は使用量が増える場合があります","Fast는 사용량이 늘 수 있습니다","Fast puede consumir más cuota","Fast kann mehr Kontingent verbrauchen","Fast peut consommer plus de quota"],
    effort: ["Side chat reasoning","侧聊推理强度","側聊推理強度","サイドの推論強度","사이드 추론 강도","Razonamiento lateral","Nebenchat-Denkstufe","Raisonnement latéral"],
    speed: ["Side chat speed","侧聊速度","側聊速度","サイドの速度","사이드 속도","Velocidad lateral","Nebenchat-Tempo","Vitesse latérale"],
    effort_short: ["Reasoning","推理","推理","推論","추론","Razonar","Denken","Raisonnement"],
    speed_short: ["Speed","速度","速度","速度","속도","Velocidad","Tempo","Vitesse"],
    auto_only: ["No independent options for this session","当前会话未提供独立档位","目前對話未提供獨立檔位","この会話では個別設定ができません","이 대화는 개별 설정을 지원하지 않습니다","Sin ajustes independientes","Keine eigene Auswahl verfügbar","Pas de réglage indépendant"],
    inherit: ["Follow main chat","跟随主会话","跟隨主對話","元の会話に合わせる","기본 대화 따르기","Usar el chat principal","Hauptchat übernehmen","Suivre le chat principal"],
    private: ["Not added to the main chat","不写入主会话","不寫入主對話","メインの会話には追加されません","기본 대화에 추가되지 않음","No se añade al chat principal","Getrennt vom Hauptchat","Séparé du chat principal"],
    answers: ["Side chat","侧聊","側聊","サイドチャット","사이드 채팅","Chat lateral","Seitenchat","Chat latéral"],
    live: ["Latest on ask","提问时更新","提問時更新","質問時に更新","질문 시 갱신","Al preguntar","Bei Nachfrage","À la demande"],
    fixed: ["Fixed snapshot","固定快照","固定快照","固定スナップショット","고정 스냅샷","Instantánea fija","Fester Stand","Instantané fixe"],
    mode_hint: ["Use the latest context when asking or keep a fixed snapshot","提问时读取最新上下文，或切换为固定快照","提問時讀取最新上下文，或切換為固定快照","質問時に更新、または固定する","질문 시 갱신 또는 고정","Actualizar al preguntar o fijar","Bei Nachfrage aktualisieren oder fixieren","Actualiser à la demande ou figer"],
    first: ["Ask a question…","问一句…","問一句…","質問する…","질문하기…","Pregunta…","Frage stellen…","Poser une question…"],
    next: ["Follow up…","追问…","追問…","追加で質問…","추가 질문…","Otra pregunta…","Nachfragen…","Continuer…"],
    queue_keys: ["Enter to queue · Esc to return","Enter 排队 · Esc 回到主会话","Enter 排隊 · Esc 回到主對話","Enter で待機 · Esc で戻る","Enter 대기 · Esc 돌아가기","Enter encolar · Esc volver","Enter einreihen · Esc zurück","Entrée pour ajouter · Échap pour revenir"],
    keys: ["Enter to ask · Esc to return","Enter 提问 · Esc 回到主会话","Enter 提問 · Esc 回到主對話","Enter で質問 · Esc で戻る","Enter 질문 · Esc 돌아가기","Enter preguntar · Esc volver","Enter fragen · Esc zurück","Entrée pour demander · Échap pour revenir"],
    full: ["Side chat queue full","侧聊队列已满","側聊佇列已滿","質問キューが満杯です","질문 대기열이 가득 찼습니다","Cola llena","Warteschlange voll","File pleine"],
    paused: ["Paused","已暂停","已暫停","一時停止中","일시 중지","En pausa","Pausiert","En pause"],
    waiting: ["Waiting for an answer…","正在等待侧聊回答…","正在等待側聊回答…","回答を待っています…","답변 대기 중…","Esperando la respuesta…","Antwort wird erwartet…","En attente d’une réponse…"],
    capacity: ["All {n} side chats are busy. Retry when one finishes.","{n} 个侧聊都在回答中，请等其中一个完成后重试。","{n} 個側聊都在回答中，請等其中一個完成後重試。","{n} 件のサイドチャットが応答中です。いずれかが完了したら再試行してください。","사이드 채팅 {n}개가 모두 응답 중입니다. 하나가 완료되면 다시 시도하세요.","Los {n} chats laterales están ocupados. Inténtalo cuando termine uno.","Alle {n} Seitenchats sind beschäftigt. Versuche es erneut, wenn einer fertig ist.","Les {n} discussions sont en cours. Réessayez dès que l’une se termine."],
    cancelled: ["Side question cancelled","侧问已取消","側問已取消","質問をキャンセルしました","사이드 질문이 취소됨","Pregunta cancelada","Nebenfrage abgebrochen","Question annulée"],
    offline: ["Disconnected. Reconnect to retry the question.","连接已断开，重连后可重试。","連線已中斷，重新連線後可重試。","接続が切れました。再接続してやり直してください。","연결이 끊겼습니다. 다시 연결한 뒤 재시도하세요.","Sin conexión. Vuelve a conectarte para reintentar.","Verbindung getrennt. Nach dem Verbinden erneut versuchen.","Connexion interrompue. Reconnectez-vous pour réessayer."],
    unsupported: ["This conversation does not support side chat.","当前会话不支持侧聊。","目前的對話不支援側聊。","この会話はサイドチャットに対応していません。","이 대화는 사이드 채팅을 지원하지 않습니다.","Esta conversación no admite el chat lateral.","Diese Unterhaltung unterstützt keinen Seitenchat.","Cette conversation ne prend pas en charge le chat latéral."],
    open_main: ["Open a conversation before asking a side question.","请先打开一个会话，再发起侧问。","請先開啟一個對話，再發起側問。","質問の前に会話を開いてください。","사이드 질문을 보내기 전에 대화를 여세요.","Abre una conversación antes de preguntar.","Vor einer Nebenfrage eine Unterhaltung öffnen.","Ouvrez une conversation avant de poser une question."],
    finish_switch: ["Remove the selected destination before asking the current model a side question.","请先取消模型切换，再向当前模型发起侧问。","請先取消模型切換，再向目前模型發起側問。","現在のモデルに質問する前に切り替えを取り消してください。","현재 모델에 질문하기 전에 모델 전환을 취소하세요.","Cancela el cambio de modelo para preguntar al modelo actual.","Modellwechsel abbrechen, um dem aktuellen Modell eine Nebenfrage zu stellen.","Annulez le changement de modèle pour poser une question au modèle actuel."],
    too_long: ["Side questions can use up to 8 KiB of text.","侧问最多支持 8 KiB 文本。","側問最多支援 8 KiB 文字。","質問は 8 KiB までです。","사이드 질문은 최대 8 KiB까지 입력할 수 있습니다.","Las preguntas laterales admiten hasta 8 KiB de texto.","Nebenfragen dürfen bis zu 8 KiB Text enthalten.","Les questions latérales acceptent jusqu’à 8 Kio de texte."],
    quote_hint: ["Quote in the main draft","引用到主输入框","引用到主輸入框","元の入力欄に引用","기본 입력란에 인용","Citar en el borrador principal","Im Hauptentwurf zitieren","Citer dans le brouillon principal"],
    resize: ["Resize side chat","调整侧聊宽度","調整側聊寬度","幅を調整","사이드 채팅 크기 조정","Ajustar el chat lateral","Seitenchat-Größe ändern","Redimensionner le chat latéral"],
    ended: ["The original side context is no longer available. Start a new side chat to continue.","原侧聊上下文已失效。请开启新侧聊继续。","原側聊內容已失效。請開啟新側聊繼續。","元のサイドチャットを再開できません。新しいチャットを開始してください。","기존 사이드 맥락을 사용할 수 없습니다. 새 사이드 채팅을 시작하세요.","El contexto lateral original ya no está disponible. Inicia un nuevo chat lateral.","Der ursprüngliche Seitenkontext ist nicht mehr verfügbar. Starte einen neuen Seitenchat.","Le contexte latéral d’origine est indisponible. Démarrez un nouveau chat latéral."],
    restart: ["Start new side chat","开启新侧聊","開啟新側聊","新しいサイドチャット","새 사이드 채팅 시작","Nuevo chat lateral","Neuen Seitenchat starten","Nouveau chat latéral"],
    archive: ["Previous side chats · For reference only","旧侧聊记录 · 仅供查看","舊側聊記錄 · 僅供查看","以前のサイドチャット（閲覧のみ）","이전 사이드 채팅 · 참고용","Chats anteriores · Solo consulta","Frühere Seitenchats · Nur zur Ansicht","Chats précédents · Consultation uniquement"],
    current: ["Current side chat","当前侧聊","目前側聊","現在のサイドチャット","현재 사이드 채팅","Chat lateral actual","Aktueller Seitenchat","Chat latéral actuel"],
    codex_version: ["Side chat requires Codex app-server 0.177.4 or later.","侧聊需要 Codex app-server 0.177.4 或更新版本。","側聊需要 Codex app-server 0.177.4 或更新版本。","サイドチャットには Codex app-server 0.177.4 以降が必要です。","사이드 채팅에는 Codex app-server 0.177.4 이상이 필요합니다.","El chat lateral requiere Codex app-server 0.177.4 o posterior.","Der Seitenchat benötigt Codex app-server ab 0.177.4.","Le chat latéral requiert Codex app-server 0.177.4 ou ultérieur."],
    resume_native: ["Resume the main conversation to use its native side chat.","恢复主会话后即可使用原生侧聊。","恢復主對話後即可使用原生側聊。","元の会話を再開するとサイドチャットを使えます。","기본 대화를 재개한 뒤 사이드 채팅을 사용하세요.","Reanuda la conversación principal para usar el chat lateral nativo.","Setze die Hauptunterhaltung fort, um den nativen Seitenchat zu nutzen.","Reprenez la conversation principale pour utiliser son chat latéral natif."],
    conflict: ["This agent lists /btw but cannot run it as an isolated side chat here.","此代理提供 /btw 命令，但当前无法通过独立侧聊运行。","此代理提供 /btw 指令，但目前無法透過獨立側聊執行。","このエージェントの /btw はここでは独立して実行できません。","이 에이전트의 /btw는 여기에서 독립적으로 실행할 수 없습니다.","Este agente ofrece /btw, pero aquí no puede ejecutarlo en un chat aislado.","Dieser Agent bietet /btw, kann es hier aber nicht isoliert ausführen.","Cet agent propose /btw, mais ne peut pas l’exécuter ici dans un chat isolé."],
}

fn words(prefs: &Value) -> &'static Words {
    static ALL: [Words; 8] = [at(0), at(1), at(2), at(3), at(4), at(5), at(6), at(7)];
    &ALL[match assets::language(prefs) {
        "zh" => 1,
        "zh-Hant" => 2,
        "ja" => 3,
        "ko" => 4,
        "es" => 5,
        "de" => 6,
        "fr" => 7,
        _ => 0,
    }]
}

#[cfg(test)]
mod tests;
