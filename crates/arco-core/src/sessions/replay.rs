use super::{
    AgentError, Arc, ContentBlock, ErrorCode, HashMap, HashSet, ItemDraft, ItemKind, Result,
    ThreadEvent, ThreadStatus, ThreadUsage, Timeline, Transcript, VecDeque,
};

impl Timeline {
    pub(super) fn clear_items(&mut self) {
        if self.family.parent.is_some() && !self.paged_history {
            self.asks.stored = Some(self.unread_turns());
            self.asks.unread.clear();
            self.asks.seen = None;
            self.asks.ended_by_parent = None;
        }
        self.guidance.forget_items();
        self.size_cache = None;
        self.history_view = None;
        self.index_source += 1;
        self.index_pending.reset_items();
        if let Some(items) = Arc::get_mut(&mut self.items) {
            items.clear();
        } else {
            self.items = Arc::default();
        }
        self.by_id.clear();
        self.pending.clear();
        self.suggested_reply = None;
        self.suggested_answer = None;
        self.suggestion_progress = false;
        self.no_suggestion.clear();
        self.native_children.clear();
        self.native_user_ids.clear();
        self.confirmed_turn_ends.clear();
        self.usage = ThreadUsage::default();
        self.status = ThreadStatus::Idle;
        self.session_items = false;
        self.unconfirmed = false;
    }

    /// A store with its own item IDs has not yet recorded every prompt of the session that just
    /// ended, or the end of its last turn, so replacing the session's items with it would hide
    /// the latest turns.
    pub(super) fn store_behind(&self, transcript: &Transcript) -> bool {
        /// Prompts, and whether the last one's turn has ended.
        fn progress<'a>(
            kinds: impl DoubleEndedIterator<Item = &'a ItemKind> + Clone,
        ) -> (usize, bool) {
            let prompts = kinds
                .clone()
                .filter(|kind| matches!(kind, ItemKind::UserMessage { .. }))
                .count();
            let ended = kinds
                .rev()
                .take_while(|kind| !matches!(kind, ItemKind::UserMessage { .. }))
                .any(|kind| matches!(kind, ItemKind::TurnEnd { .. }));
            (prompts, ended)
        }
        if !transcript.store_ids || !self.session_items {
            return false;
        }
        let (stored, stored_ended) = progress(transcript.items.iter().map(|draft| &draft.kind));
        let (seen, seen_ended) = progress(self.items.iter().map(|item| &item.kind));
        stored < seen || (stored == seen && seen_ended && !stored_ended)
    }

    /// Replaces the timeline with stored history whose IDs cannot be matched to the session's.
    /// The sequence number it skips makes clients reopen the thread rather than patch it.
    pub(super) fn rebuild(&mut self, transcript: Transcript) {
        self.clear_items();
        self.load_items(transcript.items);
        self.merge_history_usage(transcript.usage);
        self.update_status();
        self.events.clear();
        self.seq += 1;
        self.history_since = self.seq;
    }

    pub(super) fn check_history_seq(&self, snapshot: Option<u64>) -> Result<()> {
        if snapshot.is_some_and(|seq| seq < self.history_since) {
            return Err(AgentError::new(
                ErrorCode::HistoryChanged,
                "Reopen the thread before paging",
            ));
        }
        Ok(())
    }

    pub(super) fn merge_history_usage(&mut self, usage: ThreadUsage) {
        if usage.last_turn.is_some() {
            self.usage.last_turn = usage.last_turn;
        }
        if usage.total.is_some() {
            self.usage.total = usage.total;
        }
    }

    pub(super) fn merge_history(&mut self, mut drafts: Vec<ItemDraft>) -> Vec<ThreadEvent> {
        self.match_ids(&mut drafts);
        self.merge_drafts(drafts)
    }

    /// Gives stored messages the IDs under which the timeline already has them.
    fn match_ids(&self, drafts: &mut Vec<ItemDraft>) {
        if drafts.iter().any(|draft| {
            draft
                .turn_id
                .as_deref()
                .is_some_and(|id| id.starts_with("replay:"))
        }) {
            self.align_acp_replay(drafts);
        }
        self.reuse_live_user_ids(drafts);
    }

    /// Takes the agent's history for a conversation shown from Arco's copy, and returns what
    /// clients have to be told. `None` when it no longer begins with the copy: the timeline was
    /// rebuilt, and clients reopen it.
    pub(super) fn confirm(&mut self, mut transcript: Transcript) -> Option<Vec<ThreadEvent>> {
        self.unconfirmed = false;
        self.match_ids(&mut transcript.items);
        let mut seen = HashSet::new();
        let mut ids = transcript
            .items
            .iter()
            .map(|draft| draft.id.as_str())
            .filter(|id| seen.insert(*id));
        if !self
            .items
            .iter()
            .all(|item| ids.next() == Some(item.id.as_str()))
        {
            self.rebuild(transcript);
            return None;
        }
        let events = self.merge_drafts(transcript.items);
        Some(self.finish_merge(events, transcript.usage))
    }

    /// Merges stored history into the timeline and returns what clients have to be told.
    pub(super) fn absorb(&mut self, transcript: Transcript) -> Vec<ThreadEvent> {
        let events = self.merge_history(transcript.items);
        self.finish_merge(events, transcript.usage)
    }

    fn finish_merge(
        &mut self,
        mut events: Vec<ThreadEvent>,
        usage: ThreadUsage,
    ) -> Vec<ThreadEvent> {
        let before = self.usage.clone();
        self.merge_history_usage(usage);
        if self.usage != before {
            let usage = self.usage.clone();
            events.push(ThreadEvent::Usage { usage });
        }
        self.update_status();
        events
    }

    fn merge_drafts(&mut self, drafts: Vec<ItemDraft>) -> Vec<ThreadEvent> {
        let mut events = Vec::new();
        for mut draft in drafts {
            if let Some(existing) = self.by_id.get(&draft.id).map(|&index| &self.items[index]) {
                // Native history flattens an async question to Markdown, including after an answer.
                if matches!(&existing.kind, ItemKind::Request(r) if self.async_question(&r.request_id))
                    && matches!(draft.kind, ItemKind::AgentMessage { .. })
                {
                    continue;
                }
                draft.ts = draft.ts.or(existing.ts);
                if self.summary.agent_id == "deepseek"
                    && let (ItemKind::ToolCall(stored), ItemKind::ToolCall(live)) =
                        (&mut draft.kind, &existing.kind)
                {
                    let mut merged = live.clone();
                    // The live row includes inferred links. Only the provider's IDs
                    // may become evidence when the merged row is indexed again.
                    merged.child_thread_ids = self
                        .native_children
                        .get(&live.call_id)
                        .cloned()
                        .unwrap_or_else(|| std::mem::take(&mut stored.child_thread_ids));
                    if !matches!(
                        live.status,
                        arco_proto::ToolStatus::Completed | arco_proto::ToolStatus::Failed
                    ) {
                        merged.status = stored.status;
                    }
                    if merged.input.is_none() {
                        merged.input = stored.input.take();
                    }
                    if merged.output.is_none() {
                        merged.output = stored.output.take();
                    }
                    if merged.content.is_empty() {
                        std::mem::swap(&mut merged.content, &mut stored.content);
                    }
                    *stored = merged;
                }
                if let (
                    ItemKind::TurnEnd {
                        usage, duration_ms, ..
                    },
                    ItemKind::TurnEnd {
                        usage: old_usage,
                        duration_ms: old_duration,
                        ..
                    },
                ) = (&mut draft.kind, &existing.kind)
                {
                    *usage = usage.take().or_else(|| old_usage.clone());
                    *duration_ms = duration_ms.or(*old_duration);
                }
            }
            if let Some(event) = self.apply_item(draft, true, true) {
                events.push(event);
            }
        }
        events
    }

    fn reuse_live_user_ids(&self, drafts: &mut Vec<ItemDraft>) {
        if !self.has_unmatched_user(drafts) {
            return;
        }

        let last: HashMap<_, _> = drafts
            .iter()
            .enumerate()
            .map(|(at, draft)| (draft.id.as_str(), at))
            .collect();
        let turns: HashSet<_> = drafts
            .iter()
            .filter_map(|draft| draft.turn_id.as_deref())
            .collect();
        let mut candidates: HashMap<&[ContentBlock], Matches<'_>> = HashMap::new();
        for (index, item) in self.items.iter().enumerate() {
            if let ItemKind::UserMessage { content, .. } = &item.kind {
                if last.contains_key(item.id.as_str()) {
                    continue;
                }
                let matched = candidates.entry(content).or_default();
                matched.all.push_back(index);
                let turn = item.turn_id.as_deref().filter(|id| turns.contains(*id));
                matched.by_turn.entry(turn).or_default().push_back(index);
            }
        }
        if candidates.is_empty() {
            return;
        }
        // Match the final text first so replaying an edit does not steal another
        // local message that still has the original text.
        let mut claimed = HashSet::new();
        let mut aliases = HashMap::new();
        let mut updates = Vec::new();
        let mut revisions = Vec::new();
        for (at, draft) in drafts.iter().enumerate() {
            let ItemKind::UserMessage { .. } = &draft.kind else {
                continue;
            };
            if self.by_id.contains_key(&draft.id) {
                continue;
            }
            let (first, matched) = aliases.entry(draft.id.as_str()).or_insert((at, false));
            if at != *first {
                revisions.push((*first, at));
            }
            if *matched {
                continue;
            }
            let mut find = |position: usize| {
                let version = &drafts[position];
                let ItemKind::UserMessage { content, .. } = &version.kind else {
                    return None;
                };
                candidates
                    .get_mut(content.as_slice())?
                    .find(version.turn_id.as_deref(), &claimed)
            };
            let latest = last[draft.id.as_str()];
            let preferred = if at == *first && at != latest {
                find(latest)
            } else {
                None
            };
            if let Some(index) = preferred.or_else(|| find(at)) {
                *matched = true;
                claimed.insert(index);
                updates.push((*first, index));
            }
        }
        // Keep one row in its original position. A revision may omit the timestamp.
        for &(first, later) in &revisions {
            drafts[later].ts = drafts[later].ts.or(drafts[first].ts);
            drafts.swap(first, later);
        }
        for (at, index) in updates {
            let draft = &mut drafts[at];
            let existing = &self.items[index];
            draft.id.clone_from(&existing.id);
            draft.ts = draft.ts.or(existing.ts);
        }
        if !revisions.is_empty() {
            let mut remove = revisions.into_iter().map(|(_, at)| at).peekable();
            let mut at = 0;
            drafts.retain(|_| {
                let keep = remove.next_if_eq(&at).is_none();
                at += 1;
                keep
            });
        }
    }

    fn has_unmatched_user(&self, drafts: &[ItemDraft]) -> bool {
        drafts.iter().any(|draft| {
            matches!(draft.kind, ItemKind::UserMessage { .. })
                && !self.by_id.contains_key(&draft.id)
        })
    }

    fn matches_deepseek_image_message(&self, stored: &ItemKind, live: &ItemKind) -> bool {
        if self.summary.agent_id != "deepseek" {
            return false;
        }
        let (
            ItemKind::UserMessage {
                content: stored, ..
            },
            ItemKind::UserMessage { content: live, .. },
        ) = (stored, live)
        else {
            return false;
        };
        stored.len() == live.len()
            && stored.iter().zip(live).all(|(stored, live)| {
                stored == live
                    || matches!((stored, live), (
                ContentBlock::Image { mime_type: stored, data: None, uri: None },
                ContentBlock::Image { mime_type: live, .. }
            ) if stored == live)
            })
    }

    fn align_acp_replay(&self, drafts: &mut Vec<ItemDraft>) {
        let mut messages = HashMap::new();
        let mut turns = HashMap::new();
        let native_ids: HashSet<_> = drafts.iter().map(|draft| draft.id.as_str()).collect();
        for (stored, live) in drafts
            .iter()
            .filter(|draft| Self::replay_message(&draft.kind))
            .zip(
                self.items
                    .iter()
                    .filter(|item| Self::replay_message(&item.kind)),
            )
        {
            if !self.replay_matches(stored, live, &native_ids) {
                break;
            }
            messages.insert(stored.id.clone(), live);
            if let (Some(stored_turn), Some(live_turn)) = (&stored.turn_id, &live.turn_id) {
                turns.insert(stored_turn.clone(), live_turn);
            }
        }
        let endings: HashMap<_, _> = self
            .items
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::TurnEnd { .. }))
            .filter_map(|item| Some((item.turn_id.as_ref()?, item)))
            .collect();
        let mut represented_endings = HashSet::new();
        drafts.retain_mut(|draft| {
            if let Some(live) = messages.get(&draft.id) {
                draft.id.clone_from(&live.id);
                draft.ts = draft.ts.or(live.ts);
                if self.matches_deepseek_image_message(&draft.kind, &live.kind) {
                    draft.kind = live.kind.clone();
                }
            }
            if let Some(turn) = draft.turn_id.as_ref().and_then(|id| turns.get(id)) {
                draft.turn_id = Some((*turn).clone());
                if matches!(draft.kind, ItemKind::TurnEnd { .. }) {
                    if !represented_endings.insert(*turn) {
                        return false;
                    }
                    if let Some(live) = endings.get(turn) {
                        Self::merge_turn_end(draft, live);
                    }
                }
            }
            true
        });
    }

    fn merge_turn_end(draft: &mut ItemDraft, live: &arco_proto::Item) {
        draft.id.clone_from(&live.id);
        if let (
            ItemKind::TurnEnd {
                usage,
                duration_ms,
                stop_reason,
            },
            ItemKind::TurnEnd {
                usage: old_usage,
                duration_ms: old_duration,
                stop_reason: old_reason,
            },
        ) = (&mut draft.kind, &live.kind)
        {
            *usage = usage.take().or_else(|| old_usage.clone());
            *duration_ms = duration_ms.or(*old_duration);
            *stop_reason = *old_reason;
        }
        draft.ts = draft.ts.or(live.ts);
    }

    fn replay_message(kind: &ItemKind) -> bool {
        matches!(
            kind,
            ItemKind::UserMessage { .. } | ItemKind::AgentMessage { .. }
        )
    }

    fn replay_matches(
        &self,
        stored: &ItemDraft,
        live: &arco_proto::Item,
        native_ids: &HashSet<&str>,
    ) -> bool {
        // Only the core knows who wrote a message.
        let same = match (&stored.kind, &live.kind) {
            (
                ItemKind::UserMessage {
                    content: stored, ..
                },
                ItemKind::UserMessage { content: live, .. },
            ) => stored == live,
            (stored, live) => stored == live,
        };
        stored.id == live.id
            || ((same || self.matches_deepseek_image_message(&stored.kind, &live.kind))
                && !native_ids.contains(live.id.as_str())
                && !self.by_id.contains_key(&stored.id))
    }
}

#[derive(Default)]
struct Matches<'a> {
    all: VecDeque<usize>,
    by_turn: HashMap<Option<&'a str>, VecDeque<usize>>,
}

impl<'a> Matches<'a> {
    fn find(&mut self, turn: Option<&'a str>, claimed: &HashSet<usize>) -> Option<usize> {
        let first = |items: &mut VecDeque<usize>| {
            while items.front().is_some_and(|index| claimed.contains(index)) {
                items.pop_front();
            }
            items.front().copied()
        };
        let Some(turn) = turn else {
            return first(&mut self.all);
        };
        [None, Some(turn)]
            .into_iter()
            .filter_map(|key| self.by_turn.get_mut(&key).and_then(first))
            .min()
    }
}
