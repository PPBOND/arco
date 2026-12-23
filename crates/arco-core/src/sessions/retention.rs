use super::{
    AgentError, Arc, DORMANT_BYTES, Duration, ErrorCode, ExitWork, HashMap, HashSet,
    INDEX_ENTRY_BYTES, Instant, Item, ItemDraft, ItemKind, RETAINED_SENDS, Result, ServerEvent,
    StopReason, ThreadEvent, ThreadItemsResult, ThreadParent, ThreadStatus, ThreadSummary,
    ThreadUsage, Timeline, ToolContent, ToolStatus, VecDeque, item_heap, json_len, page_item,
    page_limit,
};

impl Timeline {
    pub(super) fn confirm_turn_end(&mut self, id: String) -> bool {
        let Some(&index) = self.by_id.get(&id) else {
            return false;
        };
        if !matches!(
            self.items[index].kind,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn | StopReason::MaxTokens | StopReason::Refusal,
                ..
            }
        ) || !self.confirmed_turn_ends.insert(id)
        {
            return false;
        }
        // Only a confirmed child turn can produce a report. It is for the user: the parent's agent
        // hears about a child only if it asked for it, see `child_reports`.
        if self.summary.parent.as_ref().is_some_and(|p| p.delegated) {
            self.summary.preview = self.items[..index]
                .iter()
                .rev()
                .take_while(|item| !matches!(item.kind, ItemKind::TurnEnd { .. }))
                .find_map(|item| match &item.kind {
                    ItemKind::AgentMessage {
                        text,
                        streaming: false,
                    } if !text.trim().is_empty() => Some(text.trim().chars().take(240).collect()),
                    _ => None,
                });
        }
        true
    }

    pub(super) fn settle_tool(
        &mut self,
        call_id: &str,
        status: ToolStatus,
        exit_code: Option<i32>,
    ) -> Option<ThreadEvent> {
        let item = self.items.iter().rfind(|item| {
            matches!(&item.kind, ItemKind::ToolCall(tool)
            if tool.call_id == call_id && tool.status == ToolStatus::InProgress)
        })?;
        let ItemKind::ToolCall(mut tool) = item.kind.clone() else {
            return None;
        };
        tool.status = status;
        // The timeline is decorated with inferred links. A terminal patch
        // must not promote those links to provider-confirmed children.
        tool.child_thread_ids = self
            .native_children
            .get(&tool.call_id)
            .cloned()
            .unwrap_or_default();
        if let Some(code) = exit_code {
            for block in &mut tool.content {
                if let ToolContent::Terminal { exit_code, .. } = block {
                    *exit_code = Some(code);
                }
            }
        }
        let draft = ItemDraft {
            id: item.id.clone(),
            ts: item.ts,
            turn_id: item.turn_id.clone(),
            kind: ItemKind::ToolCall(tool),
        };
        Some(self.item(draft))
    }

    pub(super) fn new(summary: ThreadSummary) -> Self {
        Self {
            route_waiter: Default::default(),
            status: summary.status,
            summary,
            session: None,
            generation: 0,
            relay: Default::default(),
            last_activity: Instant::now(),
            last_access: Instant::now(),
            raw_saved_at: None,
            pending: HashMap::new(),
            suggested_reply: None,
            suggested_answer: None,
            suggestion_progress: false,
            no_suggestion: HashSet::new(),
            subscribers: 0,
            queue: VecDeque::new(),
            managed: false,
            queue_owners: HashMap::new(),
            queue_ops: HashMap::new(),
            steering_queue: None,
            queue_held: false,
            queue_stopped: false,
            queue_seq: 0,
            accepted_sends: VecDeque::new(),
            options: Vec::new(),
            commands: Vec::new(),
            usage: ThreadUsage::default(),
            items: Arc::default(),
            paged_history: false,
            unconfirmed: false,
            history_view: None,
            by_id: HashMap::new(),
            seq: 0,
            history_since: 0,
            events: VecDeque::new(),
            children: HashMap::new(),
            native_children: HashMap::new(),
            child_activity: HashMap::new(),
            report_to: None,
            child_wakes: 0,
            native_user_ids: HashMap::new(),
            confirmed_turn_ends: HashSet::new(),
            workflow_waiter: Default::default(),
            index_source: 0,
            index_pending: Default::default(),
            options_live: false,
            history_reload_needed: false,
            side_questions: 0,
            session_items: false,
            size_cache: None,
        }
    }

    pub(super) fn record_send(&mut self, attempt: Option<(String, String)>) {
        if let Some(key) = attempt {
            if self.accepted_sends.len() == RETAINED_SENDS {
                self.accepted_sends.pop_front();
            }
            self.accepted_sends.push_back(key);
        }
    }

    pub(super) fn page(&self, end: usize, limit: Option<u32>, defer: bool) -> ThreadItemsResult {
        let start = end.saturating_sub(page_limit(limit, 200, 2000));
        ThreadItemsResult {
            items: if defer {
                self.items[start..end].iter().map(page_item).collect()
            } else {
                self.items[start..end].to_vec()
            },
            has_more: start > 0,
        }
    }

    pub(super) fn async_question(&self, id: &str) -> bool {
        id.starts_with(arco_agent_api::CODEX_ASYNC_QUESTION)
            && crate::history::is_codex(&self.summary.agent_id)
    }

    pub(super) fn pending_requests(&self) -> Vec<Item> {
        let mut pending: Vec<_> = self.pending.values().copied().collect();
        pending.sort_unstable();
        pending.into_iter().filter_map(|index| self.items.get(index))
            .filter(|item| matches!(&item.kind, ItemKind::Request(request) if request.resolution.is_none()))
            .cloned().collect()
    }

    pub(super) fn blocking_input(&self) -> bool {
        self.pending
            .keys()
            .any(|id| Some(id) != self.suggested_reply.as_ref() && !self.async_question(id))
    }

    /// Whether news about a child may start or join a turn here. Only the user can go on after
    /// this many of them.
    pub(super) fn may_wake(&self) -> bool {
        self.child_wakes < super::child_reports::WAKES
    }

    pub(super) fn active(&self) -> bool {
        matches!(
            self.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        ) || self.blocking_input()
    }

    /// A running turn, an open request, queued input or a side question still being answered.
    pub(super) fn has_work(&self) -> bool {
        self.active()
            || self.has_native_requests()
            || !self.queue.is_empty()
            || self.steering_queue.is_some()
            || self.side_questions > 0
    }

    pub(super) fn editable_history(&self) -> Result<ThreadSummary> {
        if self.has_work() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the current turn, queued messages and side questions to finish before editing history",
            ));
        }
        if !self.summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        Ok(self.summary.clone())
    }

    pub(super) fn collect_exit_work(&self, work: &mut Vec<ExitWork>) {
        let title = || {
            let title = self.summary.title.trim();
            let label = if title.is_empty() {
                &self.summary.agent_id
            } else {
                title
            };
            label
                .chars()
                .take(120)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        // A historical request can be unresolved without a runtime that could
        // answer it. Queued prompts and side questions still need protection.
        if self.session.is_some() {
            if self.has_native_requests() || self.status == ThreadStatus::AwaitingInput {
                work.push(ExitWork::AwaitingInput(title()));
            } else if self.status == ThreadStatus::Running || self.has_active_children() {
                work.push(ExitWork::Running(title()));
            }
        }
        if !self.queue.is_empty() || self.steering_queue.is_some() {
            work.push(ExitWork::Queued(title(), self.queue.len().max(1)));
        }
        if self.side_questions > 0 {
            work.push(ExitWork::SideQuestions(title(), self.side_questions));
        }
    }

    pub(super) fn can_release_idle(&self, idle: Duration) -> bool {
        !self.has_work()
            && (idle.is_zero() || self.suggested_reply.is_none() || self.subscribers == 0)
            && self.last_activity.elapsed() >= idle
            && !self.has_active_children()
    }

    /// State that exists only here: queued prompts, an index or options write still to come, or
    /// a failure the user has not seen. Dropping the timeline would lose it.
    pub(super) fn holds_unsaved(&self) -> bool {
        !self.queue.is_empty()
            || self.steering_queue.is_some()
            || self.side_questions > 0
            || self.index_pending.any()
            || self.summary.unseen_failure_id.is_some()
    }

    /// Count retained allocations, including spare capacity, without serializing
    /// message bodies or command logs under the session registry lock.
    pub(super) fn retained_bytes(&mut self) -> usize {
        let stamp = (self.seq, self.items.len());
        if let Some((_, bytes)) = self
            .size_cache
            .filter(|(computed_at, _)| *computed_at == stamp)
        {
            return bytes;
        }
        let mut bytes =
            self.items.capacity() * size_of::<Item>() + self.by_id.capacity() * INDEX_ENTRY_BYTES;
        bytes += self
            .history_view
            .as_ref()
            .map_or(0, |view| view.retained_bytes());
        for item in self.items.iter() {
            bytes += item_heap(item) + item.id.len();
            if bytes > DORMANT_BYTES {
                break;
            }
        }
        for event in &self.events {
            if bytes > DORMANT_BYTES {
                break;
            }
            bytes += size_of::<ServerEvent>()
                + match event.as_ref() {
                    ServerEvent::Thread {
                        thread_id, event, ..
                    } => {
                        thread_id.capacity()
                            + match event {
                                ThreadEvent::ItemAdded { item }
                                | ThreadEvent::ItemUpdated { item } => item_heap(item),
                                ThreadEvent::TextDelta { item_id, delta } => {
                                    item_id.capacity() + delta.capacity()
                                }
                                other => json_len(other),
                            }
                    }
                    other => json_len(other),
                };
        }
        self.size_cache = Some((stamp, bytes));
        bytes
    }

    pub(super) fn set_children(&mut self, children: Vec<(String, ThreadParent)>) {
        self.children.clear();
        for (child, link) in children {
            if let Some(call_id) = link.call_id {
                self.children.entry(call_id).or_default().push(child);
            }
        }
    }

    pub(super) fn decorate(&self, kind: &mut ItemKind) {
        if let ItemKind::ToolCall(call) = kind {
            call.child_thread_ids = self
                .children
                .get(&call.call_id)
                .cloned()
                .unwrap_or_default();
        }
    }
}
