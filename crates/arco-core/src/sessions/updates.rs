use super::{
    AgentError, Arc, ConfigCategory, ConfigOption, ContentBlock, Core, ErrorCode, Item, ItemDraft,
    ItemKind, NEXT_FAILURE, NoticeLevel, Ordering, QueuedMessage, RequestResolution, Result,
    ServerEvent, StopReason, ThreadEvent, ThreadStatus, Timeline, ToolStatus, now,
};

impl Timeline {
    pub(super) fn item(&mut self, draft: ItemDraft) -> ThreadEvent {
        self.apply_item(draft, false, true).unwrap()
    }

    pub(super) fn load_items(&mut self, drafts: Vec<ItemDraft>) {
        Arc::make_mut(&mut self.items).reserve(drafts.len());
        self.by_id.reserve(drafts.len());
        for draft in drafts {
            self.apply_item(draft, false, false);
        }
    }

    pub(super) fn apply_item(
        &mut self,
        mut draft: ItemDraft,
        from_history: bool,
        emit: bool,
    ) -> Option<ThreadEvent> {
        if let ItemKind::ToolCall(call) = &draft.kind {
            if call.child_thread_ids.is_empty() {
                self.native_children.remove(&call.call_id);
            } else {
                self.native_children
                    .insert(call.call_id.clone(), call.child_thread_ids.clone());
            }
        }
        let next = self.items.len();
        let index = *self.by_id.entry(draft.id.clone()).or_insert(next);
        if emit
            && !from_history
            && self.session.is_some()
            && let ItemKind::UserMessage { content, from } = &mut draft.kind
        {
            // The user can write the same words as Arco or a parent, so the text does not tell.
            let known = self.items.get(index).and_then(|item| match &item.kind {
                ItemKind::UserMessage { from, .. } => from.clone(),
                _ => None,
            });
            *from = known.or_else(|| self.inbox.arrived(&draft.id, content));
        } else {
            self.decorate(&mut draft.kind);
        }
        if from_history
            && self.items.get(index).is_some_and(|item| {
                item.kind == draft.kind && item.ts == draft.ts && item.turn_id == draft.turn_id
            })
        {
            return None;
        }
        // Some live providers omit timestamps. A later tool patch must not move
        // the launch past the child it started. Never date a replay at open time.
        if emit
            && !from_history
            && self.session.is_some()
            && let ItemKind::ToolCall(call) = &draft.kind
            && matches!(
                call.kind,
                arco_proto::ToolKind::Execute | arco_proto::ToolKind::Agent
            )
        {
            if call.status != ToolStatus::Pending {
                draft.ts = self.items.get(index).and_then(|old| old.ts).or(draft.ts);
            }
            if draft.ts.is_none()
                && !self.native_children.contains_key(&call.call_id)
                && call.status == ToolStatus::InProgress
            {
                draft.ts = Some(now());
            }
        }
        let item = Item {
            id: draft.id,
            ordinal: index as u64 + 1,
            ts: draft.ts,
            turn_id: draft.turn_id,
            kind: draft.kind,
        };
        self.apply_turn_status(&item, from_history, index);
        if emit
            && !from_history
            && let ItemKind::TurnEnd { stop_reason, .. } = &item.kind
        {
            self.turn_ended(index, *stop_reason);
        }
        if let ItemKind::Request(request) = &item.kind {
            if request.resolution.is_none() {
                if emit && !from_history {
                    self.relay.request(&request.request_id);
                }
                self.pending.insert(request.request_id.clone(), index);
            } else {
                self.relay.resolve(&request.request_id);
                self.pending.remove(&request.request_id);
            }
        }
        let event = emit.then(|| {
            if index == next {
                ThreadEvent::ItemAdded { item: item.clone() }
            } else {
                ThreadEvent::ItemUpdated { item: item.clone() }
            }
        });
        if emit && !from_history {
            self.index_pending.item(index, true);
        }
        if index == next {
            Arc::make_mut(&mut self.items).push(item);
        } else {
            Arc::make_mut(&mut self.items)[index] = item;
        }
        event
    }

    fn apply_turn_status(&mut self, item: &arco_proto::Item, from_history: bool, index: usize) {
        if let ItemKind::TurnEnd {
            stop_reason, usage, ..
        } = &item.kind
        {
            let update_turn_status = !from_history
                || !self.items.get(index + 1..).is_some_and(|later| {
                    later
                        .iter()
                        .any(|later| matches!(later.kind, ItemKind::TurnEnd { .. }))
                });
            if update_turn_status {
                if !from_history {
                    self.relay.end();
                    // A normal end retires its stop signal. A winning stop still owns late Unread.
                    if !self.guidance.workflow_cancelled() {
                        self.guidance.workflow = Default::default();
                    }
                }
                self.status = if *stop_reason == StopReason::Error {
                    ThreadStatus::Error
                } else {
                    ThreadStatus::Idle
                };
                if let Some(usage) = usage {
                    self.usage.last_turn = Some(usage.clone());
                }
            }
        }
    }

    pub(super) fn delta(&mut self, item_id: String, delta: String) -> Option<ThreadEvent> {
        let index = *self.by_id.get(&item_id)?;
        let item = &mut Arc::make_mut(&mut self.items)[index];
        let checkpoint = match &mut item.kind {
            ItemKind::AgentMessage { text, streaming } => {
                let previous_size = text.len().max(32).ilog2();
                text.push_str(&delta);
                // Clients release the streaming parser on a final snapshot. A late
                // correction must replace that snapshot, not append to a closed stream.
                if !*streaming {
                    if self.following.is_none() {
                        self.index_pending.item(index, true);
                    }
                    return Some(ThreadEvent::ItemUpdated { item: item.clone() });
                }
                // Checkpoint at doubling sizes while text is arriving, then flush its final tail.
                Some(text.len().max(32).ilog2() != previous_size)
            }
            ItemKind::Reasoning { text, .. } => {
                text.push_str(&delta);
                None
            }
            ItemKind::ToolCall(call) => {
                call.append_output(&delta);
                Some(false)
            }
            _ => return None,
        };
        // A child without a session of its own is indexed from its files.
        if let Some(immediate) = checkpoint.filter(|_| self.following.is_none()) {
            self.index_pending.item(index, immediate);
        }
        Some(ThreadEvent::TextDelta { item_id, delta })
    }

    pub(super) fn remove_queued(&mut self, core: &Core, queue_id: &str) -> bool {
        let Some(index) = self.queue.iter().position(|entry| entry.id == queue_id) else {
            return false;
        };
        self.queue_ops.remove(queue_id);
        self.guidance.returned.remove(queue_id);
        let _ = self.queue.remove(index);
        // Keep queue_stopped for further Unread events until the next turn begins.
        self.queue_held &= !self.queue.is_empty();
        self.queue_rests &= self.queue_held;
        self.emit_queue(core);
        true
    }

    pub(super) fn enqueue(
        &mut self,
        core: &Core,
        content: Vec<ContentBlock>,
        attempt: Option<(String, String)>,
    ) -> Result<()> {
        // A late return can hold the queue while send is awaiting the adapter.
        if self.queue_stopped && self.queue_held {
            return Err(crate::conversation::busy());
        }
        if self.queue.len() >= 32 {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Thread input queue is full",
            ));
        }
        self.queue_seq += 1;
        let id = format!("q:{}", self.queue_seq);
        if self.guidance.stopped {
            self.guidance.since_stop = Some(id.clone());
        }
        let content = Arc::new(content);
        let entry = QueuedMessage { id, content };
        if std::mem::take(&mut self.queue_rests) {
            // They may have stopped the turn to say this. What they had queued follows it.
            self.queue.push_front(entry);
        } else {
            self.queue.push_back(entry);
        }
        self.queue_held = false;
        self.record_send(attempt);
        self.emit_queue(core);
        Ok(())
    }

    pub(super) fn clear_queue(&mut self, core: &Core) {
        self.queue_held = false;
        self.queue_stopped = false;
        self.queue_rests = false;
        if !self.queue.is_empty() {
            self.queue_ops.clear();
            self.guidance.returned.clear();
            self.queue.clear();
            self.emit_queue(core);
        }
    }

    pub(super) fn emit_queue(&mut self, core: &Core) {
        self.wake_route_if_ready();
        let messages = self.queue.iter().cloned().collect();
        self.emit(core, ThreadEvent::Queue { messages });
    }

    pub(super) fn notice(&mut self, text: String) -> ThreadEvent {
        self.notice_with_level(NoticeLevel::Error, text)
    }

    pub(super) fn notice_with_level(&mut self, level: NoticeLevel, text: String) -> ThreadEvent {
        self.item(ItemDraft {
            id: format!("arco:notice:{}", self.items.len()),
            ts: Some(now()),
            turn_id: None,
            kind: ItemKind::Notice {
                level,
                text,
                detail: None,
            },
        })
    }

    /// Options the agent's session reported; they are remembered for the thread.
    pub(super) fn set_options(&mut self, options: &[ConfigOption]) {
        if let Some(connection) = &mut self.relay.computer
            && arco_agent_api::reviewed_access(&self.options)
                != arco_agent_api::reviewed_access(options)
        {
            connection.stop();
        }
        self.show_options(options);
        arco_agent_api::children::mark(&mut self.options, self.child_tools.allowed);
        self.options_live = true;
        self.index_pending.options();
    }

    /// Options shown until the session reports its own.
    pub(super) fn show_options(&mut self, options: &[ConfigOption]) {
        self.options = options.to_vec();
        if self.summary.parent.is_some() {
            // A child leaves new tasks to its parent, so there is nothing to choose.
            let choice = arco_proto::CHILD_SESSIONS_OPTION;
            self.options.retain(|option| option.id != choice);
        }
        if let Some(model) = options
            .iter()
            .find(|option| option.category == ConfigCategory::Model)
        {
            self.summary.model = Some(model.current_value.clone());
        }
    }

    pub(super) fn resolve(
        &mut self,
        id: &str,
        resolution: RequestResolution,
    ) -> Option<ThreadEvent> {
        let index = self.pending.remove(id)?;
        if self.suggested_reply.as_deref() == Some(id) {
            self.suggested_reply = None;
            self.suggested_answer = None;
        }
        if self.status == ThreadStatus::AwaitingInput && !self.blocking_input() {
            self.status = ThreadStatus::Running;
        }
        let item = &mut Arc::make_mut(&mut self.items)[index];
        self.relay.resolve(id);
        if let ItemKind::Request(request) = &mut item.kind {
            request.resolution = Some(resolution);
        }
        Some(ThreadEvent::ItemUpdated { item: item.clone() })
    }

    pub(super) fn cancel_pending(&mut self, core: &Core, matches: impl Fn(&Item) -> bool) {
        let requests: Vec<_> = self
            .pending
            .iter()
            .filter(|&(_, index)| matches(&self.items[*index]))
            .map(|(id, _)| id.clone())
            .collect();
        for request in requests {
            if let Some(event) = self.resolve(&request, RequestResolution::Cancelled) {
                self.emit(core, event);
            }
        }
    }

    pub(super) fn wake_route_if_ready(&self) {
        if let Some(waiter) = self.route_waiter.upgrade()
            && (!self.has_work() || self.queue_held)
        {
            waiter.notify_one();
        }
    }

    pub(super) fn update_status(&mut self) {
        if !self.active() || self.session.is_none() {
            self.relay.computer = None;
        }
        self.wake_route_if_ready();
        self.settle_last_turn();
        if self.status != ThreadStatus::Error {
            self.summary.unseen_failure_id = None;
        }
        // Notify while running, but don't keep a completed turn running for an optional reply.
        self.summary.status = if !self.has_native_requests()
            || (self.status != ThreadStatus::Running && !self.blocking_input())
        {
            self.status
        } else {
            ThreadStatus::AwaitingInput
        };
        if self.summary.status != ThreadStatus::Running {
            self.summary.after_answer = None;
        }
    }

    /// What still runs once the agent has answered. Clients then show the answer as complete, so
    /// there has to be one, and nothing after it that the agent has yet to take up.
    pub(super) fn set_after_answer(&mut self, runs: Option<String>) {
        let last = self.items.iter().rev();
        let last = last
            .map(|item| &item.kind)
            .find(|kind| !matches!(kind, ItemKind::Notice { .. }));
        let answered = matches!(last, Some(ItemKind::AgentMessage { text, streaming: false })
            if !text.trim().is_empty());
        self.summary.after_answer = runs.filter(|_| answered);
    }

    pub(super) fn update_live_status(&mut self, previous: ThreadStatus) {
        if self.status == ThreadStatus::Error && previous != ThreadStatus::Error {
            self.note_failure();
            self.summary.unseen_failure_id = Some(crate::home::secret(16).unwrap_or_else(|_| {
                let next = NEXT_FAILURE.fetch_add(1, Ordering::Relaxed);
                format!("{}:{next}", now())
            }));
        }
        self.update_status();
    }

    pub(super) fn emit(&mut self, core: &Core, event: ThreadEvent) {
        self.seq += 1;
        let event = Arc::new(ServerEvent::Thread {
            thread_id: self.summary.id.clone(),
            seq: self.seq,
            event,
        });
        self.events.push(event.clone());
        core.broadcast(event);
    }

    pub(super) fn changed(&mut self, core: &Core) {
        self.summary.updated_at = self.summary.updated_at.max(now());
        self.changed_without_bump(core);
    }

    pub(super) fn changed_without_bump(&mut self, core: &Core) {
        if let Some(waiter) = self.workflow_waiter.upgrade() {
            waiter.notify_one();
        }
        self.emit(
            core,
            ThreadEvent::Summary {
                thread: core.overlay(self.summary.clone()),
            },
        );
        self.publish_change(core);
    }

    pub(super) fn publish_change(&mut self, core: &Core) {
        self.index_pending.summary();
        core.index_requested.notify_one();
        core.publish_thread_change(self.summary.clone());
    }
}
