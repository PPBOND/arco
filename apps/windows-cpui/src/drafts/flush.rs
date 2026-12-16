use super::*;

struct PendingDrafts<'a> {
    sends: HashMap<&'a str, &'a Pending>,
    queued_edits: HashMap<&'a str, Vec<(u64, Captured<QueuedEdit>)>>,
}

impl State {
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

    fn capture_attempt(&mut self, key: &str, draft: &mut Saved) {
        if let Some(attempt) = &mut draft.attempt {
            let mut images = Vec::new();
            compact_attempt(attempt, &mut images);
            draft.transaction_images.extend(images.iter().cloned());
            self.attempts.insert(
                key.to_owned(),
                Captured {
                    value: attempt.clone(),
                    images,
                },
            );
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
        !self.drafts_loading() && state.dirty.is_empty() && state.latest.is_empty()
    }

    pub(crate) fn finish_draft_shutdown(&mut self) -> bool {
        let state = &mut self.product.composer.drafts;
        let Some(worker) = &mut state.worker else {
            return true;
        };
        if !worker.stopping {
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
            || state.protected.contains_key(&filename(thread))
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
            if !self.restore_cached_attempt(&key, pending, &mut draft) {
                self.product.composer.drafts.attempts.remove(&key);
                draft.attempt = if let Some(pending) = pending {
                    Self::pending_attempt(pending)
                } else {
                    self.recovery_attempt(&key, &draft)
                };
                self.product
                    .composer
                    .drafts
                    .capture_attempt(&key, &mut draft);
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
        if cached.value.params["clientMessageId"].as_str() != Some(receipt) {
            return false;
        }
        draft.attempt = Some(cached.value.clone());
        draft
            .transaction_images
            .extend(cached.images.iter().cloned());
        true
    }

    fn pending_attempt(pending: &Pending) -> Option<Attempt> {
        let Pending::Sent {
            text,
            attachments,
            reviews,
            replies,
            method,
            params,
            ..
        } = pending
        else {
            return None;
        };

        let mut params = params.clone();
        if let Some(content) = params["content"].as_array_mut() {
            if *method != "conversations.submit" {
                content.retain(|part| part["type"] != "text");
            }
        } else {
            params["content"] = serde_json::to_value(attachments).unwrap_or_default();
        }
        Some(Attempt {
            method: (*method).into(),
            params,
            text: text.clone(),
            reviews: reviews.clone(),
            replies: replies.clone(),
        })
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
        let mut params = params.clone();
        if let Some(content) = params["content"].as_array_mut()
            && *method != "conversations.submit"
        {
            content.retain(|part| part["type"] != "text");
        }
        Some(Attempt {
            method: (*method).into(),
            params,
            text,
            reviews,
            replies,
        })
    }

    fn saved_draft(
        &self,
        key: &str,
        attachments: Vec<ContentBlock>,
        images: Vec<Arc<Blob>>,
    ) -> Saved {
        Saved {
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
    }
}
