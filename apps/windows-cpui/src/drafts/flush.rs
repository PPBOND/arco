use super::*;

struct PendingDrafts<'a> {
    sends: HashMap<&'a str, &'a Pending>,
    queued_edits: HashMap<&'a str, Vec<(u64, Captured<QueuedEdit>)>>,
}

impl State {
    pub(super) fn is_protected(&self, thread: &str) -> bool {
        !self.protected.is_empty() && self.protected.contains_key(&filename(thread))
    }

    fn pending_drafts<'a>(
        &mut self,
        keys: &BTreeSet<String>,
        pending: &'a HashMap<u64, Pending>,
    ) -> PendingDrafts<'a> {
        self.edits.retain(|id, _| pending.contains_key(id));
        let mut sends = HashMap::new();
        let mut queued_edits: HashMap<&str, Vec<(u64, Captured<QueuedEdit>)>> = HashMap::new();
        for (id, pending) in pending {
            match pending {
                Pending::Sent { thread, .. } if keys.contains(thread) => {
                    sends.insert(thread.as_str(), pending);
                }
                Pending::EditQueue {
                    thread,
                    queue_id,
                    content,
                } if keys.contains(thread) => {
                    let capture = self.edits.entry(*id).or_insert_with(|| {
                        let mut edit = QueuedEdit {
                            id: queue_id.clone(),
                            content: content.clone(),
                        };
                        let mut images = Vec::new();
                        compact_edit(&mut edit, &mut images);
                        Captured {
                            value: edit,
                            images,
                        }
                    });
                    queued_edits
                        .entry(thread.as_str())
                        .or_default()
                        .push((*id, capture.clone()));
                }
                _ => {}
            }
        }
        for edits in queued_edits.values_mut() {
            edits.sort_unstable_by_key(|(request, _)| *request);
        }
        PendingDrafts {
            sends,
            queued_edits,
        }
    }

    fn begin_write(&mut self, key: &str) -> u64 {
        self.next += 1;
        self.latest.insert(key.to_owned(), self.next);
        self.next
    }
}

// A pending request normally contains the very same images as the draft.
// Copy only the small JSON fields. Keep an independent image when restoring
// an older receipt, or when a different draft replaced an attachment.
impl Attempt {
    fn capture(
        method: &str,
        params: &Value,
        images: &[Arc<Blob>],
        text: String,
        reviews: Vec<crate::review::Draft>,
        replies: Vec<crate::replies::Reply>,
    ) -> Self {
        let mut image_slots = Vec::new();
        let mut fields = serde_json::Map::new();
        for (key, value) in params.as_object().into_iter().flatten() {
            if key != "content" || !value.is_array() {
                fields.insert(key.clone(), value.clone());
                continue;
            }
            let mut parts = Vec::new();
            for part in value.as_array().unwrap() {
                if method != "conversations.submit" && part["type"] == "text" {
                    continue;
                }
                if part["type"] == "image"
                    && let Some(data) = part["data"].as_str()
                {
                    let blob = images
                        .get(image_slots.len())
                        .filter(|b| b.data == data)
                        .cloned()
                        .unwrap_or_else(|| Blob::new(data.to_owned()));
                    image_slots.push((parts.len(), blob));
                    parts.push(Value::Object(
                        part.as_object()
                            .unwrap()
                            .iter()
                            .filter(|(k, _)| k.as_str() != "data")
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect(),
                    ));
                } else {
                    parts.push(part.clone());
                }
            }
            fields.insert(key.clone(), Value::Array(parts));
        }
        Self {
            image_slots,
            method: method.to_owned(),
            params: Value::Object(fields),
            text,
            reviews,
            replies,
        }
    }
}

impl Conversation {
    pub(super) fn draft_status(&mut self) {
        let state = &mut self.product.composer.drafts;
        let mut errors = BTreeSet::new();
        if !state.load_error.is_empty() {
            errors.insert(state.load_error.as_str());
        }
        errors.extend(state.failed.values().map(|(_, error)| error.as_str()));
        errors.extend(state.protected.values().map(String::as_str));
        let message = if errors.is_empty() {
            String::new()
        } else {
            format!(
                "Could not save or restore drafts: {}",
                errors.into_iter().collect::<Vec<_>>().join("\n")
            )
        };
        if message != state.error || self.status == state.error {
            if !message.is_empty() {
                self.status = message.clone();
            } else if self.status == state.error {
                self.status.clear();
            }
        }
        state.error = message;
    }

    pub(crate) fn retry_drafts(&mut self) {
        self.product.composer.drafts.shutdown_barrier = None;
        if self.product.composer.drafts.stopped {
            self.product.composer.drafts.worker.take();
            self.product.composer.drafts.stopped = false;
            let pending: Vec<_> = self
                .product
                .composer
                .drafts
                .latest
                .keys()
                .cloned()
                .collect();
            self.product.composer.drafts.dirty.extend(pending);
            self.product.composer.drafts.due = Some(Instant::now());
        }
        if let Some(worker) = &self.product.composer.drafts.worker {
            let _ = worker.tx.send(Command::Retry);
        }
        if !self.product.composer.drafts.dirty.is_empty() {
            self.product.composer.drafts.due = Some(Instant::now());
            self.flush_drafts(false);
        }
    }

    pub(crate) fn drafts_loading(&self) -> bool {
        let state = &self.product.composer.drafts;
        state.worker.is_some() && !state.loaded && state.load_error.is_empty()
    }

    pub(crate) fn shutdown_drafts_saved(&self) -> bool {
        let state = &self.product.composer.drafts;
        if state.worker.is_none() && state.memory_only {
            return true;
        }
        !self.drafts_loading() && state.dirty.is_empty() && state.latest.is_empty()
    }

    /// Why the newest drafts are not on disk.
    #[cfg(windows)]
    pub(crate) fn unsaved_drafts_error(&self) -> Option<&str> {
        self.draft_error().filter(|_| !self.shutdown_drafts_saved())
    }

    /// Hands the writer what a view still holds when the user closes it.
    #[cfg(windows)]
    pub(crate) fn begin_draft_close(&mut self) {
        self.remember_places(true);
        self.flush_shutdown_drafts();
    }

    /// Whether everything a closed view held is on disk and its writer has ended. The window calls
    /// this again until then and never waits. A failed write stays until `retry_drafts`.
    #[cfg(windows)]
    pub(crate) fn poll_draft_close(&mut self, waker: cpui::Waker) -> bool {
        if self.product.composer.drafts.worker.is_none() && self.shutdown_drafts_saved() {
            return true;
        }
        self.poll_drafts(waker);
        self.flush_shutdown_drafts();
        self.shutdown_drafts_saved() && self.finish_draft_shutdown()
    }

    pub(crate) fn finish_draft_shutdown(&mut self) -> bool {
        // Even a clean composer can have a reading position still inside its debounce interval.
        if self.product.composer.drafts.shutdown_barrier.is_none() {
            self.remember_places(true);
        }
        let state = &mut self.product.composer.drafts;
        let Some(worker) = &mut state.worker else {
            return true;
        };
        // The caller has checked all writes. A disconnected writer cannot answer a barrier.
        if !worker.stopping && !state.stopped {
            if !state.shutdown_barrier.is_some_and(|(_, ready)| ready) {
                if state.shutdown_barrier.is_none() {
                    state.next += 1;
                    state.shutdown_barrier = Some((state.next, false));
                    let _ = worker.tx.send(Command::Barrier(state.next));
                }
                return false;
            }
            worker.stopping = true;
            let _ = worker.tx.send(Command::StopQuiet);
        }
        worker
            .join
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    pub(crate) fn drafts_send_blocked(&self, thread: &str) -> bool {
        let state = &self.product.composer.drafts;
        (!state.loaded
            && (state.read_started || state.worker.is_some() || self.core.upgrade().is_some()))
            || state.is_protected(thread)
    }

    pub(crate) fn draft_error(&self) -> Option<&str> {
        let error = &self.product.composer.drafts.error;
        (!error.is_empty()).then_some(error)
    }

    pub(crate) fn flush_shutdown_drafts(&mut self) {
        if !self.product.composer.drafts.dirty.is_empty() {
            self.flush_drafts(true);
        }
    }

    pub(crate) fn flush_drafts(&mut self, force: bool) {
        if force {
            self.remember_places(true);
        }
        let state = &self.product.composer.drafts;
        if state.worker.as_ref().is_none_or(|worker| worker.stopping)
            || (!force && state.due.is_none_or(|due| Instant::now() < due))
        {
            return;
        }
        if state.dirty.is_empty() {
            if force {
                let _ = state.worker.as_ref().unwrap().tx.send(Command::Retry);
            }
            return;
        }
        let keys = std::mem::take(&mut self.product.composer.drafts.dirty);
        let PendingDrafts {
            sends,
            mut queued_edits,
        } = self
            .product
            .composer
            .drafts
            .pending_drafts(&keys, &self.product.pending);
        let mut patches = Vec::with_capacity(keys.len());
        for key in keys {
            let attachments_changed = self.product.composer.attachments.changed.remove(&key);
            let (attachments, images) = share_images(
                &mut self.product.composer.drafts.images,
                &key,
                self.product
                    .composer
                    .attachments
                    .get(&key)
                    .map_or(&[][..], Vec::as_slice),
                attachments_changed,
            );
            let mut draft = self.saved_draft(&key, attachments, images);
            let edits = queued_edits.remove(key.as_str()).unwrap_or_default();
            for (_, capture) in edits {
                draft.transaction_images.extend(capture.images);
                draft.queued_edits.push(capture.value);
            }
            let pending = sends.get(key.as_str()).copied();
            // A restart before the receipt must still show the unconfirmed message.
            if draft.text.is_empty()
                && let Some(Pending::Sent {
                    cleared_text: true,
                    text,
                    ..
                }) = pending
            {
                draft.text.clone_from(text);
            }
            if !self.restore_cached_attempt(&key, pending, &mut draft) {
                self.product.composer.drafts.attempts.remove(&key);
                draft.attempt = if let Some(pending) = pending {
                    Self::pending_attempt(pending, &draft.images)
                } else {
                    self.recovery_attempt(&key, &draft)
                };
                if let Some(attempt) = &draft.attempt {
                    self.product
                        .composer
                        .drafts
                        .attempts
                        .insert(key.clone(), attempt.clone());
                }
            }
            if let Some(attempt) = &draft.attempt {
                draft
                    .transaction_images
                    .extend(attempt.image_slots.iter().map(|(_, image)| image.clone()));
            }
            let revision = self.product.composer.drafts.begin_write(&key);
            patches.push((key, Patch { revision, draft }));
        }
        self.submit_patches(patches);
    }

    fn submit_patches(&mut self, patches: Vec<(String, Patch)>) {
        self.product.composer.drafts.due = None;
        let result = self
            .product
            .composer
            .drafts
            .worker
            .as_ref()
            .unwrap()
            .tx
            .send(Command::Write(patches));
        if let Err(mpsc::SendError(Command::Write(patches))) = result {
            for (key, patch) in patches {
                self.product.composer.drafts.dirty.insert(key.clone());
                self.product
                    .composer
                    .drafts
                    .failed
                    .insert(key, (patch.revision, "The draft writer stopped.".into()));
            }
            self.draft_status();
        }
    }

    fn restore_cached_attempt(
        &self,
        key: &str,
        pending: Option<&Pending>,
        draft: &mut Saved,
    ) -> bool {
        let receipt = if let Some(Pending::Sent { params, .. }) = pending {
            params["clientMessageId"].as_str()
        } else {
            self.product
                .recovery
                .get(key)
                .and_then(|(_, params)| params["clientMessageId"].as_str())
        };
        let Some(receipt) = receipt else {
            return false;
        };
        let Some(cached) = self.product.composer.drafts.attempts.get(key) else {
            return false;
        };
        if cached.params["clientMessageId"].as_str() != Some(receipt) {
            return false;
        }
        draft.attempt = Some(cached.clone());
        true
    }

    fn pending_attempt(pending: &Pending, images: &[Arc<Blob>]) -> Option<Attempt> {
        let Pending::Sent {
            text,
            reviews,
            replies,
            method,
            params,
            ..
        } = pending
        else {
            return None;
        };

        let mut attempt = Attempt::capture(
            method,
            params,
            images,
            text.clone(),
            reviews.clone(),
            replies.clone(),
        );
        if !params["content"].is_array() {
            attempt.params["content"] = Value::Array(Vec::new());
        }
        Some(attempt)
    }

    fn recovery_attempt(&self, key: &str, draft: &Saved) -> Option<Attempt> {
        let (method, params) = self.product.recovery.get(key)?;
        let (text, reviews, replies) = params["clientMessageId"]
            .as_str()
            .and_then(|id| self.product.composer.review_receipts.get(id))
            .cloned()
            .unwrap_or_else(|| {
                (
                    draft.text.clone(),
                    draft.reviews.clone(),
                    draft.replies.clone(),
                )
            });
        Some(Attempt::capture(
            method,
            params,
            &draft.images,
            text,
            reviews,
            replies,
        ))
    }

    fn saved_draft(
        &self,
        key: &str,
        attachments: Vec<ContentBlock>,
        images: Vec<Arc<Blob>>,
    ) -> Saved {
        Saved {
            child_model: self.product.composer.drafts.child_models.get(key).cloned(),
            target: self
                .product
                .continuity
                .routes
                .get(key)
                .map(|v| v.target.clone()),
            text: self.drafts.get(key).cloned().unwrap_or_default(),
            attachments,
            images,
            mentioned: self
                .product
                .composer
                .mentioned
                .get(key)
                .cloned()
                .unwrap_or_default(),
            reviews: self
                .product
                .composer
                .reviews
                .get(key)
                .cloned()
                .unwrap_or_default(),
            replies: self
                .product
                .composer
                .replies
                .get(key)
                .cloned()
                .unwrap_or_default(),
            attempt: None,
            queued_edits: Vec::new(),
            transaction_images: Vec::new(),
        }
    }

    pub(crate) fn draft_timer(&self, ui: &mut cpui::Ui<'_>) {
        if self.product.composer.drafts.worker.is_none() {
            return;
        }
        if let Some(due) = self.product.composer.drafts.due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        if self.product.composer.drafts.moved.is_some() {
            ui.request_repaint_after(Duration::from_secs(1));
        }
    }
}
