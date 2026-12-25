use super::*;

impl Conversation {
    pub(crate) fn dispatch_draft_rpc(&mut self, id: u64, command: crate::backend::Command) {
        if matches!(
            self.shutdown,
            crate::Shutdown::Backend(_)
                | crate::Shutdown::FinalDrafts(_)
                | crate::Shutdown::Failed(_)
        ) {
            self.reject_reply(
                id,
                "not_sent".into(),
                "The desktop is closing; the request was not sent.".into(),
            );
            return;
        }
        let owner = match self.product.pending.get(&id) {
            Some(Pending::Sent { thread, .. } | Pending::EditQueue { thread, .. }) => {
                Some(thread.clone())
            }
            _ => None,
        };
        if owner
            .as_ref()
            .is_some_and(|key| self.drafts_send_blocked(key))
        {
            self.reject_reply(
                id,
                "not_sent".into(),
                "Restore the saved draft before sending or editing the queue.".into(),
            );
            return;
        }
        if let Some(key) = owner.filter(|_| self.product.composer.drafts.worker.is_some()) {
            self.mark_draft(&key);
            self.flush_drafts(true);
            let revision = self.product.composer.drafts.latest[&key];
            self.product.composer.drafts.deferred.insert(
                id,
                Deferred {
                    key,
                    revision,
                    command,
                },
            );
        } else {
            self.request(command);
        }
    }

    pub(crate) fn discard_draft_rpc(&mut self, id: u64) {
        self.product.composer.drafts.deferred.remove(&id);
    }

    pub(crate) fn has_deferred_draft_rpcs(&self) -> bool {
        !self.product.composer.drafts.deferred.is_empty()
    }

    /// A request still waiting for its draft write was never handed to the backend. When the
    /// connection drops it ends as not sent and its draft stays, so a later write cannot send
    /// it on the next connection. Requests the backend holds are settled by the backend.
    pub(crate) fn settle_deferred_sends(&mut self) {
        let waiting: Vec<u64> = self
            .product
            .composer
            .drafts
            .deferred
            .keys()
            .copied()
            .collect();
        for id in waiting {
            self.settle_request(
                id,
                "not_sent",
                "The connection closed before this message was sent.",
            );
        }
    }

    pub(crate) fn settle_disconnected_delivery(&mut self) {
        let pending: Vec<_> = self
            .product
            .pending
            .iter()
            .filter(|(_, pending)| {
                matches!(pending, Pending::Sent { .. } | Pending::EditQueue { .. })
            })
            .map(|(id, _)| (*id, self.product.composer.drafts.deferred.contains_key(id)))
            .collect();
        for (id, deferred) in pending {
            self.settle_request(
                id,
                if deferred {
                    "not_sent"
                } else {
                    "delivery_unknown"
                },
                if deferred {
                    "The connection closed before this message was sent."
                } else {
                    "The connection closed before its delivery receipt arrived; recovery was saved."
                },
            );
        }
    }

    pub(crate) fn mark_draft(&mut self, thread: &str) {
        let state = &mut self.product.composer.drafts;
        state.shutdown_barrier = None;
        state.dirty.insert(thread.into());
        state.touched.insert(thread.into());
        if state.loaded
            && !state.protected.contains_key(&filename(thread))
            && state.known.insert(thread.into())
            && let Some(worker) = &state.worker
        {
            let _ = worker.tx.send(Command::Claim(vec![thread.into()]));
        }
        state.due = Some(Instant::now() + Duration::from_millis(350));
    }

    fn draft_root(&self) -> Option<std::path::PathBuf> {
        #[cfg(windows)]
        if let Some(root) = self.computer_drafts() {
            return Some(root);
        }
        if let Some(core) = self.core.upgrade() {
            return Some(core.home.root().join("native-drafts-v1"));
        }
        #[cfg(windows)]
        if let Some(target) = crate::remote_project::link::target() {
            let key = arco_core::sha256_hex(format!("{}\0{}", target.host, target.path).as_bytes());
            return Some(
                std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                    .join("Arco/ssh-drafts")
                    .join(key),
            );
        }
        None
    }

    pub(crate) fn poll_drafts(&mut self, waker: cpui::Waker) {
        if self.product.composer.drafts.worker.is_none()
            && let Some(root) = self.draft_root()
        {
            self.attach_drafts(Worker::start(root, waker));
        }
        self.receive_drafts();
        self.remember_thread(false);
        self.remember_split();
        self.flush_drafts(false);
    }

    pub(crate) fn attach_drafts(&mut self, worker: Worker) {
        let state = &mut self.product.composer.drafts;
        debug_assert!(state.worker.is_none());
        state.load_error.clear();
        state.shutdown_barrier = None;
        state.stopped = false;
        state.read_started = true;
        if !state.known.is_empty() {
            let _ = worker
                .tx
                .send(Command::Claim(state.known.iter().cloned().collect()));
        }
        state.worker = Some(worker);
    }

    pub(crate) fn receive_drafts(&mut self) {
        let mut replies = Vec::new();
        let mut stopped = false;
        if let Some(worker) = &self.product.composer.drafts.worker {
            loop {
                match worker.rx.try_recv() {
                    Ok(reply) => replies.push(reply),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        stopped = true;
                        break;
                    }
                }
            }
        }
        for reply in replies {
            self.draft_reply(reply);
        }
        if stopped
            && !self.product.composer.drafts.stopped
            && !self
                .product
                .composer
                .drafts
                .worker
                .as_ref()
                .is_some_and(|worker| worker.stopping)
        {
            self.product.composer.drafts.stopped = true;
            self.draft_reply(Reply::LoadStatus("The draft writer stopped.".into()));
        }
    }

    /// Save only a settled main selection. A failed open, a child inspector,
    /// or a reconnect should not replace the last conversation the user saw.
    pub(crate) fn remember_thread(&mut self, just_opened: bool) {
        let state = &mut self.product.composer.drafts;
        if state.saved_generation == self.generation
            || !state.loaded
            // The blank composer is not a conversation. Its own draft is
            // persisted separately and can still be opened from New thread.
            || (self.selected.is_empty() && self.product.new_thread_open)
            || (!self.selected.is_empty() && !just_opened && !self.snapshot_ready)
        {
            return;
        }
        let Some(worker) = &state.worker else { return };
        state.saved_generation = self.generation;
        if state.last_thread != self.selected {
            state.last_thread.clone_from(&self.selected);
            let _ = worker
                .tx
                .send(Command::RememberThread(self.selected.clone()));
        }
    }

    /// Keeps which conversations stand side by side, once the last ones are back.
    fn remember_split(&mut self) {
        if !self.product.composer.drafts.loaded || self.product.composer.drafts.worker.is_none() {
            return;
        }
        if let Some(layout) = self.changed_layout()
            && let Some(worker) = &self.product.composer.drafts.worker
        {
            let _ = worker.tx.send(Command::RememberSplit(layout));
        }
    }

    // A tray launch waits for visibility. A foreground launch can read history
    // while the first frame is prepared without marking the thread as read.
    fn can_restore_thread(&self) -> bool {
        #[cfg(windows)]
        let paired = self.guest.is_some();
        #[cfg(not(windows))]
        let paired = false;
        self.generation == 0
            && (self.foreground_launch || self.product.host.visible || paired)
            && self.product.ready
            && self.product.connected
            && !self.shutting_down()
            && self.selected.is_empty()
            && !self.product.new_thread_open
            && self.product.settings_page.is_none()
    }

    /// The conversation to read first after a start.
    fn first_thread(&self) -> &String {
        let last = &self.product.composer.drafts.last_thread;
        self.split.instead_of(last).unwrap_or(last)
    }

    /// A navigation advances generation, so late replies cannot take focus.
    pub(crate) fn restore_last_thread(&mut self) {
        if !self.can_restore_thread() {
            return;
        }
        let id = self.first_thread().clone();
        if id.is_empty() || self.restoring_thread {
            return;
        }
        if self
            .core
            .upgrade()
            .is_some_and(|core| core.may_be_managed(&id))
        {
            self.restoring_thread = true;
            self.rpc(
                "conversations.activeMember",
                serde_json::json!({"threadId":id}),
                Pending::RestoreLast(id),
            );
        } else {
            self.finish_restore(id);
        }
    }

    pub(crate) fn finish_restore(&mut self, id: String) {
        self.restoring_thread = false;
        if !self.can_restore_thread() {
            return;
        }
        self.open(id);
        self.restoring_thread = true;
    }

    pub(crate) fn awaiting_last_thread(&self) -> bool {
        self.generation == 0
            && self.selected.is_empty()
            && !self.product.new_thread_open
            && self.product.connected
            && !self.first_thread().is_empty()
    }

    pub(super) fn draft_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Loaded(snapshot) => {
                self.restore_snapshot(snapshot);
            }
            Reply::Recovered(drafts) => {
                for (key, _) in &drafts {
                    let state = &mut self.product.composer.drafts;
                    state.protected.remove(&filename(key));
                    state.known.remove(key);
                }
                self.import_drafts(drafts);
            }
            Reply::LoadStatus(error) => {
                self.product.composer.drafts.read_started = true;
                self.product.composer.drafts.load_error = error;
            }
            Reply::Barrier(id) => {
                if let Some((expected, ready)) = &mut self.product.composer.drafts.shutdown_barrier
                    && *expected == id
                {
                    *ready = true;
                }
            }
            Reply::Failed {
                key,
                revision,
                error,
            } => {
                if self.product.composer.drafts.latest.get(&key) == Some(&revision) {
                    self.product
                        .composer
                        .drafts
                        .failed
                        .insert(key, (revision, error));
                }
            }
            Reply::Written { key, revision } => {
                self.settle_write(&key, revision);
            }
        }
        self.draft_status();
    }

    fn settle_write(&mut self, key: &str, revision: u64) {
        if self.product.composer.drafts.latest.get(key) == Some(&revision) {
            self.product.composer.drafts.latest.remove(key);
            self.product.composer.drafts.failed.remove(key);
        }
        let ready: Vec<_> = self
            .product
            .composer
            .drafts
            .deferred
            .iter()
            .filter(|(_, deferred)| deferred.key == key && deferred.revision <= revision)
            .map(|(id, _)| *id)
            .collect();
        for id in ready {
            let deferred = self.product.composer.drafts.deferred.remove(&id).unwrap();
            if !self.product.pending.contains_key(&id) {
                continue;
            }
            if self.product.connected {
                self.request(deferred.command);
            } else {
                self.settle_request(
                    id,
                    "not_sent",
                    "The connection closed before this message was sent.",
                );
            }
        }
    }

    fn restore_snapshot(&mut self, snapshot: crate::drafts::Load) {
        let state = &mut self.product.composer.drafts;
        state.read_started = true;
        state.load_error.clear();
        let first = !state.loaded;
        if first {
            state.last_thread = snapshot.last_thread;
        }
        state.protected = snapshot.blocked;
        state
            .known
            .retain(|key| !state.protected.contains_key(&filename(key)));
        if first {
            self.return_later(snapshot.split);
        }
        self.import_drafts(
            snapshot
                .drafts
                .into_iter()
                .map(|(key, draft)| (key, Some(draft)))
                .collect(),
        );
        self.product.composer.drafts.loaded = true;
        // The catalogue request waits for drafts; send it now instead of on the next event.
        if self.product.catalogue.again {
            self.restore_last_thread();
            self.refresh();
        }
    }

    pub(super) fn import_drafts(&mut self, drafts: Vec<(String, Option<Saved>)>) {
        let mut active: HashMap<String, String> = self
            .product
            .recovery
            .iter()
            .filter_map(|(key, (_, params))| {
                Some((key.clone(), params["clientMessageId"].as_str()?.into()))
            })
            .collect();
        for pending in self.product.pending.values() {
            if let Pending::Sent { thread, params, .. } = pending
                && let Some(id) = params["clientMessageId"].as_str()
            {
                active.insert(thread.clone(), id.into());
            }
        }
        let mut claims = Vec::with_capacity(drafts.len());
        let mut restored_queue = false;
        for (key, draft) in drafts {
            if self.product.composer.drafts.known.contains(&key) {
                claims.push(key);
                continue;
            }
            let Some(draft) = draft else {
                self.product.composer.drafts.known.insert(key.clone());
                claims.push(key);
                continue;
            };
            if let Some(attempt) = &draft.attempt {
                let valid = Self::valid_attempt(attempt, &key);
                let conflicting = active.get(&key).is_some_and(|id| {
                    Some(id.as_str()) != attempt.params["clientMessageId"].as_str()
                });
                if !valid || conflicting {
                    self.product.composer.drafts.protected.insert(filename(&key),
                        "A saved send receipt has an invalid owner or conflicts with another unconfirmed send. Resolve the current send, then retry draft recovery.".into());
                    continue;
                }
            }
            let queued_edits = self.apply_saved_draft(&key, draft);
            let mut seen = BTreeSet::new();
            for edit in queued_edits {
                if seen.insert(edit.id) {
                    self.restore_draft(&key, edit.content);
                    restored_queue = true;
                }
            }
            claims.push(key);
        }
        if let Some(worker) = &self.product.composer.drafts.worker {
            let _ = worker.tx.send(Command::Claim(claims));
        }
        if restored_queue {
            self.status = crate::assets::t("composer.editQueuedUnknown").into();
        }
    }

    fn apply_saved_draft(
        &mut self,
        key: &str,
        draft: crate::drafts::Saved,
    ) -> Vec<crate::drafts::QueuedEdit> {
        if !self.product.composer.drafts.touched.contains(key) {
            if key.starts_with(":child:")
                && let Some(model) = draft.child_model
            {
                self.product
                    .composer
                    .drafts
                    .child_models
                    .insert(key.to_owned(), model);
            }
            self.product
                .composer
                .drafts
                .images
                .insert(key.to_owned(), draft.images);
            if let Some(target) = draft.target {
                self.product.continuity.routes.insert(
                    key.to_owned(),
                    crate::completions::Selection::new(target, 0, String::new()),
                );
            }
            self.drafts.insert(key.to_owned(), draft.text);
            self.product
                .composer
                .attachments
                .insert(key.to_owned(), draft.attachments);
            self.product
                .composer
                .mentioned
                .insert(key.to_owned(), draft.mentioned);
            self.product
                .composer
                .reviews
                .insert(key.to_owned(), draft.reviews);
            self.product
                .composer
                .replies
                .insert(key.to_owned(), draft.replies);
        }
        if let Some(attempt) = draft.attempt {
            let method = match attempt.method.as_str() {
                "threads.start" => "threads.start",
                "threads.send" => "threads.send",
                "conversations.submit" => "conversations.submit",
                _ => unreachable!(),
            };
            let id = attempt.params["clientMessageId"].as_str().unwrap();
            self.product
                .composer
                .review_receipts
                .insert(id.into(), (attempt.text, attempt.reviews, attempt.replies));
            self.product
                .recovery
                .entry(key.to_owned())
                .or_insert((method, attempt.params));
        }
        self.product.composer.drafts.known.insert(key.to_owned());
        draft.queued_edits
    }

    fn valid_attempt(attempt: &crate::drafts::Attempt, key: &str) -> bool {
        (match attempt.method.as_str() {
            "threads.start" => match key.strip_prefix(":child:") {
                Some(parent) => {
                    !parent.is_empty() && attempt.params["parentId"].as_str() == Some(parent)
                }
                None => key.is_empty(),
            },
            "threads.send" | "conversations.submit" => {
                attempt.params["threadId"].as_str() == Some(key)
            }
            _ => false,
        } && attempt.params["clientMessageId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()))
    }
}
