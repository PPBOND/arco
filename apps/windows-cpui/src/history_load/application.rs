use super::*;

enum LaneStep {
    Waiting,
    Cancelled,
    Applied,
}

impl Conversation {
    pub(crate) fn cancel_main_history(&mut self) {
        self.history.cancel(Lane::Main);
        self.history.main_pending_bytes = 0;
        self.history.main_resync = false;
    }

    pub(crate) fn buffer_history_event(&mut self, seq: u64, event: ThreadEvent) {
        if self.history.main_resync {
            return;
        }
        let replay = self.history.lanes[Lane::Main.index()]
            .as_ref()
            .map_or(0, |batch| {
                batch.replay.len() + usize::from(batch.replay_seq.is_some())
            });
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
        !self.history.replaying(Lane::Main) && (self.opening || self.history.active(Lane::Main))
    }

    #[cfg(test)]
    pub(crate) fn begin_history_open(&mut self, generation: u64, open: ThreadOpenResult) {
        self.install_open(generation, Opening::new(open, None));
    }

    pub(crate) fn install_open(&mut self, generation: u64, page: Opening) {
        if generation != self.generation {
            return;
        }
        if self.history.main_resync {
            self.reopen();
            return;
        }
        self.history_before = page.before;
        let (open, work) = page.into_parts();
        self.opening = true;
        self.snapshot_ready = false;
        self.open_error = None;
        self.has_more = open.has_more;
        self.seq = open.seq;
        self.snapshot_seq = open.seq;
        // The selected summary only affects project classification and parent reveal.
        self.product.sidebar.dirty |= self.product.thread.as_ref().is_none_or(|t| {
            t.id != open.thread.id || t.cwd != open.thread.cwd || t.parent != open.thread.parent
        });
        self.product.thread = Some(open.thread);
        self.replace_session_options(open.options);
        self.product.commands = open.commands;
        self.invalidate_completions();
        self.product.queue = open.queue;
        self.product.usage = open.usage;
        self.product.tools.loads.clear();
        if self.product.options.is_empty() {
            self.load_options(false);
        }
        self.history
            .install(Lane::Main, generation, Kind::Open, work);
        if self.timeline.oldest.is_some() {
            let mut staged = timeline::Timeline::default();
            staged
                .projection
                .set_running(crate::work_projection::running(
                    self.product.thread.as_ref(),
                ));
            self.history.lanes[Lane::Main.index()]
                .as_mut()
                .unwrap()
                .staged = Some(staged);
        }
    }

    pub(crate) fn begin_history_earlier(&mut self, generation: u64, mut page: ThreadItemsResult) {
        if generation != self.generation {
            return;
        }
        self.loading = true;
        self.has_more = page.has_more && !page.items.is_empty();
        if let Some(before) = page.items.iter().map(|item| item.ordinal).min() {
            self.history_before = Some(before);
        }
        // Extend the loaded range from its near edge. Overlaps and revisions
        // must keep their wire order, as must all subsequent live events.
        if let (Some(last), Some(oldest)) = (page.items.last(), self.timeline.oldest)
            && last.ordinal < oldest
            && page.items.windows(2).all(|w| w[0].ordinal < w[1].ordinal)
        {
            page.items.reverse();
        }
        self.history
            .begin(Lane::Main, generation, Kind::Earlier, page.items);
    }

    pub(crate) fn start_child_history(&mut self, epoch: u64, kind: Kind, items: Vec<Item>) {
        self.history.begin(Lane::Child, epoch, kind, items);
    }

    pub(crate) fn poll_history(&mut self, waker: Waker) -> Option<Duration> {
        let main = self.timeline.poll_final_messages(&waker);
        let child = self.poll_child_final(&waker);
        let delay = self.poll_history_with_clock(waker, Instant::now);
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
        let kind = self.history.lanes[lane.index()].as_ref().unwrap().kind;
        self.history.cancel(lane);
        match lane {
            Lane::Main => {
                self.loading = false;
                if kind == Kind::Open {
                    self.opening = false;
                    self.open_error = Some(error.clone());
                    self.pending.clear();
                } else {
                    self.reopen();
                }
                self.history.main_pending_bytes = 0;
                self.status = error;
            }
            Lane::Child => self.child_history_failed(kind, error),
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
            && batch.replay_seq.is_none();
        let replay_seq = batch.replay_seq.take();
        let replay_bytes = std::mem::take(&mut batch.replay_bytes);
        if lane == Lane::Main && replay_seq.is_some() {
            self.history.main_pending_bytes =
                self.history.main_pending_bytes.saturating_sub(replay_bytes);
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
            if self.pinned.is_none() {
                self.pinned = self
                    .bookmarks
                    .get(&self.selected)
                    .copied()
                    .map(|bookmark| (bookmark, 2));
            }
        }
        if matches!(&item.kind, arco_proto::ItemKind::Request(request) if request.resolution.is_some())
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
            .set_running(crate::work_projection::running(
                self.product.thread.as_ref(),
            ));
        target.set_history(item, prepared);
    }

    fn advance_history_replay(&mut self, lane: Lane) {
        if lane == Lane::Main
            && let Some(staged) = self.history.lanes[Lane::Main.index()]
                .as_mut()
                .and_then(|batch| batch.staged.take())
        {
            self.timeline = staged;
        }
        if self.history.lanes[lane.index()]
            .as_ref()
            .unwrap()
            .replay
            .is_empty()
        {
            let pending = match lane {
                Lane::Main => std::mem::take(&mut self.pending),
                Lane::Child => self.take_child_history_events(),
            };
            if let Some(batch) = &mut self.history.lanes[lane.index()] {
                // Take over the allocation, including the original byte charge.
                batch.replay = pending.into();
            }
        }
        let event = self.history.lanes[lane.index()]
            .as_mut()
            .and_then(|batch| batch.replay.pop_front());
        if let Some((seq, event, bytes)) = event {
            self.replay_buffered_event(lane, seq, event, bytes);
        } else if let Some(batch) = self.history.lanes[lane.index()].take() {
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

    fn replay_buffered_event(&mut self, lane: Lane, seq: u64, event: ThreadEvent, bytes: usize) {
        if let ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } = event {
            let batch = self.history.lanes[lane.index()].as_mut().unwrap();
            let (result, receiver) = oneshot::channel();
            batch.result = receiver;
            batch.waiting = Some(Job {
                items: vec![item],
                cancelled: batch.cancelled.clone(),
                result,
                waker: None,
            });
            batch.ready = None;
            batch.replay_seq = Some(seq);
            batch.replay_bytes = bytes;
            return;
        }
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
