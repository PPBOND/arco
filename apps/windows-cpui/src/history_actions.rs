use crate::{Conversation, assets};
use arco_proto::{ContentBlock, Item, ItemKind};
use cpui::Ui;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(all(test, windows))]
#[path = "history_actions_view_tests.rs"]
mod view_tests;

enum AnswerText {
    Owned(String),
    Paragraph(std::sync::Arc<crate::document::Run>),
}
impl AnswerText {
    fn as_str(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::Paragraph(run) => &run.text,
        }
    }
}

struct Answer {
    id: String,
    text: AnswerText,
    streaming: bool,
    replacement: u64,
}
#[derive(Default)]
pub(crate) struct Index {
    first: Option<(u64, Option<String>)>,
    users: BTreeMap<u64, Item>,
    turns: HashMap<String, BTreeSet<u64>>,
    openers: BTreeSet<u64>,
    unsettled: BTreeSet<u64>,
    answers: BTreeMap<u64, Answer>,
    next_answer_revision: u64,
    settled: BTreeSet<u64>,
    answer_ids: HashMap<String, u64>,
    ends: BTreeMap<u64, Item>,
    last_disconnect: Option<u64>,
}
impl Index {
    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        use std::mem::size_of;
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(size_of::<Self>())?;
        budget.add(self.answers.len().checked_mul(size_of::<Answer>() + 64)?)?;
        for answer in self.answers.values() {
            budget.string(&answer.id)?;
            // The timeline accounts for shared paragraphs.
            if let AnswerText::Owned(text) = &answer.text {
                budget.string(text)?;
            }
        }
        for items in [&self.users, &self.ends] {
            budget.add(items.len().checked_mul(size_of::<Item>() + 64)?)?;
            for item in items.values() {
                crate::timeline::cache::item(&mut budget, item)?;
            }
        }
        budget.add(
            self.turns
                .capacity()
                .checked_mul(size_of::<(String, BTreeSet<u64>)>() + 32)?,
        )?;
        for (turn, users) in &self.turns {
            budget.string(turn)?;
            budget.add(users.len().checked_mul(64)?)?;
        }
        budget.add(
            self.answer_ids
                .capacity()
                .checked_mul(size_of::<(String, u64)>() + 32)?,
        )?;
        for id in self.answer_ids.keys() {
            budget.string(id)?;
        }
        for entries in [&self.openers, &self.unsettled, &self.settled] {
            budget.add(entries.len().checked_mul(64)?)?;
        }
        if let Some((_, Some(turn))) = &self.first {
            budget.string(turn)?;
        }
        Some(budget.finish())
    }
    #[cfg(test)]
    pub fn set(&mut self, item: &Item) {
        self.set_prepared(item, &[]);
    }

    pub(crate) fn set_prepared(&mut self, item: &Item, blocks: &[crate::document::PreparedBlock]) {
        if !matches!(&item.kind, ItemKind::AgentMessage { .. }) {
            if let Some(previous) = self.answers.remove(&item.ordinal) {
                self.answer_ids.remove(&previous.id);
            }
            self.settled.remove(&item.ordinal);
        }
        if self
            .first
            .as_ref()
            .is_none_or(|(first, _)| item.ordinal <= *first)
        {
            self.first = Some((item.ordinal, item.turn_id.clone()));
        }
        let unsettled = match &item.kind {
            ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } => {
                *streaming
            }
            ItemKind::ToolCall(call) => matches!(
                call.status,
                arco_proto::ToolStatus::Pending | arco_proto::ToolStatus::InProgress
            ),
            ItemKind::Request(request) => request.resolution.is_none(),
            _ => false,
        };
        if unsettled {
            self.unsettled.insert(item.ordinal);
        } else {
            self.unsettled.remove(&item.ordinal);
        }
        match &item.kind {
            ItemKind::UserMessage { .. } => {
                self.openers.remove(&item.ordinal);
                if let Some(old) = self
                    .users
                    .insert(item.ordinal, item.clone())
                    .and_then(|old| old.turn_id)
                    && let Some(users) = self.turns.get_mut(&old)
                {
                    if let Some(first) = users.first() {
                        self.openers.remove(first);
                    }
                    users.remove(&item.ordinal);
                    if let Some(first) = users.first() {
                        self.openers.insert(*first);
                    }
                }
                if let Some(turn) = &item.turn_id {
                    let users = self.turns.entry(turn.clone()).or_default();
                    if let Some(first) = users.first() {
                        self.openers.remove(first);
                    }
                    users.insert(item.ordinal);
                    self.openers.insert(*users.first().unwrap());
                } else {
                    self.openers.insert(item.ordinal);
                }
            }
            ItemKind::AgentMessage { text, streaming } => {
                if !*streaming && !text.trim().is_empty() {
                    self.settled.insert(item.ordinal);
                } else {
                    self.settled.remove(&item.ordinal);
                }
                let unchanged = self
                    .answers
                    .get(&item.ordinal)
                    .filter(|answer| answer.id == item.id && answer.text.as_str() == text)
                    .map(|answer| answer.replacement);
                let replacement = unchanged.unwrap_or_else(|| {
                    self.next_answer_revision += 1;
                    self.next_answer_revision
                });
                if let Some(previous) = self.answers.insert(
                    item.ordinal,
                    Answer {
                        id: item.id.clone(),
                        text: match blocks {
                            [block] if !streaming => {
                                use crate::document::{Block, ParagraphRuns};
                                match block.content() {
                                    Block::Paragraph(ParagraphRuns::Shared(run), _)
                                        if run.text == *text =>
                                    {
                                        AnswerText::Paragraph(run.clone())
                                    }
                                    _ => AnswerText::Owned(text.clone()),
                                }
                            }
                            _ => AnswerText::Owned(text.clone()),
                        },
                        streaming: *streaming,
                        replacement,
                    },
                ) {
                    self.answer_ids.remove(&previous.id);
                }
                self.answer_ids.insert(item.id.clone(), item.ordinal);
            }
            ItemKind::Notice { .. } if item.id.starts_with("arco:disconnect:") => {
                self.last_disconnect = Some(self.last_disconnect.unwrap_or(0).max(item.ordinal));
            }
            ItemKind::TurnEnd { .. } => {
                self.ends.insert(item.ordinal, item.clone());
            }
            _ => {}
        }
    }
    pub fn delta(&mut self, id: &str, text: &str) {
        if let Some(ordinal) = self.answer_ids.get(id)
            && let Some(answer) = self.answers.get_mut(ordinal)
            && answer.streaming
            && let AnswerText::Owned(body) = &mut answer.text
        {
            body.push_str(text);
        }
    }
    pub(crate) fn is_answer(&self, ordinal: u64) -> bool {
        self.answers.contains_key(&ordinal)
    }
    pub(crate) fn answer_revision(&self, ordinal: u64) -> Option<u64> {
        self.answers.get(&ordinal).map(|answer| answer.replacement)
    }
    fn editable(&self, user: &Item, more: bool) -> bool {
        let Some(turn) = &user.turn_id else {
            return false;
        };
        !(more
            && self
                .first
                .as_ref()
                .is_some_and(|(_, first)| first.as_ref() == Some(turn)))
            && self.turns.get(turn).and_then(BTreeSet::first) == Some(&user.ordinal)
    }
    fn start(&self, end: u64) -> u64 {
        let boundary = self
            .ends
            .range(..end)
            .next_back()
            .map_or(0, |(n, _)| n.saturating_add(1));
        let user = self.openers.range(..=end).next_back().copied().unwrap_or(0);
        boundary.max(user)
    }
    fn answer(&self, end: u64, projection: &crate::work_projection::Projection) -> String {
        self.answers
            .range(self.start(end)..=end)
            .filter(|(n, answer)| {
                !answer.streaming
                    && !answer.text.as_str().trim().is_empty()
                    && !projection.is_preamble(**n)
            })
            .map(|(_, answer)| answer.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    fn has_answer(&self, end: u64, projection: &crate::work_projection::Projection) -> bool {
        self.settled
            .range(self.start(end)..=end)
            .next_back()
            .is_some_and(|ordinal| !projection.is_preamble(*ordinal))
    }
    fn fallback(&self, ordinal: u64, running: bool) -> bool {
        let Some(answer) = self.answers.get(&ordinal) else {
            return false;
        };
        if answer.streaming || answer.text.as_str().trim().is_empty() {
            return false;
        }
        let next_user = self
            .openers
            .range((
                std::ops::Bound::Excluded(ordinal),
                std::ops::Bound::Unbounded,
            ))
            .next()
            .copied()
            .unwrap_or(u64::MAX);
        if self
            .unsettled
            .range(self.start(ordinal)..next_user)
            .next()
            .is_some()
        {
            return false;
        }
        if self.ends.range(ordinal..next_user).next().is_some() {
            return false;
        }
        if self
            .answers
            .range((
                std::ops::Bound::Excluded(ordinal),
                std::ops::Bound::Excluded(next_user),
            ))
            .next()
            .is_some()
        {
            return false;
        }
        next_user != u64::MAX || !running
    }
}
#[derive(Clone)]
pub(crate) enum Action {
    Edit(Item),
    Rewind(Item),
    Fork(Option<String>),
    Reply(String),
    Quote(String),
}
#[derive(Clone, Default)]
pub(crate) struct Caps {
    pub has_more: bool,
    pub fork: arco_proto::ForkCapabilities,
    pub edit: arco_proto::HistoryEditCapabilities,
    pub idle: bool,
    pub running: bool,
}
#[cfg(test)]
pub(crate) fn row(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
) -> Option<Action> {
    message_row(ui, index, projection, ordinal, caps, inset, false)
}
pub(crate) fn row_with_message(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
    body: &cpui::Response,
) -> Option<Action> {
    message_row(ui, index, projection, ordinal, caps, inset, body.hovered())
}
fn message_button(
    ui: &mut Ui<'_>,
    name: &str,
    label: &str,
    (target, icon_size): (f32, f32),
) -> bool {
    let icon = assets::icon_color_at(ui, name, false, ui.theme().muted_foreground, icon_size);
    let mut theme = ui.theme();
    theme.control_height_sm = target;
    // A ghost button lights with `muted`, which is the page color itself in a light theme; the
    // original's ghost buttons light with `accent`.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(icon_size)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    })
}
fn message_row(
    ui: &mut Ui<'_>,
    index: &Index,
    projection: &crate::work_projection::Projection,
    ordinal: u64,
    caps: &Caps,
    inset: f32,
    body_hovered: bool,
) -> Option<Action> {
    let mut action = None;
    let user = index.users.get(&ordinal);
    let end = index.ends.get(&ordinal);
    let fallback = index.fallback(ordinal, caps.running) && !projection.is_preamble(ordinal);
    if user.is_none() && end.is_none() && !fallback {
        return None;
    }
    // The original fades the user strip in over 120 ms while the message is hovered; hovering
    // or focusing the strip itself shows it at once.
    let opacity = if user.is_some() {
        let on = body_hovered || ui.input().touch;
        crate::fade::toward(ui, ("message-actions", ordinal), on)
    } else {
        1.
    };
    ui.row()
        .w_fill()
        // The message text starts at inset + 20 and ends at inset + 24, as each row's padding.
        .pl(inset + 20.)
        .pr(inset + 24.)
        .pt(if user.is_some() { 4. } else { 2. })
        .gap(if user.is_some() { 6. } else { 8. })
        .items_center()
        .opacity(opacity)
        .hover(|style| style.opacity(1.))
        .focus_within(|style| style.opacity(1.))
        .children(|ui| {
            if let Some(item) = user {
                ui.spacer();
                if let Some(ts) = item.ts {
                    ui.text(crate::tool_log::clock(ts)).text_size(12.).muted();
                }
                if message_button(ui, "copy", assets::t("common.copy"), (20., 12.))
                    && let ItemKind::UserMessage { content } = &item.kind
                {
                    ui.copy_text(
                        content
                            .iter()
                            .filter_map(|part| {
                                if let ContentBlock::Text { text } = part {
                                    Some(crate::user_message::copy_text(text))
                                } else {
                                    None
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
                if caps.idle
                    && caps.edit.rewind_files
                    && message_button(ui, "undo-2", assets::t("history.rewindFiles"), (20., 12.))
                {
                    action = Some(Action::Rewind(item.clone()));
                }
                if caps.idle
                    && caps.edit.rollback_conversation
                    && index.editable(item, caps.has_more)
                    && message_button(ui, "pencil", assets::t("history.rollback"), (20., 12.))
                {
                    action = Some(Action::Edit(item.clone()));
                }
            } else {
                let copy = index.has_answer(ordinal, projection);
                let mut duration = None;
                let mut tokens = None;
                if let Some(end) = end
                    && let ItemKind::TurnEnd {
                        stop_reason,
                        duration_ms,
                        usage,
                    } = &end.kind
                {
                    let stop = match stop_reason {
                        arco_proto::StopReason::EndTurn
                            if copy
                                && !caps.running
                                && index.settled.last().copied() > projection.last_work()
                                && index
                                    .ends
                                    .last_key_value()
                                    .is_some_and(|(n, _)| *n == ordinal) =>
                        {
                            Some("notify.finished")
                        }
                        arco_proto::StopReason::EndTurn => None,
                        arco_proto::StopReason::Cancelled => Some("item.stop.cancelled"),
                        arco_proto::StopReason::MaxTokens => Some("item.stop.max_tokens"),
                        arco_proto::StopReason::Refusal => Some("item.stop.refusal"),
                        arco_proto::StopReason::Error => Some("item.stop.error"),
                    };
                    if let Some(stop) = stop {
                        ui.text(assets::t(stop))
                            .text_size(11.)
                            .font_medium()
                            .text_color(crate::work_header::token(
                                if *stop_reason == arco_proto::StopReason::Error {
                                    "errorForeground"
                                } else if *stop_reason == arco_proto::StopReason::EndTurn {
                                    "secondaryLabel"
                                } else {
                                    "warningForeground"
                                },
                            ));
                    }
                    duration = duration_ms.map(|ms| {
                        assets::t("item.turnEnd").replace("{duration}", &format_duration(ms))
                    });
                    tokens = usage
                        .as_ref()
                        .filter(|usage| usage.input.is_some() || usage.output.is_some())
                        .map(|usage| {
                            assets::t("item.turnTokens")
                                .replace("{input}", &format_tokens(usage.input))
                                .replace("{output}", &format_tokens(usage.output))
                        });
                }
                let fork = end.filter(|_| caps.idle).and_then(|end| {
                    let turn = end.turn_id.clone().filter(|_| caps.fork.at_turn);
                    let whole = caps.fork.whole
                        && index
                            .ends
                            .last_key_value()
                            .is_some_and(|(n, _)| *n == ordinal);
                    (turn.is_some() || whole).then_some(turn)
                });
                if copy || fork.is_some() {
                    let opacity = if ui.input().touch {
                        1.
                    } else if end.is_some()
                        && index
                            .ends
                            .last_key_value()
                            .is_some_and(|(n, _)| *n == ordinal)
                    {
                        0.75
                    } else {
                        0.6
                    };
                    ui.row()
                        .gap(2)
                        .items_center()
                        .opacity(opacity)
                        .hover(|style| style.opacity(1.))
                        .focus_within(|style| style.opacity(1.))
                        .children(|ui| {
                            if copy
                                && message_button(
                                    ui,
                                    "copy",
                                    assets::t("item.copyAnswer"),
                                    (24., 14.),
                                )
                            {
                                ui.copy_text(index.answer(ordinal, projection));
                            }
                            if let Some(turn) = fork
                                && message_button(
                                    ui,
                                    "git-fork",
                                    assets::t("item.forkFromHere"),
                                    (24., 14.),
                                )
                            {
                                action = Some(Action::Fork(turn));
                            }
                        });
                }
                if let Some(meta) = duration.as_ref().or(tokens.as_ref()) {
                    let color = ui.theme().muted_foreground.alpha(0.75);
                    let text = ui.text(meta).text_size(11.).text_color(color);
                    if duration.is_some()
                        && let Some(tokens) = tokens
                    {
                        text.tooltip(tokens);
                    }
                }
            }
        });
    action
}

#[derive(Default)]
pub(crate) struct Edit {
    epoch: u64,
    pub target: Option<Target>,
}
pub(crate) struct Target {
    epoch: u64,
    shown: bool,
    thread: String,
    cwd: Option<String>,
    item: Item,
    last: String,
    rewind: bool,
    preview: bool,
    pending: bool,
    result: Option<arco_proto::rpc::RewindFilesResult>,
    error: String,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Incomplete {
    Disconnected,
    Interrupted,
    Failed,
    NoAnswer,
    Unknown,
}

impl Index {
    // Inspect the indexed tail only. A progress update before the last command
    // is not a final answer, and older pages cannot displace the newest turn.
    fn incomplete(&self, last_work: Option<u64>, live: bool) -> Option<Incomplete> {
        let answer = self.settled.last().copied();
        let user = self.users.last_key_value().map(|(n, _)| *n);
        let end = self.ends.last_key_value();
        let boundary = end.map(|(n, _)| *n);
        let activity = last_work.max(user).max(answer);
        if self.last_disconnect > activity.max(boundary) {
            return Some(Incomplete::Disconnected);
        }
        if activity > boundary {
            return (!live && last_work > answer.max(user)).then_some(Incomplete::Unknown);
        }
        let ItemKind::TurnEnd { stop_reason, .. } = &end?.1.kind else {
            return None;
        };
        use arco_proto::StopReason;
        match stop_reason {
            StopReason::Cancelled => Some(Incomplete::Interrupted),
            StopReason::Error => Some(Incomplete::Failed),
            StopReason::EndTurn if last_work.max(user) > answer => Some(Incomplete::NoAnswer),
            _ => None,
        }
    }
}

impl Conversation {
    pub(crate) fn incomplete_turn(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let Some(thread) = self.product.thread.as_ref() else {
            return;
        };
        if self.opening
            || !self.snapshot_ready
            || thread.id != self.selected
            || crate::work_projection::running(Some(thread))
            || !(thread.agent_id == "codex"
                || arco_core::registry::is_codex_profile(&thread.agent_id))
        {
            return;
        }
        let timeline = &self.timeline;
        let work = timeline.projection.last_work();
        let Some(reason) = timeline.actions.incomplete(work, thread.live) else {
            return;
        };
        let id = &self.selected;
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let tr = |cn, en| if zh { cn } else { en };
        let label = match reason {
            Incomplete::NoAnswer => tr(
                "本轮已结束，未收到最终回复",
                "Turn ended without a final answer",
            ),
            Incomplete::Interrupted => tr("本轮已停止", "Turn interrupted"),
            Incomplete::Failed => tr("本轮执行失败", "Turn failed"),
            Incomplete::Disconnected => tr(
                "连接已断开，任务结果尚未确认",
                "Connection lost. The outcome is unconfirmed.",
            ),
            Incomplete::Unknown => tr("历史记录缺少结束信息", "No recorded outcome for this turn"),
        };
        let prompt = tr(
            "请先核对上一次任务的执行结果，避免重复已完成的操作。继续未完成的部分并汇报结果。",
            "Check the previous task's results first. Avoid repeating completed actions, continue any unfinished work, and report the outcome.",
        );
        let ready = self.composer_enabled()
            && self.product.queue.is_empty()
            && self.drafts.get(id).is_none_or(String::is_empty)
            && self.product.attachments.get(id).is_none_or(Vec::is_empty)
            && self.product.replies.get(id).is_none_or(Vec::is_empty)
            && self.product.reviews.get(id).is_none_or(Vec::is_empty)
            && !self.product.routes.contains_key(id);
        let theme = ui.theme();
        let mut resume = false;
        ui.row()
            .w_fill()
            .mx(inset)
            .rounded(12)
            .bg(theme.background.mix(theme.foreground, 0.04))
            .pl(12)
            .pr(6)
            .py(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                let icon = assets::icon_color_at(
                    ui,
                    "triangle-alert",
                    false,
                    crate::work_header::token("warningForeground"),
                    15.,
                );
                ui.image(&icon).size(15, 15);
                ui.text(label).w_fill().text_size(13.).line_height(20.);
                if ready {
                    let mut accent = ui.theme();
                    accent.foreground = accent.accent;
                    accent.font_size_sm = 13.;
                    resume = ui.with_theme(accent, |ui| {
                        ui.button(tr("继续任务", "Continue"))
                            .small()
                            .ghost()
                            .tooltip(prompt)
                            .clicked()
                    });
                }
            });
        if resume {
            // Reuse the normal draft/receipt path. No command or previous prompt is replayed.
            self.drafts.insert(self.selected.clone(), prompt.into());
            self.send_draft();
        }
    }

    fn restore_history_draft(&mut self, thread: &str, content: Vec<ContentBlock>) -> bool {
        let mut text = Vec::new();
        let mut attachments = Vec::new();
        let mut complete = true;
        for part in content {
            match part {
                ContentBlock::Text { text: value } => text.push(value),
                ContentBlock::Image {
                    mime_type,
                    data,
                    uri,
                } => {
                    let data = data.filter(|data| !data.is_empty()).or_else(|| {
                        uri.and_then(|uri| {
                            uri.strip_prefix(&format!("data:{mime_type};base64,"))
                                .map(str::to_owned)
                        })
                    });
                    if let Some(data) = data {
                        attachments.push(ContentBlock::Image {
                            mime_type,
                            data: Some(data),
                            uri: None,
                        });
                    } else {
                        complete = false;
                    }
                }
                part => attachments.push(part),
            }
        }
        if let Some(current) = self
            .drafts
            .get(thread)
            .filter(|text| !text.trim().is_empty())
        {
            text.push(current.clone());
        }
        self.drafts.insert(
            thread.into(),
            text.into_iter()
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
        attachments.extend(self.product.attachments.remove(thread).unwrap_or_default());
        if !attachments.is_empty() {
            self.product.attachments.insert(thread.into(), attachments);
        }
        self.mark_draft(thread);
        complete
    }
    pub(crate) fn history_caps(&self) -> Caps {
        let thread = self.product.thread.as_ref();
        let caps = thread
            .and_then(|t| {
                self.product
                    .agents
                    .iter()
                    .find(|agent| agent.id == t.agent_id)
            })
            .map(|agent| agent.capabilities.clone())
            .unwrap_or_default();
        Caps {
            has_more: self.has_more,
            running: crate::work_projection::running(thread),
            fork: caps.fork,
            edit: caps.history_edit,
            idle: self.product.connected
                && !self.opening
                && thread.is_some_and(|t| t.resumable)
                && !crate::work_projection::running(thread),
        }
    }
    pub(crate) fn history_action(&mut self, action: Action) {
        let rewind = matches!(&action, Action::Rewind(_));
        match action {
            Action::Fork(turn) => {
                if self.history_caps().idle {
                    self.action(
                        "threads.fork",
                        json!({"threadId":self.selected,"turnId":turn}),
                    );
                }
            }
            Action::Edit(item) | Action::Rewind(item) => {
                if self
                    .product
                    .history_edit
                    .target
                    .as_ref()
                    .is_some_and(|target| target.pending)
                {
                    return;
                }
                let caps = self.history_caps();
                if !caps.idle
                    || (rewind && !caps.edit.rewind_files)
                    || (!rewind && !caps.edit.rollback_conversation)
                {
                    return;
                }
                let last = self
                    .timeline
                    .actions
                    .users
                    .last_key_value()
                    .map(|(_, item)| item.id.clone())
                    .unwrap_or_default();
                self.product.history_edit.epoch += 1;
                self.product.history_edit.target = Some(Target {
                    epoch: self.product.history_edit.epoch,
                    shown: false,
                    thread: self.selected.clone(),
                    cwd: self
                        .product
                        .thread
                        .as_ref()
                        .and_then(|thread| thread.cwd.clone()),
                    item,
                    last,
                    rewind,
                    preview: caps.edit.preview_rewind_files,
                    pending: false,
                    result: None,
                    error: String::new(),
                });
                if rewind && caps.edit.preview_rewind_files {
                    self.history_submit(true);
                }
            }
            Action::Quote(text) => {
                let draft = self.drafts.entry(self.selected.clone()).or_default();
                if !draft.is_empty() && !draft.ends_with("\n\n") {
                    draft.push_str(if draft.ends_with('\n') { "\n" } else { "\n\n" });
                }
                draft.push_str(&quote(&text));
                draft.push_str("\n\n");
                self.product.focus_composer = true;
                let thread = self.selected.clone();
                self.mark_draft(&thread);
            }
            Action::Reply(text) => {
                self.product.fields.insert("reply:quote".into(), text);
                self.product
                    .fields
                    .insert("reply:thread".into(), self.selected.clone());
                self.product.fields.remove("reply:text");
                self.product.fields.remove("reply:id");
                self.product.reply_open = true;
            }
        }
    }
    fn history_submit(&mut self, dry_run: bool) {
        if !self.history_caps().idle {
            return;
        }
        let Some(target) = self.product.history_edit.target.as_mut() else {
            return;
        };
        if target.pending || target.thread != self.selected || !self.product.connected {
            return;
        }
        target.pending = true;
        target.error.clear();
        let (method, params) = if target.rewind {
            (
                "threads.rewindFiles",
                json!({"threadId":target.thread,"userMessageId":target.item.id,"dryRun":dry_run,"displaysSkippedLinks":true}),
            )
        } else {
            (
                "threads.rollback",
                json!({"threadId":target.thread,"beforeTurnId":target.item.turn_id,"lastSeenUserMessageId":target.last}),
            )
        };
        let epoch = target.epoch;
        self.rpc(
            method,
            params,
            crate::application::Pending::History { epoch, dry_run },
        );
    }
    pub(crate) fn history_receipt(
        &mut self,
        epoch: u64,
        dry_run: bool,
        result: Result<Value, (String, String)>,
    ) {
        let Some(target) = self
            .product
            .history_edit
            .target
            .as_mut()
            .filter(|target| target.epoch == epoch)
        else {
            return;
        };
        target.pending = false;
        let cwd = target.cwd.clone();
        let value = match result {
            Ok(value) => value,
            Err((code, error)) => {
                target.error = error;
                if code == "delivery_unknown" && !target.rewind {
                    let thread = target.thread.clone();
                    let content = if let ItemKind::UserMessage { content } = &target.item.kind {
                        content.clone()
                    } else {
                        Vec::new()
                    };
                    let warning = target.error.clone();
                    self.restore_history_draft(&thread, content);
                    self.product.history_edit.target = None;
                    if self.selected == thread {
                        self.open(thread);
                    }
                    self.status = warning;
                }
                return;
            }
        };
        if target.rewind {
            match serde_json::from_value::<arco_proto::rpc::RewindFilesResult>(value) {
                Ok(result) => {
                    if result.dry_run != dry_run {
                        target.error =
                            "The file rewind response has a different operation mode.".into();
                        return;
                    }
                    let done = !dry_run && result.can_rewind && result.skipped_links == 0;
                    let refresh = !dry_run && result.can_rewind;
                    target.result = Some(result);
                    if done {
                        self.product.history_edit.target = None;
                        self.status = assets::t("history.rewound").into();
                    }
                    if refresh && let Some(cwd) = cwd.as_deref() {
                        self.refresh_workspace_after_history(cwd);
                    }
                }
                Err(error) => target.error = error.to_string(),
            }
        } else {
            let open = match serde_json::from_value::<arco_proto::rpc::ThreadOpenResult>(value) {
                Ok(open) => open,
                Err(error) => {
                    target.error = error.to_string();
                    return;
                }
            };
            let thread = target.thread.clone();
            if open.thread.id != thread {
                target.error = "The rollback response belongs to another conversation.".into();
                return;
            }
            let content = if let ItemKind::UserMessage { content } = &target.item.kind {
                content.clone()
            } else {
                Vec::new()
            };
            let images = self.restore_history_draft(&thread, content);
            self.product.history_edit.target = None;
            self.upsert(vec![open.thread.clone()]);
            if thread == self.selected {
                self.bookmarks.remove(&thread);
                self.open(thread);
                self.product.focus_composer = true;
            }
            if let Some(cwd) = cwd.as_deref() {
                self.refresh_workspace_after_history(cwd);
            }
            if !images {
                self.status = assets::t("history.imagesNotRestored").into();
            }
        }
    }
    pub(crate) fn history_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(target) = &self.product.history_edit.target else {
            ui.close_dialog("history-edit");
            return;
        };
        if target.thread != self.selected {
            ui.close_dialog("history-edit");
            if !target.pending {
                self.product.history_edit.target = None;
            }
            return;
        }
        let pending = target.pending;
        if !target.shown {
            self.product.history_edit.target.as_mut().unwrap().shown = true;
            ui.open_dialog("history-edit");
        } else if !ui.is_dialog_open("history-edit") {
            self.product.history_edit.target = None;
            return;
        }
        let target = self.product.history_edit.target.as_ref().unwrap();
        let title = assets::t(if target.rewind {
            "history.rewindTitle"
        } else {
            "history.rollbackTitle"
        });
        let mut cancel = false;
        let mut submit = false;
        let mut preview = false;
        ui.dialog("history-edit")
            .title(title)
            .w(crate::settings::DIALOG_WIDTH)
            .dismissible(!pending)
            .children(|ui| {
                let target = self.product.history_edit.target.as_ref().unwrap();
                ui.text(assets::t(if target.rewind {
                    "history.rewindBody"
                } else {
                    "history.rollbackBody"
                }))
                .muted()
                .w_fill();
                if target.pending {
                    ui.spinner().size(16);
                }
                if !target.error.is_empty() {
                    ui.text(&target.error).w_fill().selectable();
                }
                if let Some(result) = &target.result {
                    if let Some(error) = &result.error {
                        ui.text(error).w_fill().selectable();
                    }
                    if result.skipped_links > 0 {
                        ui.text(
                            assets::t("history.rewoundSkipped")
                                .replace("{n}", &result.skipped_links.to_string()),
                        )
                        .w_fill();
                    }
                    if result.insertions.is_some() || result.deletions.is_some() {
                        ui.text(format!(
                            "+{} −{}",
                            result.insertions.unwrap_or(0),
                            result.deletions.unwrap_or(0)
                        ))
                        .text_sm();
                    }
                    ui.list(result.files_changed.len())
                        .row_height(24)
                        .h((result.files_changed.len() as f32 * 24.).min(240.))
                        .show(|ui, i| {
                            ui.text(&result.files_changed[i])
                                .text_sm()
                                .mono()
                                .truncate()
                                .w_fill()
                                .tooltip(&result.files_changed[i]);
                        });
                }
                crate::settings::dialog_footer(ui, |ui| {
                    cancel = ui
                        .button(assets::t("common.cancel"))
                        .ghost()
                        .disabled(target.pending)
                        .clicked();
                    if target.rewind && target.preview && !target.error.is_empty() {
                        preview = ui
                            .button(assets::t("common.retry"))
                            .outline()
                            .disabled(target.pending)
                            .clicked();
                    }
                    let blocked = target.pending
                        || (target.rewind
                            && target.preview
                            && (target.result.is_none()
                                || target
                                    .result
                                    .as_ref()
                                    .is_some_and(|r| !r.can_rewind || !r.dry_run)));
                    submit = ui
                        .button(assets::t(if target.rewind {
                            "history.rewindConfirm"
                        } else {
                            "history.rollbackConfirm"
                        }))
                        .primary()
                        .disabled(blocked)
                        .clicked();
                });
            });
        if cancel {
            self.product.history_edit.target = None;
            ui.close_dialog("history-edit");
        } else if submit || preview {
            self.history_submit(preview);
        }
    }
}
pub(crate) fn format_duration(ms: u64) -> String {
    let seconds = ((ms as u128 + 500) / 1000) as u64;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, seconds / 60 % 60)
    }
}
fn format_tokens(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "–".into();
    };
    if value < 1000 {
        return value.to_string();
    }
    if value < 10_000 {
        let tenths = (value + 50) / 100;
        if tenths % 10 == 0 {
            format!("{}k", tenths / 10)
        } else {
            format!("{}.{:01}k", tenths / 10, tenths % 10)
        }
    } else if value < 1_000_000 {
        format!("{}k", (value + 500) / 1000)
    } else {
        let tenths = (value as u128 + 50_000) / 100_000;
        if tenths.is_multiple_of(10) {
            format!("{}M", tenths / 10)
        } else {
            format!("{}.{:01}M", tenths / 10, tenths % 10)
        }
    }
}
pub(crate) fn quote(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut blank = false;
    normalized
        .trim()
        .lines()
        .filter_map(|line| {
            let empty = line.trim().is_empty();
            let skip = empty && blank;
            blank = empty;
            if skip {
                None
            } else {
                Some(if empty {
                    ">".into()
                } else {
                    format!("> {line}")
                })
            }
        })
        .collect::<Vec<String>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(n: u64, turn: &str, kind: ItemKind) -> Item {
        Item {
            id: format!("item-{n}"),
            ordinal: n,
            ts: Some(1000),
            turn_id: Some(turn.into()),
            kind,
        }
    }
    fn user(n: u64, turn: &str) -> Item {
        item(
            n,
            turn,
            ItemKind::UserMessage {
                content: vec![ContentBlock::Text {
                    text: format!("prompt {n}"),
                }],
            },
        )
    }
    fn answer(n: u64, turn: &str) -> Item {
        item(
            n,
            turn,
            ItemKind::AgentMessage {
                text: format!("answer {n}"),
                streaming: false,
            },
        )
    }
    #[test]
    fn only_the_latest_turn_without_a_final_answer_can_be_continued() {
        use arco_proto::StopReason;
        let mut index = Index::default();
        index.set(&user(1, "a"));
        index.set(&answer(2, "a"));
        let end = |n, stop_reason| {
            item(
                n,
                "a",
                ItemKind::TurnEnd {
                    stop_reason,
                    duration_ms: None,
                    usage: None,
                },
            )
        };
        index.set(&end(4, StopReason::EndTurn));
        assert_eq!(index.incomplete(Some(3), true), Some(Incomplete::NoAnswer));
        assert_eq!(index.incomplete(None, true), None);
        index.set(&end(4, StopReason::Cancelled));
        assert_eq!(index.incomplete(None, true), Some(Incomplete::Interrupted));
        index.set(&end(4, StopReason::Error));
        assert_eq!(index.incomplete(None, true), Some(Incomplete::Failed));
        index.set(&user(5, "b"));
        assert_eq!(index.incomplete(None, false), None);
        assert_eq!(index.incomplete(Some(6), false), Some(Incomplete::Unknown));
        assert_eq!(index.incomplete(Some(6), true), None);
        let mut closed = item(
            7,
            "b",
            ItemKind::Notice {
                level: arco_proto::NoticeLevel::Error,
                text: "closed".into(),
                detail: None,
            },
        );
        closed.id = "arco:disconnect:42".into();
        index.set(&closed);
        assert_eq!(
            index.incomplete(Some(6), false),
            Some(Incomplete::Disconnected)
        );
        index.set(&answer(8, "b"));
        assert_eq!(index.incomplete(Some(6), false), None);
    }

    #[test]
    fn only_turn_openers_are_editable_and_partial_oldest_turn_is_excluded() {
        let mut index = Index::default();
        let first = user(2, "a");
        let steer = user(4, "a");
        index.set(&answer(1, "a"));
        index.set(&steer);
        index.set(&first);
        index.set(&user(7, "b"));
        assert!(index.editable(&first, false));
        assert!(!index.editable(&steer, false));
        assert!(!index.editable(&first, true));
        assert!(index.editable(&user(7, "b"), true));
        index.set(&user(0, "earlier"));
        assert!(index.editable(&first, true));
        assert_eq!(index.openers.iter().copied().collect::<Vec<_>>(), [0, 2, 7]);
    }
    #[test]
    fn answer_copy_spans_steering_and_stops_at_the_next_opener() {
        let mut index = Index::default();
        for item in [
            user(1, "a"),
            answer(2, "a"),
            user(3, "a"),
            answer(4, "a"),
            user(6, "b"),
            answer(7, "b"),
        ] {
            index.set(&item);
        }
        assert!(!index.fallback(2, false));
        assert!(index.fallback(4, false));
        assert!(!index.fallback(7, true));
        assert_eq!(index.answer(4, &Default::default()), "answer 2\n\nanswer 4");
        assert_eq!(index.answer(7, &Default::default()), "answer 7");
        index.set(&item(
            5,
            "a",
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::EndTurn,
                usage: None,
                duration_ms: Some(100),
            },
        ));
        assert!(!index.fallback(4, false));
        assert_eq!(index.answer(5, &Default::default()), "answer 2\n\nanswer 4");
    }
    #[test]
    fn restored_history_precedes_newer_draft_and_missing_images_are_reported() {
        let mut app = Conversation::default();
        app.drafts.insert("chat".into(), "newer".into());
        let complete = app.restore_history_draft(
            "chat",
            vec![
                ContentBlock::Text {
                    text: "old prompt".into(),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: None,
                    uri: Some("data:image/png;base64,AA==".into()),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: None,
                    uri: None,
                },
            ],
        );
        assert!(!complete);
        assert_eq!(app.drafts["chat"], "old prompt\n\nnewer");
        assert!(
            matches!(&app.product.attachments["chat"][0],ContentBlock::Image{data:Some(data),..} if data=="AA==")
        );
    }
    #[test]
    fn quoting_preserves_unicode_and_collapses_blank_runs_like_the_web_client() {
        assert_eq!(quote("  中文\r\n\r\n\r\nreply  "), "> 中文\n>\n> reply");
    }
    fn rewind_target(cwd: &str) -> Target {
        Target {
            epoch: 1,
            shown: false,
            thread: "owner".into(),
            cwd: Some(cwd.into()),
            item: user(1, "turn"),
            last: "item-1".into(),
            rewind: true,
            preview: true,
            pending: true,
            result: None,
            error: String::new(),
        }
    }
    fn rewound() -> Value {
        json!({"canRewind":true,"dryRun":false,"error":null,"filesChanged":[],"insertions":0,"deletions":0,"skippedLinks":0})
    }
    #[test]
    fn a_history_receipt_refreshes_only_its_captured_workspace_and_reloads_live_previews() {
        for same in [false, true] {
            let mut app = Conversation::default();
            let (backend, mut commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            app.workspace.cwd = if same { "C:/owner" } else { "C:/other" }.into();
            app.workspace.status = json!({"sentinel":"current"});
            app.workspace.revision = 8;
            app.workspace.detail_revision = 12;
            app.workspace.detail = crate::workspace::Detail::WorktreeReview;
            app.workspace.path = "file.rs".into();
            app.product.history_edit.target = Some(rewind_target("C:/owner"));
            app.history_receipt(1, false, Ok(rewound()));
            let mut requests = Vec::new();
            while let Ok(command) = commands.try_recv() {
                if let crate::backend::Command::Rpc(_, method, params) = command {
                    requests.push((method, params));
                }
            }
            assert_eq!(app.workspace.revision, 8);
            if same {
                assert!(
                    requests
                        .iter()
                        .any(|(method, params)| *method == "workspace.gitStatus"
                            && params["cwd"] == "C:/owner")
                );
                assert!(
                    requests
                        .iter()
                        .any(|(method, params)| *method == "workspace.gitReview"
                            && params["path"] == "file.rs")
                );
                assert!(app.workspace.detail_revision > 12);
            } else {
                assert!(requests.is_empty());
                assert_eq!(app.workspace.status["sentinel"], "current");
                assert_eq!(app.workspace.detail_revision, 12);
            }
        }
    }
    #[test]
    fn empty_and_streaming_turns_do_not_offer_an_empty_answer_copy() {
        let mut index = Index::default();
        index.set(&user(1, "a"));
        index.set(&item(
            2,
            "a",
            ItemKind::AgentMessage {
                text: "stream".into(),
                streaming: true,
            },
        ));
        index.set(&item(
            3,
            "a",
            ItemKind::TurnEnd {
                stop_reason: arco_proto::StopReason::Error,
                usage: None,
                duration_ms: None,
            },
        ));
        assert!(!index.has_answer(3, &Default::default()));
        index.set(&answer(2, "a"));
        assert!(index.has_answer(3, &Default::default()));
        index.set(&item(
            2,
            "a",
            ItemKind::AgentMessage {
                text: "   ".into(),
                streaming: false,
            },
        ));
        assert!(!index.has_answer(3, &Default::default()));
    }
    #[test]
    fn folded_preambles_without_a_final_answer_do_not_offer_answer_copy() {
        let mut timeline = crate::timeline::Timeline::default();
        for item in [
            user(1, "a"),
            answer(2, "a"),
            item(
                3,
                "a",
                ItemKind::Reasoning {
                    text: "work".into(),
                    streaming: false,
                },
            ),
            item(
                4,
                "a",
                ItemKind::AgentMessage {
                    text: String::new(),
                    streaming: true,
                },
            ),
            item(
                5,
                "a",
                ItemKind::TurnEnd {
                    stop_reason: arco_proto::StopReason::Error,
                    usage: None,
                    duration_ms: Some(0),
                },
            ),
        ] {
            timeline.set(item);
        }
        assert!(timeline.projection.is_preamble(2));
        assert!(!timeline.actions.has_answer(5, &timeline.projection));
        assert!(timeline.actions.answer(5, &timeline.projection).is_empty());
    }
    #[test]
    fn the_last_settled_message_before_work_remains_a_copyable_answer_at_turn_end() {
        let mut timeline = crate::timeline::Timeline::default();
        for item in [
            user(1, "a"),
            answer(2, "a"),
            item(
                3,
                "a",
                ItemKind::Reasoning {
                    text: "work".into(),
                    streaming: false,
                },
            ),
            item(
                4,
                "a",
                ItemKind::TurnEnd {
                    stop_reason: arco_proto::StopReason::Error,
                    usage: None,
                    duration_ms: Some(0),
                },
            ),
        ] {
            timeline.set(item);
        }
        assert!(!timeline.projection.is_preamble(2));
        assert!(timeline.actions.has_answer(4, &timeline.projection));
        assert_eq!(timeline.actions.answer(4, &timeline.projection), "answer 2");
    }
    #[test]
    fn footer_duration_and_tokens_follow_the_shipping_rounding_boundaries() {
        assert_eq!(format_duration(499), "0s");
        assert_eq!(format_duration(500), "1s");
        assert_eq!(format_duration(59_500), "1m 0s");
        assert_eq!(format_duration(3_599_500), "1h 0m");
        for (value, expected) in [
            (None, "–"),
            (Some(999), "999"),
            (Some(1_000), "1k"),
            (Some(1_050), "1.1k"),
            (Some(9_999), "10k"),
            (Some(999_999), "1000k"),
            (Some(1_000_000), "1M"),
            (Some(u64::MAX), "18446744073709.6M"),
        ] {
            assert_eq!(format_tokens(value), expected);
        }
    }
    #[test]
    fn large_plain_answers_share_the_rendered_body_but_markup_preserves_source() {
        use crate::document::{Block, ParagraphRuns};
        let mut timeline = crate::timeline::Timeline::default();
        let plain = "长回复".repeat(2048);
        for text in [plain.clone(), format!("**{plain}**")] {
            timeline.set(item(
                2,
                "turn",
                ItemKind::AgentMessage {
                    text: text.clone(),
                    streaming: false,
                },
            ));
            let Block::Paragraph(ParagraphRuns::Shared(run), _) = timeline.rows[0].block.content()
            else {
                panic!("expected shared paragraph")
            };
            let stored = timeline.actions.answers[&2].text.as_str();
            assert_eq!(stored, text);
            assert_eq!(std::ptr::eq(stored, run.text.as_str()), text == plain);
        }
    }

    #[test]
    fn a_direct_index_snapshot_keeps_its_initial_text_and_only_live_appends() {
        let mut index = Index::default();
        index.set(&item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: "initial 中文".into(),
                streaming: true,
            },
        ));
        assert_eq!(index.answers[&2].text.as_str(), "initial 中文");
        let revision = index.answer_revision(2);
        index.delta("item-2", " plus");
        assert_eq!(index.answers[&2].text.as_str(), "initial 中文 plus");
        assert_eq!(index.answer_revision(2), revision);
        index.set(&item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: "initial 中文 plus".into(),
                streaming: false,
            },
        ));
        assert_eq!(index.answer_revision(2), revision);
        index.delta("item-2", " ignored");
        assert_eq!(index.answer(2, &Default::default()), "initial 中文 plus");
        index.set(&item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: "replacement".into(),
                streaming: false,
            },
        ));
        assert_ne!(index.answer_revision(2), revision);
        assert_eq!(index.answer(2, &Default::default()), "replacement");
    }
    #[test]
    fn timeline_index_matches_rendered_initial_stream_appends_and_ignored_late_deltas() {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.set(user(1, "turn"));
        timeline.set(item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: "initial 中文".into(),
                streaming: true,
            },
        ));
        assert_eq!(timeline.actions.answers[&2].text.as_str(), "initial 中文");
        let revision = timeline.actions.answer_revision(2);
        timeline.delta("item-2", " plus");
        timeline.delta("unknown", " ignored");
        timeline.delta("item-1", " ignored user delta");
        assert_eq!(
            timeline.actions.answers[&2].text.as_str(),
            "initial 中文 plus"
        );
        assert_eq!(timeline.actions.answer_revision(2), revision);
        assert!(
            matches!(&timeline.rows.back().unwrap().block,crate::document::Block::Live(text) if text=="initial 中文 plus")
        );
        timeline.set(item(
            2,
            "turn",
            ItemKind::AgentMessage {
                text: "initial 中文 plus".into(),
                streaming: false,
            },
        ));
        assert_eq!(timeline.actions.answer_revision(2), revision);
        timeline.delta("item-2", " ignored after final");
        assert_eq!(
            timeline.actions.answer(2, &timeline.projection),
            "initial 中文 plus"
        );
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [2, 0, 0],
                byte: 0,
            },
            end: cpui::SelectionPoint {
                order: [2, 0, 0],
                byte: usize::MAX,
            },
        };
        assert_eq!(timeline.selection_text(range), "initial 中文 plus");
    }
    #[test]
    fn a_turn_end_marker_renders_copy_and_limits_forking_in_read_only_lists() {
        struct Footer {
            timeline: crate::timeline::Timeline,
            caps: Caps,
        }
        impl cpui::App for Footer {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                for marker in self.timeline.rows.iter() {
                    if matches!(&marker.block, crate::document::Block::TurnEnd)
                        && self.timeline.projection.visible(marker.ordinal)
                    {
                        row(
                            ui,
                            &self.timeline.actions,
                            &self.timeline.projection,
                            marker.ordinal,
                            &self.caps,
                            0.,
                        );
                    }
                }
            }
        }
        assets::set_current(&json!({"language":"en"}), false);
        for idle in [false, true] {
            let mut timeline = crate::timeline::Timeline::default();
            timeline.set(user(1, "turn"));
            timeline.set(answer(2, "turn"));
            timeline.set(item(
                3,
                "turn",
                ItemKind::TurnEnd {
                    stop_reason: arco_proto::StopReason::Cancelled,
                    usage: None,
                    duration_ms: Some(1500),
                },
            ));
            let mut app = Footer {
                timeline,
                caps: Caps {
                    idle,
                    fork: arco_proto::ForkCapabilities {
                        whole: true,
                        at_turn: true,
                    },
                    ..Default::default()
                },
            };
            let mut target =
                cpui::Offscreen::with_fonts(640., 120., 1., &assets::fonts(&json!({}))).unwrap();
            let mut context = cpui::Context::new(cpui::Theme::light());
            context.frame(&mut target, &mut app);
            let tree = context.accessibility();
            let copy = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(assets::t("item.copyAnswer")))
                .map(|(id, _)| *id)
                .expect("TurnEnd copy footer is visible");
            assert_eq!(
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(assets::t("item.forkFromHere"))),
                idle
            );
            assert!(tree.nodes.iter().any(|(_, node)| node.label()
                == Some(assets::t("item.stop.cancelled"))
                || node.value() == Some(assets::t("item.stop.cancelled"))));
            assert!(
                context.accessibility_action(cpui::accesskit::ActionRequest {
                    action: cpui::accesskit::Action::Click,
                    target_tree: cpui::accesskit::TreeId::ROOT,
                    target_node: copy,
                    data: None,
                })
            );
            assert_eq!(
                context.frame(&mut target, &mut app).clipboard.as_deref(),
                Some("answer 2")
            );
        }
    }
}
