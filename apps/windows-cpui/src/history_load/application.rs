use super::*;

enum LaneStep {
    Waiting,
    Cancelled,
    Applied,
}

impl Conversation {
    pub(crate) fn cancel_main_history(&mut self) {
        // A gap or a discarded update can affect rows beyond the next snapshot's page.
        if self.history.main_resync
            || self.history.main_pending_bytes != 0
            || self.history.earlier(Lane::Main).ahead(self.seq)
        {
            self.timeline.provisional = self.timeline.has_history();
        }
        self.history.cancel(Lane::Main);
        self.pending.clear();
        self.history.main_pending_bytes = 0;
        self.history.main_resync = false;
        self.history.failed = None;
    }

    pub(crate) fn buffer_history_event(&mut self, seq: u64, event: ThreadEvent) {
        if self.history.main_resync || seq <= self.seq {
            return;
        }
        let replay = self.history.lanes[Lane::Main.index()]
            .as_ref()
            .map_or(0, |batch| batch.replay.len() + batch.replaying.len());
        let bytes = event_bytes(&event);
        if self.pending.len() + replay >= PENDING_EVENTS
            || bytes.is_none_or(|bytes| {
                self.history.main_pending_bytes.saturating_add(bytes) > PENDING_BYTES
            })
        {
            self.pending.clear();
            self.history.main_resync = true;
            return;
        }
        let bytes = bytes.unwrap();
        self.history.main_pending_bytes += bytes;
        self.pending.push((seq, event, bytes));
    }

    pub(crate) fn history_event_buffering(&self) -> bool {
        self.opening && !self.history.replaying(Lane::Main)
    }

    #[cfg(test)]
    pub(crate) fn begin_history_open(&mut self, generation: u64, open: ThreadOpenResult) {
        self.install_open(generation, Opening::new(open, None));
    }

    fn take_open_replay(&mut self, page: &Opening) -> VecDeque<(u64, ThreadEvent, usize)> {
        let current = page.snapshot.seq;
        if self.pending.first().is_none_or(|(seq, ..)| *seq > current) {
            return VecDeque::new();
        }
        let mut events = VecDeque::from(std::mem::take(&mut self.pending));
        let prefix = page
            .before
            .filter(|first| self.timeline.oldest.is_some_and(|at| at < *first));
        while let Some((_, event, bytes)) = events.pop_front_if(|(seq, ..)| *seq <= current) {
            self.history.main_pending_bytes -= bytes;
            // The snapshot supersedes the event, but cannot refresh an edit outside its page.
            if let Some(first) = prefix
                && !self.timeline.provisional
            {
                let id = match &event {
                    ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => &item.id,
                    ThreadEvent::TextDelta { item_id, .. } => item_id,
                    _ => continue,
                };
                self.timeline.provisional = self.timeline.ordinal(id).is_some_and(|at| at < first);
            }
        }
        if events.is_empty() {
            // Reuse the buffer for events that arrive during preparation.
            self.pending = events.into();
            VecDeque::new()
        } else {
            events
        }
    }

    pub(crate) fn install_open(&mut self, generation: u64, page: Opening) {
        if generation != self.generation {
            return;
        }
        if self.history.main_resync {
            self.reopen();
            return;
        }
        let loaded = self.timeline.oldest;
        let replay = self.take_open_replay(&page);
        let joins = page.joins(&self.timeline);
        let known = (self.timeline.newest_ordinal(), self.timeline.live_revision);
        let cursor = (page.before, page.snapshot.has_more);
        let (open, work) = page.into_parts();
        self.opening = true;
        self.snapshot_ready = false;
        self.open_error = None;
        self.seq = open.seq;
        self.snapshot_seq = open.seq;
        // The selected summary only affects project classification and parent reveal.
        self.product.sidebar.dirty |= self.product.thread.as_ref().is_none_or(|t| {
            t.id != open.thread.id || t.cwd != open.thread.cwd || t.parent != open.thread.parent
        });
        self.product.thread = Some(open.thread);
        self.report_options(open.options);
        self.product.commands = open.commands;
        self.invalidate_completions();
        self.product.queue = open.queue;
        self.product.usage = open.usage;
        self.product.tools.loads.clear();
        if self.product.options.is_empty() {
            self.load_options(false);
        }
        let batch = self
            .history
            .install(Lane::Main, generation, Kind::Open, work);
        batch.replay = replay;
        if self.timeline.has_history() {
            if !joins || cursor.0 <= self.history_before.or(loaded) {
                batch.cursor = Some(cursor);
            }
            batch.known = Some(known);
            if !joins {
                let mut staged = timeline::Timeline::default();
                staged
                    .projection
                    .set_running(crate::work_projection::at_work(
                        self.product.thread.as_ref(),
                    ));
                batch.staged = Some(staged);
            }
        } else {
            (self.history_before, self.has_more) = cursor;
        }
    }

    pub(crate) fn begin_history_earlier(&mut self, generation: u64, mut page: ThreadItemsResult) {
        if generation != self.generation {
            return;
        }
        self.loading = true;
        let before = page.items.iter().map(|item| item.ordinal).min();
        let cursor = (
            before.or(self.history_before),
            page.has_more && before.is_some(),
        );
        if !self
            .history
            .earlier(Lane::Main)
            .reconcile(&self.timeline, self.seq, &mut page)
        {
            self.timeline.provisional = true;
            self.reopen();
            return;
        }
        self.history
            .begin(Lane::Main, generation, Kind::Earlier, page.items)
            .cursor = Some(cursor);
    }

    pub(crate) fn start_child_history(&mut self, epoch: u64, kind: Kind, items: Vec<Item>) {
        self.history.begin(Lane::Child, epoch, kind, items);
    }

    pub(crate) fn poll_history(&mut self, waker: Waker) -> Option<Duration> {
        let main = self.timeline.poll_final_messages(&waker);
        let child = self.poll_child_final(&waker);
        let past = self.poll_past_page(&waker);
        let delay = self.poll_history_with_clock(waker, Instant::now);
        let delay = delay.into_iter().chain(past).min();
        if main || child {
            Some(delay.unwrap_or(APPLY_PAUSE).min(APPLY_PAUSE))
        } else {
            delay
        }
    }

    #[cfg(test)]
    pub(crate) fn finish_history_for_test(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.history.lanes.iter().any(Option::is_some) {
            assert!(
                Instant::now() < deadline,
                "history preparation did not complete"
            );
            self.poll_history(Waker::new(|| {}));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn poll_history_with_clock(
        &mut self,
        waker: Waker,
        mut now: impl FnMut() -> Instant,
    ) -> Option<Duration> {
        if self.shutting_down() {
            self.cancel_main_history();
            self.history.cancel(Lane::Child);
            return None;
        }
        if self.history.main_resync {
            self.reopen();
        }
        if !self.history.lanes.iter().any(Option::is_some) {
            return None;
        }
        let started = now();
        if let Some(due) = self.history.due.filter(|due| started < *due) {
            return Some(due - started);
        }
        // Both lanes are idle once each was visited without progress: empty, or waiting for the
        // worker, which wakes the app when it is done.
        let mut idle = 0;
        let mut applied = false;
        let mut spent = false;
        while idle < 2 {
            if applied && now().saturating_duration_since(started) >= APPLY_TIME {
                spent = true;
                break;
            }
            match self.poll_lane(&waker) {
                LaneStep::Waiting => idle += 1,
                LaneStep::Cancelled => continue,
                LaneStep::Applied => {
                    idle = 0;
                    applied = true;
                }
            }
        }
        let queued = self
            .history
            .lanes
            .iter()
            .flatten()
            .any(|batch| batch.waiting.is_some());
        if queued || (spent && self.history.lanes.iter().any(Option::is_some)) {
            let due = now() + APPLY_PAUSE;
            self.history.due = Some(due);
            if let Some(backend) = &mut self.backend {
                backend.defer_updates(due);
            }
            Some(APPLY_PAUSE)
        } else {
            self.history.due = None;
            None
        }
    }

    fn poll_lane(&mut self, waker: &Waker) -> LaneStep {
        let lane = if self.history.next_lane == 0 {
            Lane::Main
        } else {
            Lane::Child
        };
        self.history.next_lane ^= 1;
        let Some(generation) = self.history.lanes[lane.index()]
            .as_ref()
            .map(|batch| batch.generation)
        else {
            return LaneStep::Waiting;
        };
        let current = match lane {
            Lane::Main => generation == self.generation,
            Lane::Child => self.child_history_current(generation),
        };
        if !current {
            self.history.cancel(lane);
            return LaneStep::Cancelled;
        }
        match self.history.prepare(lane, waker) {
            Ok(false) => LaneStep::Waiting,
            Err(error) => {
                self.history_error(lane, error);
                LaneStep::Cancelled
            }
            Ok(true) => {
                self.apply_history_step(lane);
                LaneStep::Applied
            }
        }
    }

    fn history_error(&mut self, lane: Lane, error: String) {
        let batch = self.history.lanes[lane.index()].as_ref().unwrap();
        let kind = batch.kind;
        match lane {
            Lane::Main => {
                let page_failed = batch.cursor.is_some();
                self.fail_open(&error);
                if kind == Kind::Earlier {
                    self.reopen();
                    // A bookmark must not keep requesting the page that just failed.
                    if page_failed {
                        self.history.failed = Some(error.clone());
                    }
                }
                self.report(error);
            }
            Lane::Child => {
                self.child_history_failed(kind, error);
            }
        }
    }

    fn apply_history_step(&mut self, lane: Lane) {
        let batch = self.history.lanes[lane.index()].as_mut().unwrap();
        let ready = batch.ready.as_mut().unwrap();
        let Some(chunk) = ready.front_mut() else {
            self.advance_history_replay(lane);
            return;
        };
        let prepared = chunk
            .pop_front()
            .expect("only nonempty history chunks are queued");
        if chunk.is_empty() {
            ready.pop_front();
        }
        // Finishing an idle page is bookkeeping. Do it in the current frame
        // even if the final item used the budget, without starting more work.
        let finish = lane == Lane::Main
            && ready.is_empty()
            && batch.replay.is_empty()
            && self.pending.is_empty()
            && batch.replaying.is_empty();
        let replayed = batch.replaying.pop_front();
        let replay_seq = replayed.map(|(seq, _)| seq);
        if lane == Lane::Main
            && let Some((_, bytes)) = replayed
        {
            self.history.main_pending_bytes = self.history.main_pending_bytes.saturating_sub(bytes);
        }
        match lane {
            Lane::Main => self.apply_main_history(replay_seq, prepared),
            Lane::Child => {
                self.child_apply_history_item(replay_seq, prepared.item, prepared.prepared)
            }
        }
        if finish {
            self.advance_history_replay(lane);
        }
    }

    fn apply_main_history(
        &mut self,
        replay_seq: Option<u64>,
        PreparedItem { item, prepared }: PreparedItem,
    ) {
        if let Some(seq) = replay_seq {
            if seq <= self.seq {
                return;
            }
            if seq != self.seq + 1 {
                self.reopen();
                return;
            }
            self.seq = seq;
            self.product.tools.raw.dirty = true;
        } else if self.loading && !self.timeline.accepts_earlier(&item) {
            // A live replacement overtook preparation of this page.
            return;
        }
        if let arco_proto::ItemKind::Request(request) = &item.kind
            && request.resolution.is_some()
        {
            self.product
                .composer
                .question_drafts
                .remove(&(self.selected.clone(), item.id.clone()));
        }
        self.ensure_linked_children(&item);
        let target = self.history.lanes[Lane::Main.index()]
            .as_mut()
            .and_then(|batch| batch.staged.as_mut())
            .unwrap_or(&mut self.timeline);
        target
            .projection
            .set_running(crate::work_projection::at_work(
                self.product.thread.as_ref(),
            ));
        self.history.earlier[Lane::Main.index()].apply(target, item, prepared);
    }

    /// A cancelled or failed page must leave the previous cursor available for a re-open.
    fn finish_page(&mut self) {
        let Some(batch) = self.history.lanes[Lane::Main.index()].as_mut() else {
            return;
        };
        if let Some(cursor) = batch.cursor.take() {
            (self.history_before, self.has_more) = cursor;
        }
        let Some((newest, revision)) = batch.known.take() else {
            return;
        };
        if let Some(staged) = batch.staged.take() {
            // Answer revisions restart at one in a replacement index. The next frame must
            // clear the old document selection even if thread and range have not changed.
            self.product.composer.selection_actions = Default::default();
            self.timeline = staged;
            // Someone who reads further up goes on there once that is loaded again.
            let place = self.bookmarks.get(&self.selected).copied();
            let here = |at| self.timeline.projection.contains(at);
            let place = place.filter(|place| place.ordinal().is_some_and(|at| !here(at)));
            self.restore = self.restore.or(place);
        }
        let grown = self.timeline.newest_ordinal() > newest;
        self.timeline.live_revision = revision + u64::from(grown);
    }

    fn advance_history_replay(&mut self, lane: Lane) {
        if lane == Lane::Main {
            self.finish_page();
        }
        let current = match lane {
            Lane::Main => self.seq,
            Lane::Child => self.child_history_seq(),
        };
        if let Some(seq) = self.next_replay(lane, current) {
            if seq == current + 1 {
                self.replay_buffered_events(lane, seq);
            } else {
                // Something in between is missing, so preparing the rest is of no use.
                match lane {
                    Lane::Main => self.reopen(),
                    Lane::Child => self.reload_child(),
                }
            }
        } else if let Some(batch) = self.history.lanes[lane.index()].take() {
            if batch.kind == Kind::Earlier {
                self.history.earlier(lane).finish_read();
            }
            match lane {
                Lane::Main => {
                    if batch.kind == Kind::Open {
                        self.opening = false;
                        self.snapshot_ready = true;
                        self.resolve_search_jump();
                    } else {
                        self.loading = false;
                    }
                    self.refresh_turn_review();
                }
                Lane::Child => self.child_history_finished(batch.kind),
            }
        }
    }

    /// Drops the buffered events that `current` already covers, before any of them is prepared,
    /// and gives the number of the first one that is left.
    fn next_replay(&mut self, lane: Lane, current: u64) -> Option<u64> {
        loop {
            let batch = self.history.lanes[lane.index()].as_mut()?;
            let mut covered = 0;
            while let Some((_, _, bytes)) = batch.replay.pop_front_if(|(seq, ..)| *seq <= current) {
                covered += bytes;
            }
            let next = batch.replay.front().map(|(seq, ..)| *seq);
            if lane == Lane::Main {
                self.history.main_pending_bytes =
                    self.history.main_pending_bytes.saturating_sub(covered);
            }
            if next.is_some() {
                return next;
            }
            let pending = match lane {
                Lane::Main => std::mem::take(&mut self.pending),
                Lane::Child => self.take_child_history_events(),
            };
            if pending.is_empty() {
                return None;
            }
            // Take over the allocation, including the original byte charge.
            self.history.lanes[lane.index()].as_mut()?.replay = pending.into();
        }
    }

    /// Replays the next event, which is `first`. Items that follow each other are prepared
    /// together. Each still applies under its own number and keeps its byte charge until then.
    fn replay_buffered_events(&mut self, lane: Lane, first: u64) {
        let batch = self.history.lanes[lane.index()].as_mut().unwrap();
        let mut items = Vec::new();
        while items.len() < REPLAY_ITEMS {
            let expected = first + items.len() as u64;
            let next = batch.replay.pop_front_if(|(seq, event, _)| {
                *seq == expected
                    && matches!(
                        event,
                        ThreadEvent::ItemAdded { .. } | ThreadEvent::ItemUpdated { .. }
                    )
            });
            let Some((
                seq,
                ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item },
                bytes,
            )) = next
            else {
                break;
            };
            items.push(item);
            batch.replaying.push_back((seq, bytes));
        }
        if !items.is_empty() {
            let (result, receiver) = oneshot::channel();
            batch.result = receiver;
            batch.waiting = Some(Job {
                items,
                cancelled: batch.cancelled.clone(),
                result,
                waker: None,
            });
            batch.ready = None;
            return;
        }
        let Some((seq, event, bytes)) = batch.replay.pop_front() else {
            return;
        };
        if lane == Lane::Main {
            self.history.main_pending_bytes = self.history.main_pending_bytes.saturating_sub(bytes);
        }
        self.history.replaying = Some(lane);
        match lane {
            Lane::Main => self.event(seq, event),
            Lane::Child => self.replay_child_history_event(seq, event),
        }
        self.history.replaying = None;
    }
}
