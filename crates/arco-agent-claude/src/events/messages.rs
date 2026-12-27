use super::*;

/// A child's text shows inside the call that started it, so each update carries everything that the
/// child did. New text waits until there is this much of it, or an eighth of what shows already.
/// The updates then stay in proportion to the text, however small its pieces are.
const TEXT_STEP: usize = 256;

fn is_text_delta(row: &Value) -> bool {
    row["type"] == "stream_event" && row["event"]["type"] == "content_block_delta"
}

impl Timeline {
    pub fn for_history() -> Self {
        Self {
            historical: true,
            ..Self::default()
        }
    }

    pub fn take_last_assistant_uuid(&mut self) -> Option<String> {
        self.last_assistant_ts = None;
        self.last_assistant_uuid.take()
    }

    pub fn take_interrupted(&mut self) -> bool {
        std::mem::take(&mut self.interrupted)
    }

    pub fn finish_history_turn(&mut self, events: &mut Vec<SessionEvent>) {
        let ts = self.last_assistant_ts;
        let interrupted = self.take_interrupted();
        let uuid = self
            .take_last_assistant_uuid()
            .or_else(|| self.turn.clone().filter(|_| interrupted));
        if let Some(uuid) = uuid {
            events.push(SessionEvent::Item(ItemDraft {
                id: format!("turn:{uuid}"),
                ts,
                turn_id: Some(uuid),
                kind: ItemKind::TurnEnd {
                    stop_reason: if interrupted {
                        StopReason::Cancelled
                    } else {
                        StopReason::EndTurn
                    },
                    usage: None,
                    duration_ms: None,
                },
            }));
        }
    }

    pub fn tool_turn(&self, id: &str) -> Option<String> {
        self.calls.get(id)?.draft.turn_id.clone()
    }

    pub fn user(
        &mut self,
        id: &str,
        content: Vec<ContentBlock>,
        steering: bool,
        events: &mut Vec<SessionEvent>,
    ) {
        if !steering {
            self.message_user(id, content, None, None, events);
        } else if self.users.insert(id.into()) {
            // Keep the active turn and its last assistant UUID for usage and history.
            self.emit(
                self.draft(id.to_owned(), None, ItemKind::user(content)),
                None,
                events,
            );
        }
    }

    pub fn message(&mut self, row: &Value, parent: Option<&str>, events: &mut Vec<SessionEvent>) {
        let id = string(row, "uuid");
        let message = &row["message"];
        let content = &message["content"];
        let ts = timestamp(row);
        if row["type"] == "user" {
            for result in content.as_array().into_iter().flatten() {
                if result["type"] == "tool_result" {
                    self.complete_call(row, result, events);
                }
            }
            if synthetic_user(row) {
                return;
            }
            if id.is_some_and(|id| self.users.contains(id)) || row["isReplay"] == true {
                return;
            }
            let blocks = user_content(content);
            if let Some(injected) = injected_user(content, &blocks) {
                self.injected_notice(injected, id, parent, ts, events);
            } else if let Some(id) = id {
                self.message_user(id, blocks, parent, ts, events);
            }
        } else if row["type"] == "assistant" {
            let Some(id) = id else {
                return;
            };
            if parent.is_none() {
                self.last_assistant_uuid = Some(id.into());
                self.last_assistant_ts = ts;
            }
            let message_id = string(message, "id").unwrap_or(id);
            let mut index = row["apiBlockIndex"]
                .as_u64()
                .map(|index| index as usize)
                .unwrap_or_else(|| *self.message_indices.get(message_id).unwrap_or(&0));
            for block in content.as_array().into_iter().flatten() {
                let block_index = index;
                index += 1;
                let partial = self.take_partial(parent, message_id, block_index);
                if let Some(mut kind) = text_kind(block, false) {
                    if Self::merge_reasoning(&mut kind, &partial) {
                        continue;
                    }
                    let mut draft = partial.unwrap_or_else(|| {
                        self.draft(format!("{message_id}:{block_index}"), ts, kind.clone())
                    });
                    draft.kind = kind;
                    draft.ts = ts.or(draft.ts);
                    self.emit(draft, parent, events);
                } else if block["type"] == "tool_use" {
                    self.open_call(block, parent, ts, events);
                }
            }
            self.message_indices
                .entry(message_id.into())
                .and_modify(|known| *known = (*known).max(index))
                .or_insert(index);
        }
    }

    fn merge_reasoning(kind: &mut ItemKind, partial: &Option<ItemDraft>) -> bool {
        if let ItemKind::Reasoning { text, .. } = kind
            && text.trim().is_empty()
        {
            let Some(ItemDraft {
                kind: ItemKind::Reasoning { text: streamed, .. },
                ..
            }) = partial
            else {
                return true;
            };
            text.clone_from(streamed);
        }
        false
    }

    fn take_partial(
        &mut self,
        parent: Option<&str>,
        message_id: &str,
        block_index: usize,
    ) -> Option<arco_agent_api::ItemDraft> {
        self.streams
            .get_mut(&parent.map(str::to_owned))
            .filter(|stream| stream.message == message_id)
            .and_then(|stream| stream.blocks.remove(&block_index))
            .filter(|block| block.emitted)
            .map(|block| block.draft)
    }

    pub(super) fn message_user(
        &mut self,
        id: &str,
        content: Vec<ContentBlock>,
        parent: Option<&str>,
        ts: Option<i64>,
        events: &mut Vec<SessionEvent>,
    ) {
        if content.is_empty() || !self.users.insert(id.into()) {
            return;
        }
        if parent.is_none() {
            if self.historical {
                self.finish_history_turn(events);
            } else {
                self.take_last_assistant_uuid();
                self.interrupted = false;
            }
            self.turn = Some(id.into());
        }
        self.emit(
            self.draft(id.to_owned(), ts, ItemKind::user(content)),
            parent,
            events,
        );
    }

    /// Shows all that the children wrote before a row that is more than another piece of text.
    pub fn before(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        if !is_text_delta(row) {
            self.show_text(events);
        }
    }

    /// Whether a child wrote something that does not show yet.
    pub fn text_waits(&self) -> bool {
        self.text_waits
    }

    /// Brings the calls up to date with what their children wrote.
    pub fn show_text(&mut self, events: &mut Vec<SessionEvent>) {
        if !std::mem::take(&mut self.text_waits) {
            return;
        }
        let mut waiting = Vec::new();
        for (parent, stream) in &mut self.streams {
            let Some(parent) = parent else { continue };
            for block in stream.blocks.values_mut().filter(|block| block.emitted) {
                let written = block.text_len();
                if written > block.shown {
                    block.shown = written;
                    waiting.push((parent.clone(), block.draft.clone()));
                }
            }
        }
        for (parent, draft) in waiting {
            self.emit(draft, Some(&parent), events);
        }
    }

    pub fn stream(&mut self, row: &Value, events: &mut Vec<SessionEvent>) {
        let parent = string(row, "parent_tool_use_id");
        let parent_key = parent.map(str::to_owned);
        let event = &row["event"];
        if event["type"] == "message_start" {
            if let Some(message) = string(&event["message"], "id") {
                if self.historical
                    && let Some(previous) = self.streams.remove(&parent_key)
                {
                    self.finish_stream(previous, parent, events);
                }
                self.streams.insert(
                    parent_key,
                    Stream {
                        message: message.to_owned(),
                        ..Stream::default()
                    },
                );
            }
            return;
        }
        let Some(index) = event["index"].as_u64().map(|index| index as usize) else {
            return;
        };
        if event["type"] == "content_block_start" {
            let Some(kind) = text_kind(&event["content_block"], true) else {
                return;
            };
            let Some(stream) = self.streams.get(&parent_key) else {
                return;
            };
            let draft = self.draft(format!("{}:{index}", stream.message), None, kind);
            let emitted =
                !matches!(&draft.kind, ItemKind::Reasoning { text, .. } if text.trim().is_empty());
            self.streams.get_mut(&parent_key).unwrap().blocks.insert(
                index,
                StreamBlock {
                    draft: draft.clone(),
                    emitted,
                    shown: 0,
                },
            );
            if emitted {
                self.emit(draft, parent, events);
            }
        } else if event["type"] == "content_block_delta" {
            self.stream_delta(event, parent, parent_key, index, events);
        }
    }

    fn stream_delta(
        &mut self,
        event: &Value,
        parent: Option<&str>,
        parent_key: Option<String>,
        index: usize,
        events: &mut Vec<SessionEvent>,
    ) {
        let delta = &event["delta"];
        let Some(delta) = (match string(delta, "type") {
            Some("text_delta") => string(delta, "text"),
            Some("thinking_delta") => string(delta, "thinking"),
            _ => None,
        })
        .filter(|delta| !delta.is_empty()) else {
            return;
        };
        let Some(block) = self
            .streams
            .get_mut(&parent_key)
            .and_then(|stream| stream.blocks.get_mut(&index))
        else {
            return;
        };
        if let ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } =
            &mut block.draft.kind
        {
            text.push_str(delta);
            if !block.emitted && text.trim().is_empty() {
                return;
            }
        }
        if self.historical && parent.is_some() && block.emitted {
            return;
        }
        if parent.is_some() && block.emitted && block.shown > 0 {
            let waiting = block.text_len() - block.shown;
            if waiting < TEXT_STEP.max(block.shown / 8) {
                self.text_waits = true;
                return;
            }
        }
        if !block.emitted || parent.is_some() {
            block.emitted = true;
            block.shown = block.text_len();
            let draft = block.draft.clone();
            self.emit(draft, parent, events);
        } else {
            events.push(SessionEvent::TextDelta {
                item_id: block.draft.id.clone(),
                delta: delta.into(),
            });
        }
    }

    pub fn finish_streams(&mut self, events: &mut Vec<SessionEvent>) {
        for (parent, stream) in std::mem::take(&mut self.streams) {
            if arco_agent_api::blocking::cancelled() {
                return;
            }
            self.finish_stream(stream, parent.as_deref(), events);
        }
    }

    pub(super) fn finish_stream(
        &mut self,
        stream: Stream,
        parent: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) {
        for block in stream.blocks.into_values().filter(|block| block.emitted) {
            let mut draft = block.draft;
            if let ItemKind::AgentMessage { streaming, .. }
            | ItemKind::Reasoning { streaming, .. } = &mut draft.kind
            {
                *streaming = false;
            }
            self.emit(draft, parent, events);
        }
    }

    pub fn draft(&self, id: String, ts: Option<i64>, kind: ItemKind) -> ItemDraft {
        ItemDraft {
            id,
            ts,
            turn_id: self.turn.clone(),
            kind,
        }
    }
}

impl StreamBlock {
    fn text_len(&self) -> usize {
        match &self.draft.kind {
            ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => text.len(),
            _ => 0,
        }
    }
}
