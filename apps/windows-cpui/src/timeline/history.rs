use super::{
    Block, FinalMessage, Item, ItemKind, Prepared, Row, Stream, Timeline, blocks,
    defer_tool_summary, prepare_history, remap_selection, selected_rows,
};

impl Timeline {
    /// A rebuilt timeline can reach the same tool count while the old rows are
    /// still visible. Scope the cache key to this tool map's RandomState.
    pub(crate) fn tool_summary_key(&self) -> u64 {
        use std::hash::BuildHasher;
        self.tools.hasher().hash_one(self.tool_revision)
    }

    pub fn set(&mut self, item: Item) {
        self.forget(&item.id);
        self.final_messages.remove(&item.id);
        self.set_inner(item, None);
    }

    pub(crate) fn set_live(&mut self, item: Item) {
        let Some(item) = self.hold(item) else {
            return;
        };
        // Some providers repeat the entire growing answer. Reuse the parser
        // and laid-out prefix only for an exact extension of the live tail.
        if let ItemKind::AgentMessage {
            text,
            streaming: true,
        } = &item.kind
            && self
                .rows
                .back()
                .is_some_and(|row| row.ordinal == item.ordinal)
            && self.streaming.contains_key(&item.id)
            && !self.final_messages.contains_key(&item.id)
            && self
                .projection
                .same_turn(item.ordinal, item.turn_id.as_deref())
            && let Some(prefix) = self.actions.streaming_text(item.ordinal, &item.id)
            && let Some(suffix) = text.strip_prefix(prefix)
        {
            if !suffix.is_empty() {
                self.receive(&item.id, suffix);
            }
            return;
        }
        let defer = match &item.kind {
            ItemKind::AgentMessage {
                text,
                streaming: false,
            } => text.len() >= 4096,
            ItemKind::ToolCall(call) => defer_tool_summary(call),
            _ => false,
        };
        if defer {
            self.final_messages.insert(
                item.id.clone(),
                FinalMessage {
                    item: std::sync::Arc::new(item),
                    ready: None,
                    suffix: String::new(),
                },
            );
        } else {
            self.set(item);
        }
    }

    pub(crate) fn has_pending_final(&self) -> bool {
        !self.final_messages.is_empty()
    }

    pub(crate) fn poll_final_messages(&mut self, waker: &cpui::Waker) -> bool {
        use std::sync::{Arc, mpsc};
        let mut finished = None;
        let mut retry = false;
        for (id, pending) in &mut self.final_messages {
            if let Some(receiver) = &pending.ready {
                match receiver.try_recv() {
                    Ok(prepared) => {
                        finished = Some((id.clone(), prepared));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => pending.ready = None,
                }
            }
            if !pending.suffix.is_empty()
                && matches!(pending.item.kind, ItemKind::AgentMessage { .. })
                && let ItemKind::AgentMessage { text, .. } =
                    &mut Arc::make_mut(&mut pending.item).kind
            {
                text.push_str(&pending.suffix);
                pending.suffix.clear();
            }
            let (send, receiver) = mpsc::channel();
            let item = Arc::downgrade(&pending.item);
            let waker = waker.clone();
            if crate::history_load::background(move || {
                if let Some(item) = item.upgrade() {
                    let result = prepare_history(&item);
                    drop(item);
                    let _ = send.send(result);
                    waker.wake();
                }
            })
            .is_ok()
            {
                pending.ready = Some(receiver);
            } else {
                retry = true;
                break;
            }
        }
        self.apply_final_message(finished, retry)
    }

    fn apply_final_message(
        &mut self,
        finished: Option<(String, crate::timeline::Prepared)>,
        mut retry: bool,
    ) -> bool {
        if let Some((id, prepared)) = finished {
            let pending = self.final_messages.remove(&id).unwrap();
            let mut item = std::sync::Arc::unwrap_or_clone(pending.item);
            if !pending.suffix.is_empty()
                && let ItemKind::AgentMessage { text, .. } = &mut item.kind
            {
                text.push_str(&pending.suffix);
                self.set_live(item);
            } else {
                // Text output cannot change the diff counts. Merge it once,
                // including deltas received before the worker was scheduled.
                if !pending.suffix.is_empty()
                    && let ItemKind::ToolCall(call) = &mut item.kind
                {
                    call.append_output(&pending.suffix);
                }
                self.set_history(item, prepared);
            }
            retry |= !self.final_messages.is_empty();
        }
        retry
    }

    pub(crate) fn set_history(&mut self, item: Item, prepared: Prepared) {
        self.forget(&item.id);
        self.final_messages.remove(&item.id);
        self.set_inner(item, Some(prepared));
    }

    fn set_inner(&mut self, mut item: Item, mut prepared: Option<Prepared>) {
        if prepared.is_none()
            && let ItemKind::AgentMessage {
                text,
                streaming: false,
            } = &item.kind
            && text.len() >= 1024
        {
            prepared = Some(prepare_history(&item));
        }
        let tool_summary = if let ItemKind::ToolCall(call) = &item.kind {
            Some(
                prepared
                    .as_mut()
                    .and_then(|p| p.tool_summary.take())
                    .unwrap_or_else(|| crate::tool_diff::summarize(&call.content)),
            )
        } else {
            None
        };
        let metadata = crate::work_projection::Metadata::with_requests(
            &item,
            self.inline_requests,
            tool_summary.as_ref().map(|s| s.total),
        );
        let ordinal = item.ordinal;
        self.index_message(&item);
        let previous = self.ids.insert(item.id.clone(), ordinal);
        debug_assert!(previous.is_none_or(|old| old == ordinal));
        if previous.is_some() {
            self.remove_replaced_step(&item);
        }
        let (start, end) = self.row_range(ordinal);
        self.update_user_folds(&item, prepared.as_mut(), start, end);
        self.update_message_actions(&mut item, prepared.as_ref());
        if end == 0
            && !self.rows.is_empty()
            && matches!(
                item.kind,
                ItemKind::UserMessage { .. }
                    | ItemKind::AgentMessage {
                        streaming: false,
                        ..
                    }
            )
        {
            let before = self.rows.len();
            self.insert_blocks(item, prepared, true);
            self.projection
                .set(ordinal, metadata, self.rows.len() - before);
            return;
        }
        self.replace_rows(item, prepared, tool_summary, metadata, (start, end));
    }

    // Deltas are routed by ID. A replacement of another kind must retire the old recipient.
    fn remove_replaced_step(&mut self, item: &Item) {
        let rows = if !matches!(item.kind, ItemKind::ToolCall(_))
            && self.tools.remove(&item.id).is_some()
        {
            self.tool_revision += 1;
            &mut self.tool_rows
        } else if !matches!(item.kind, ItemKind::Reasoning { .. })
            && self.thoughts.remove(&item.id).is_some()
        {
            &mut self.thought_rows
        } else {
            return;
        };
        if let Ok(at) = rows.binary_search_by(|(ordinal, _)| ordinal.cmp(&item.ordinal)) {
            rows.remove(at);
        }
    }

    fn row_range(&self, ordinal: u64) -> (usize, usize) {
        if self.rows.back().is_none_or(|r| r.ordinal < ordinal) {
            return (self.rows.len(), self.rows.len());
        }
        if let Some(last) = self.rows.back().filter(|row| row.ordinal == ordinal) {
            return (self.rows.len() - 1 - last.part, self.rows.len());
        }
        if self.rows.front().is_some_and(|r| r.ordinal > ordinal) {
            return (0, 0);
        }
        let start = self.bound(ordinal, false);
        let end = if self.rows.get(start).is_some_and(|r| r.ordinal == ordinal) {
            self.bound(ordinal, true)
        } else {
            start
        };
        (start, end)
    }

    fn replace_rows(
        &mut self,
        item: Item,
        prepared: Option<Prepared>,
        tool_summary: Option<crate::tool_diff::Summary>,
        metadata: crate::work_projection::Metadata,
        (start, end): (usize, usize),
    ) {
        let ordinal = item.ordinal;
        let selected = selected_rows(
            &self.selection,
            ordinal,
            (start..end).map(|at| &self.rows[at]),
        );
        let suffix = (end < self.rows.len()).then(|| self.rows.split_off(end));
        self.rows.truncate(start);
        self.insert_item_rows(item, prepared, tool_summary);
        let end = self.rows.len();
        if let Some(suffix) = suffix {
            self.rows.append(suffix);
        }
        if let Some(selected) = selected {
            remap_selection(&mut self.selection, selected, &self.rows, start, end);
        }
        self.projection.set(ordinal, metadata, end - start);
    }

    fn update_message_actions(&mut self, item: &mut Item, prepared: Option<&Prepared>) {
        if !matches!(item.kind, ItemKind::UserMessage { .. }) {
            self.rail.set(item, &[]);
            self.actions
                .set_prepared(item, prepared.map(|p| p.blocks.as_slice()));
        }
        if self
            .rows
            .back()
            .is_none_or(|row| row.ordinal <= item.ordinal)
        {
            self.live_revision += 1;
        }
    }

    fn index_message(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Request(request) if request.resolution.is_none() => {
                self.requests.insert(item.id.clone(), request.clone());
            }
            _ => {
                self.requests.remove(&item.id);
            }
        }
        let ordinal = item.ordinal;
        if matches!(&item.kind, ItemKind::TurnEnd { .. }) {
            self.last_end = Some(self.last_end.map_or(ordinal, |old| old.max(ordinal)));
        }
        self.oldest = Some(self.oldest.map_or(ordinal, |n| n.min(ordinal)));
        let unsettled = match &item.kind {
            ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } => {
                *streaming
            }
            ItemKind::ToolCall(call) => matches!(
                call.status,
                arco_proto::ToolStatus::InProgress | arco_proto::ToolStatus::Pending
            ),
            ItemKind::Request(request) => request.resolution.is_none(),
            _ => false,
        };
        if unsettled {
            self.unsettled.insert(ordinal);
        } else {
            self.unsettled.remove(&ordinal);
        }
        if let Some(ts) = item.ts {
            if matches!(item.kind, ItemKind::UserMessage { .. }) {
                self.user_times.insert(ordinal, ts);
            } else {
                self.note_step(ordinal, ts);
            }
        }
        self.streaming.remove(&item.id);
    }

    fn update_user_folds(
        &mut self,
        item: &Item,
        prepared: Option<&mut Prepared>,
        start: usize,
        end: usize,
    ) {
        let ordinal = item.ordinal;
        if start < end {
            self.user_folds.invalidate(
                ordinal,
                if matches!(&item.kind, ItemKind::UserMessage { .. }) {
                    end - start
                } else {
                    0
                },
            );
        }
        if let Some(prepared) = prepared {
            for (part, bytes, spans) in prepared.user_spans.drain(..) {
                self.user_folds.install((ordinal, part), bytes, spans);
            }
        }
    }

    fn insert_item_rows(
        &mut self,
        item: Item,
        prepared: Option<Prepared>,
        tool_summary: Option<crate::tool_diff::Summary>,
    ) {
        let ordinal = item.ordinal;
        match item.kind {
            ItemKind::Request(request) if self.inline_requests && request.resolution.is_none() => {
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: Block::Request(item.id),
                });
            }
            // The original message and any sent reply are already visible.
            ItemKind::Request(request)
                if request
                    .request_id
                    .starts_with(arco_agent_api::SUGGESTED_REPLY) => {}
            // The echoed user message already renders the full question and answer.
            ItemKind::Request(request)
                if request
                    .request_id
                    .starts_with(arco_agent_api::CODEX_ASYNC_QUESTION)
                    && matches!(
                        request.resolution,
                        Some(arco_proto::RequestResolution::Answered { .. })
                    ) => {}
            // Localized here, on the window's thread: history pages are prepared elsewhere.
            ItemKind::Request(request) if request.resolution.is_some() => {
                self.rows.push_back(Row {
                    ordinal,
                    part: 0,
                    block: crate::user_message::resolved_answers(&request)
                        .map(Block::Answered)
                        .unwrap_or_else(|| {
                            Block::Note(crate::document::resolved_request(&request))
                        }),
                });
            }
            ItemKind::Reasoning { text, streaming } => {
                self.insert_thought(ordinal, item.id, item.ts, text, streaming)
            }
            ItemKind::ToolCall(call) => self.insert_tool(
                ordinal,
                item.id,
                item.ts,
                call,
                tool_summary.expect("tool summary computed before insertion"),
            ),
            ItemKind::AgentMessage {
                text,
                streaming: true,
            } => self.insert_stream(ordinal, item.id, &text, prepared),
            _ => self.insert_blocks(item, prepared, false),
        }
    }
    fn insert_thought(
        &mut self,
        ordinal: u64,
        id: String,
        ts: Option<i64>,
        text: String,
        streaming: bool,
    ) {
        use std::collections::hash_map::Entry;
        match self.thoughts.entry(id) {
            Entry::Occupied(mut slot) => {
                slot.get_mut().update(text, streaming, ts);
            }
            Entry::Vacant(slot) => {
                let at = self
                    .thought_rows
                    .binary_search_by(|(other, _)| other.cmp(&ordinal))
                    .unwrap_or_else(|at| at);
                self.thought_rows.insert(at, (ordinal, slot.key().clone()));
                slot.insert(crate::reasoning::Thought::new(text, streaming, ts));
            }
        }
        self.rows.push_back(Row {
            ordinal,
            part: 0,
            block: Block::Thought(String::new()),
        });
    }
    fn insert_tool(
        &mut self,
        ordinal: u64,
        id: String,
        ts: Option<i64>,
        mut call: arco_proto::ToolCall,
        summary: crate::tool_diff::Summary,
    ) {
        use std::collections::hash_map::Entry;
        self.tool_revision += 1;
        self.projection.observe_child_activity(ordinal, &call);
        if let Some(title) = crate::child::tool_title(&call) {
            call.title = title;
        }
        let block = Block::Tool(call.title.clone());
        let picture = if crate::inline_images::is_image_tool(&call)
            && let [arco_proto::ToolContent::Image { mime_type, data }] =
                call.content.as_mut_slice()
            && !data.is_empty()
        {
            Some(crate::document::HistoryImage::generated(
                std::mem::take(mime_type),
                std::mem::take(data),
            ))
        } else {
            None
        };
        let mut tool = crate::tool_log::Tool::with_summary(call, summary);
        tool.picture = picture;
        tool.started = ts.filter(|ts| *ts != 0);
        tool.clock = tool.started.map(crate::tool_log::clock);
        tool.duration = crate::tool_terminal::duration(&tool.call, ts);
        match self.tools.entry(id) {
            Entry::Vacant(slot) => {
                let at = self
                    .tool_rows
                    .binary_search_by(|(other, _)| other.cmp(&ordinal))
                    .unwrap_or_else(|at| at);
                self.tool_rows.insert(at, (ordinal, slot.key().clone()));
                slot.insert(tool);
            }
            Entry::Occupied(mut slot) => {
                tool.revision = slot.get().revision + 1;
                slot.insert(tool);
            }
        }
        self.rows.push_back(Row {
            ordinal,
            part: 0,
            block,
        });
    }
    fn insert_stream(&mut self, ordinal: u64, id: String, text: &str, prepared: Option<Prepared>) {
        let stream = if let Some(Prepared {
            blocks,
            stream: Some(stream),
            ..
        }) = prepared
        {
            self.rows
                .extend(blocks.into_iter().enumerate().map(|(part, block)| Row {
                    ordinal,
                    part,
                    block: crate::document::localize(block),
                }));
            stream
        } else {
            Stream::start(&mut self.rows, ordinal, text)
        };
        self.streaming.insert(id, stream);
    }
    fn insert_blocks(&mut self, item: Item, prepared: Option<Prepared>, prepend: bool) {
        let ordinal = item.ordinal;
        let answer = matches!(item.kind, ItemKind::AgentMessage { .. });
        if let ItemKind::UserMessage { content, from } = &item.kind {
            let parts = prepared
                .map(|p| p.blocks)
                .unwrap_or_else(|| crate::document::prepare_history_user(content, from.as_ref()));
            self.rail.set(&item, &parts);
            let owner = std::sync::Arc::new(item);
            self.actions.set_user(owner.clone());
            let blocks = parts
                .into_iter()
                .map(|part| crate::document::localize_user(part, &owner));
            self.insert_rows(ordinal, prepend, blocks);
        } else if let Some(mut prepared) = prepared {
            if answer && !self.code_open.is_empty() {
                let parts = &mut prepared.blocks;
                // Reopen only fences the reader had explicitly expanded. Walk
                // backwards so inserting rows cannot invalidate pending offsets.
                let mut fence = parts
                    .iter()
                    .filter(|b| matches!(b.content(), Block::CodeHeader(..)))
                    .count();
                for at in (0..parts.len()).rev() {
                    match parts[at].content() {
                        Block::CodeHeader(..) => fence -= 1,
                        Block::CodeFold(_)
                            if fence > 0 && self.code_open.contains(&(ordinal, fence - 1)) =>
                        {
                            crate::document::toggle_code(parts, at);
                        }
                        _ => {}
                    }
                }
            }
            self.insert_rows(
                ordinal,
                prepend,
                prepared.blocks.into_iter().map(crate::document::localize),
            );
        } else {
            let mut parts = blocks(item.kind);
            if answer {
                crate::document::fold_code(&mut parts, |index| {
                    self.code_open.contains(&(ordinal, index))
                });
            }
            self.insert_rows(ordinal, prepend, parts.into_iter());
        }
    }

    fn insert_rows(
        &mut self,
        ordinal: u64,
        prepend: bool,
        parts: impl DoubleEndedIterator<Item = Block> + ExactSizeIterator,
    ) {
        let pictures = &mut self.new_pictures;
        let rows = parts.enumerate().map(|(part, block)| {
            if let Block::InlineImage { path, .. } = block.content() {
                pictures.push(path.clone());
            }
            Row {
                ordinal,
                part,
                block,
            }
        });
        if prepend {
            for row in rows.rev() {
                self.rows.push_front(row);
            }
        } else {
            self.rows.extend(rows);
        }
    }

    pub(crate) fn take_code_open(&mut self) -> super::CodeOpen {
        std::mem::take(&mut self.code_open)
    }

    /// Has the next text that is set show the same code open as another one did.
    pub(crate) fn keep_code_open(&mut self, open: super::CodeOpen) {
        self.code_open = open;
    }

    /// The same in the body of a thought, which has rows of its own behind the one here.
    /// Returns whether the item is a thought.
    fn toggle_thought_code(&mut self, ordinal: u64, part: usize) -> bool {
        let Ok(at) = self
            .thought_rows
            .binary_search_by(|(other, _)| other.cmp(&ordinal))
        else {
            return false;
        };
        let thought = self.thoughts.get_mut(&self.thought_rows[at].1);
        let Some(content) = thought.and_then(|thought| thought.content.as_mut()) else {
            return true;
        };
        // A selection names the rows of the body by the thought's ordinal.
        let old = selected_rows(&self.selection, ordinal, content.rows.iter());
        content.toggle_code(0, part);
        if let Some(old) = old {
            remap_selection(
                &mut self.selection,
                old,
                &content.rows,
                0,
                content.rows.len(),
            );
        }
        true
    }

    /// Opens or folds the long code block whose control is the item's row `part`; only that
    /// item's rows are rebuilt.
    pub(crate) fn toggle_code(&mut self, ordinal: u64, part: usize) {
        if self.toggle_thought_code(ordinal, part) {
            return;
        }
        let (start, end) = (self.bound(ordinal, false), self.bound(ordinal, true));
        if start + part >= end {
            return;
        }
        let selected = selected_rows(
            &self.selection,
            ordinal,
            (start..end).map(|at| &self.rows[at]),
        );
        let suffix = self.rows.split_off(end);
        self.user_folds.invalidate(ordinal, 0);
        let mut blocks: Vec<Block> = self
            .rows
            .split_off(start)
            .into_iter()
            .map(|row| row.block)
            .collect();
        if let Some(header) = crate::document::toggle_code(&mut blocks, part) {
            let index = blocks[..header]
                .iter()
                .filter(|block| matches!(block.content(), Block::CodeHeader(..)))
                .count();
            if !self.code_open.remove(&(ordinal, index)) {
                self.code_open.insert((ordinal, index));
            }
        }
        let rows = blocks.len();
        self.rows
            .extend(blocks.into_iter().enumerate().map(|(part, block)| Row {
                ordinal,
                part,
                block,
            }));
        self.rows.append(suffix);
        if let Some(old) = selected {
            remap_selection(&mut self.selection, old, &self.rows, start, start + rows);
        }
        self.projection.rows_changed(ordinal, rows);
    }
}
