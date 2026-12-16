use super::{ContentBlock, Conversation, Pending, Value, assets, json};

pub(crate) struct FirstSend {
    draft: OutgoingDraft,
    params: Value,
    receipt: String,
}

struct OutgoingDraft {
    text: String,
    attachments: Vec<ContentBlock>,
    reviews: Vec<crate::review::Draft>,
    replies: Vec<crate::replies::Reply>,
}

impl OutgoingDraft {
    fn content(&self, app: &Conversation, thread: &str) -> Value {
        let Self {
            text,
            attachments,
            reviews,
            replies,
        } = self;
        if let Some(original) = app.product.continuity.recovered_blocks.get(thread)
            && replies.is_empty()
            && reviews.is_empty()
        {
            let original_text = original
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            if original_text == *text
                && original
                    .iter()
                    .filter(|b| !matches!(b, ContentBlock::Text { .. }))
                    .eq(attachments.iter())
            {
                return json!(original);
            }
        }
        let mut content = Vec::with_capacity(attachments.len() + 1);
        if let Some(message) = self.message() {
            content.push(json!(ContentBlock::Text { text: message }));
        }
        content.extend(attachments.iter().map(|part| json!(part)));
        if let Some(paths) = app.product.composer.mentioned.get(thread) {
            for path in paths {
                if text.contains(&format!("@{path}")) {
                    content.push(json!(ContentBlock::File {
                        path: path.clone(),
                        name: path.rsplit(['/', '\\']).next().map(str::to_owned),
                    }));
                }
            }
        }
        Value::Array(content)
    }

    fn message(&self) -> Option<String> {
        let mut parts = Vec::with_capacity(self.replies.len() + self.reviews.len() + 1);
        parts.extend(self.replies.iter().map(crate::replies::Reply::message));
        if !self.text.trim().is_empty() {
            parts.push(self.text.clone());
        }
        parts.extend(self.reviews.iter().map(crate::review::Draft::message));
        match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => Some(parts.join("\n\n")),
        }
    }
}

impl Conversation {
    pub(crate) fn send_draft(&mut self) {
        self.send_draft_mode(None);
    }
    pub(crate) fn send_draft_mode(&mut self, mode: Option<String>) {
        let thread = self.selected.clone();
        if self.try_side_command(&thread) || !self.can_submit_draft(&thread) {
            return;
        }
        #[cfg(windows)]
        self.cancel_voice();
        let draft = self.outgoing_draft(&thread);
        let content = draft.content(self, &thread);
        let receipt = uuid::Uuid::new_v4().to_string();
        let Some((method, params)) = self.submission_request(&thread, mode, content, &receipt)
        else {
            return;
        };
        let send = FirstSend {
            draft,
            params,
            receipt,
        };
        if thread.is_empty() && self.wants_new_worktree() {
            // Freeze content, model, owner and receipt before asynchronous creation.
            self.product.worktrees.draft.first_send = Some(Box::new(send));
            if let Some(path) = self.new_worktree_path() {
                self.finish_first_send(path);
            }
            return;
        }
        self.dispatch_submission(thread, method, send);
    }

    pub(crate) fn finish_first_send(&mut self, path: String) {
        let Some(mut send) = self.product.worktrees.draft.first_send.take() else {
            return;
        };
        if !self.product.connected
            || send.params["agentId"] != self.product.agent
            || !self.selected.is_empty()
            || self.product.pending_sends.contains("")
        {
            return;
        }
        send.params["cwd"] = Value::String(path);
        self.dispatch_submission(String::new(), "threads.start", *send);
    }

    fn dispatch_submission(&mut self, thread: String, method: &'static str, send: FirstSend) {
        let FirstSend {
            draft,
            params,
            receipt,
        } = send;
        let OutgoingDraft {
            text,
            attachments,
            reviews,
            replies,
        } = draft;
        self.product.composer.review_receipts.insert(
            receipt.clone(),
            (text.clone(), reviews.clone(), replies.clone()),
        );
        let draft_owner = thread.clone();
        self.product.pending_sends.insert(thread.clone());
        self.rpc(
            method,
            params.clone(),
            Pending::Sent {
                thread,
                text,
                attachments,
                reviews,
                replies,
                method,
                params,
                generation: self.generation,
            },
        );
        self.mark_draft(&draft_owner);
    }

    fn try_side_command(&mut self, thread: &str) -> bool {
        if let Some(text) = self
            .drafts
            .get(thread)
            .filter(|text| crate::side_questions::command(text).is_some())
            .cloned()
        {
            let attachments = self
                .product
                .composer
                .attachments
                .get(thread)
                .is_some_and(|parts| {
                    parts
                        .iter()
                        .any(|part| !matches!(part, ContentBlock::Text { .. }))
                });
            self.side_command(&text, attachments);
            return true;
        }
        false
    }
    fn can_submit_draft(&mut self, thread: &str) -> bool {
        if self.unresolved_model() {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "请选择模型，或按原文保留 @ 内容"
            } else {
                "Choose a model or keep the @ text literally"
            }
            .into();
            return false;
        }
        if !self.product.connected
            || self.product.worktrees.draft.creating
            || self.opening
            || self.drafts_send_blocked(thread)
        {
            return false;
        }
        if thread.is_empty() && (self.product.new_options.loading() || !self.new_agent_can_send()) {
            return false;
        }
        let composer = &self.product.composer;
        let text = self.drafts.get(thread).map_or("", String::as_str);
        let attachments = composer
            .attachments
            .get(thread)
            .map_or(&[][..], Vec::as_slice);
        if self.product.pending_sends.contains(thread)
            || self.product.pending.values().any(|p| match p {
                Pending::RoutePreview(id, _) | Pending::Attachment { thread: id, .. } => {
                    id == thread
                }
                _ => false,
            })
            || self.product.recovery.contains_key(thread)
            || (text.trim().is_empty()
                && attachments.is_empty()
                && composer.reviews.get(thread).is_none_or(Vec::is_empty)
                && composer.replies.get(thread).is_none_or(Vec::is_empty))
        {
            return false;
        }
        // Images attached for another agent stay in the draft rather than reach one that
        // declares no image input.
        if attachments
            .iter()
            .any(|part| matches!(part, ContentBlock::Image { .. }))
            && self
                .attachment_agent()
                .is_none_or(|agent| !agent.capabilities.image_input)
        {
            self.status = self.no_images();
            return false;
        }
        true
    }

    fn outgoing_draft(&self, thread: &str) -> OutgoingDraft {
        let text = self.drafts.get(thread).cloned().unwrap_or_default();
        let attachments = self
            .product
            .composer
            .attachments
            .get(thread)
            .cloned()
            .unwrap_or_default();
        let reviews = self
            .product
            .composer
            .reviews
            .get(thread)
            .cloned()
            .unwrap_or_default();
        let replies = self
            .product
            .composer
            .replies
            .get(thread)
            .cloned()
            .unwrap_or_default();
        OutgoingDraft {
            text,
            attachments,
            reviews,
            replies,
        }
    }

    fn submission_request(
        &mut self,
        thread: &str,
        mode: Option<String>,
        content: Value,
        receipt: &str,
    ) -> Option<(&'static str, Value)> {
        let mode = mode
            .as_deref()
            .filter(|mode| matches!(*mode, "queue" | "steer"))
            .unwrap_or_else(|| self.default_send_mode());
        let mode = if self.can_steer() { mode } else { "queue" };
        if thread.is_empty() {
            if !self.valid_initial_model() {
                return None;
            }
            let mut params = json!({
               "agentId":self.product.agent,
               "cwd":self.product.cwd,
               "options":self.product.new_options.submitted(&self.product.options),
               "clientMessageId":receipt
            });
            params["content"] = content;
            return Some(("threads.start", params));
        }
        if self.product.continuity.routes.contains_key(thread) {
            return self.routed_request(thread, content, receipt);
        }
        let mut params = json!({"threadId":thread,"mode":mode,"clientMessageId":receipt});
        params["content"] = content;
        Some(("threads.send", params))
    }

    fn valid_initial_model(&mut self) -> bool {
        let Some(selection) = self.product.continuity.routes.get("") else {
            return true;
        };
        let target = &selection.target;
        if self.product.agent != target.agent_id
            || !self.product.options.iter().any(|o| {
                o.id == target.option_id
                    && o.category == arco_proto::ConfigCategory::Model
                    && o.current_value == target.model
                    && o.choices
                        .iter()
                        .any(|c| c.value == target.model && !c.danger)
            })
        {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "所选模型暂不可用，请重新选择"
            } else {
                "Selected model is unavailable. Refresh the model list."
            }
            .into();
            return false;
        }
        true
    }

    fn routed_request(
        &mut self,
        thread: &str,
        content: Value,
        receipt: &str,
    ) -> Option<(&'static str, Value)> {
        let selection = self.product.continuity.routes.get_mut(thread)?;
        let approved = std::mem::take(&mut selection.approved);
        // Switching the destination must never rewrite an owner's budget policy.
        let mut intent = json!({"threadId":thread,"target":selection.target});
        intent["content"] = content;
        if selection.history_pages > 0 {
            intent["historyPages"] = json!(selection.history_pages);
        }
        if let Some((previous, preview)) = &selection.preview
            && approved
            && previous == &intent
        {
            intent["approval"] = json!(preview.digest);
            intent["allowAccessChange"] = json!(preview.requires_access);
            intent["allowTransfer"] = json!(!preview.text.is_empty());
            intent["approvedSources"] = json!(
                preview
                    .access
                    .iter()
                    .filter(|v| !preview.text.is_empty() && v.starts_with("Earlier source · "))
                    .collect::<Vec<_>>()
            );
            intent["handoff"] = json!(preview.text);
            intent["clientMessageId"] = json!(receipt);
            Some(("conversations.submit", intent))
        } else {
            let fresh = selection.preview.is_none()
                && selection.notice_shown
                && !self
                    .product
                    .continuity
                    .recovered_blocks
                    .contains_key(thread);
            selection.dismiss_review();
            selection.send_generation = fresh.then_some(self.generation);
            let pending = Pending::RoutePreview(thread.to_owned(), intent.clone());
            intent["clientMessageId"] = json!(receipt);
            self.rpc("conversations.preview", intent, pending);
            None
        }
    }

    pub(super) fn finish_switch_preview(&mut self, thread: &str) {
        if self.selected != thread || !self.can_submit_draft(thread) {
            return;
        }
        let content = self.outgoing_draft(thread).content(self, thread);
        let Some(selection) = self.product.continuity.routes.get_mut(thread) else {
            return;
        };
        let Some((intent, preview)) = &selection.preview else {
            return;
        };
        if intent["content"] != content || preview.warning || preview.tokens > preview.available {
            return;
        }
        // The composer disclosed the selected destination and normal permissions.
        // Additional accounts and unverified or elevated access need a visible decision.
        if preview.requires_access {
            let Some(account) = &selection.target.account else {
                return;
            };
            if preview.destination != format!("{} · {account}", selection.target.agent_id)
                || !preview
                    .access
                    .iter()
                    .any(|v| v.starts_with("Target · ") || v.starts_with("Target default · "))
                || preview
                    .access
                    .iter()
                    .any(|v| v.starts_with("Target") && v.contains("(elevated)"))
            {
                return;
            }
        }
        if preview
            .access
            .iter()
            .any(|v| v.starts_with("Earlier source · "))
        {
            return;
        }
        selection.approved = true;
        self.send_draft();
        if let Some(selection) = self.product.continuity.routes.get_mut(thread) {
            selection.approved = false;
        }
    }
    pub(super) fn restore_held_body(
        &mut self,
        id: &str,
        blocks: Vec<ContentBlock>,
        context: Option<String>,
    ) {
        self.product.continuity.recovered_context.remove(id);
        if let Some(verified) = context {
            self.product
                .continuity
                .recovered_context
                .insert(id.into(), verified);
        }
        let text = blocks
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        self.drafts.insert(id.into(), text);
        let files = self
            .product
            .composer
            .attachments
            .entry(id.to_owned())
            .or_default();
        files.extend(
            blocks
                .iter()
                .filter(|b| !matches!(b, ContentBlock::Text { .. }))
                .cloned(),
        );
        self.product
            .continuity
            .recovered_blocks
            .insert(id.into(), blocks);
        self.mark_draft(id);
    }

    pub(crate) fn restore_draft(&mut self, thread: &str, content: Vec<ContentBlock>) {
        let draft = self.drafts.entry(thread.into()).or_default();
        for part in content {
            if let ContentBlock::Text { text } = part {
                if !draft.is_empty() {
                    draft.push('\n');
                }
                draft.push_str(&text);
            } else {
                self.product
                    .composer
                    .attachments
                    .entry(thread.into())
                    .or_default()
                    .push(part);
            }
        }
        self.mark_draft(thread);
    }
    pub(super) fn recover_send(
        &mut self,
        thread: String,
        method: &'static str,
        mut params: Value,
    ) -> bool {
        let content = match serde_json::from_value::<Vec<ContentBlock>>(params["content"].clone()) {
            Ok(content) => content,
            Err(error) => {
                self.status = error.to_string();
                return false;
            }
        };
        let text = content
            .iter()
            .filter_map(|part| {
                if let ContentBlock::Text { text } = part {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let attachments = content
            .into_iter()
            .filter(|part| !matches!(part, ContentBlock::Text { .. }))
            .collect();
        let (text, reviews, replies) = params["clientMessageId"]
            .as_str()
            .and_then(|id| self.product.composer.review_receipts.get(id))
            .cloned()
            .unwrap_or((text, Vec::new(), Vec::new()));
        params["recoverOnly"] = json!(true);
        self.product.pending_sends.insert(thread.clone());
        self.rpc(
            method,
            params.clone(),
            Pending::Sent {
                thread: thread.clone(),
                text,
                attachments,
                reviews,
                replies,
                method,
                params,
                generation: self.generation,
            },
        );
        self.product.recovery.remove(&thread);
        self.mark_draft(&thread);
        true
    }
}
