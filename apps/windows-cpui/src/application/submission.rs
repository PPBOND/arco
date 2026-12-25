use super::{ContentBlock, Conversation, Pending, Value, assets, json};
use std::sync::Arc;

pub(crate) struct FirstSend {
    draft: OutgoingDraft,
    params: Value,
    receipt: String,
}

struct OutgoingDraft {
    text: String,
    attachments: usize,
    reviews: Vec<crate::review::Draft>,
    replies: Vec<crate::replies::Reply>,
}

impl OutgoingDraft {
    fn content(&self, app: &Conversation, thread: &str) -> Value {
        let Self {
            text,
            reviews,
            replies,
            ..
        } = self;
        let attachments = app
            .product
            .composer
            .attachments
            .get(thread)
            .map_or(&[][..], Vec::as_slice);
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
        let thread = self.draft_owner().to_owned();
        if self.try_side_command(&thread) || !self.can_submit_draft(&thread) {
            return;
        }
        #[cfg(windows)]
        self.cancel_voice();
        let draft = self.outgoing_draft(&thread);
        let content = draft.content(self, &thread);
        self.submit_draft(thread, mode, draft, content);
    }

    fn submit_draft(
        &mut self,
        thread: String,
        mode: Option<String>,
        draft: OutgoingDraft,
        content: Value,
    ) {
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
            || !self.draft_owner().is_empty()
            || self.product.pending_sends.contains("")
        {
            return;
        }
        send.params["cwd"] = Value::String(path);
        self.dispatch_submission(String::new(), "threads.start", *send);
    }

    /// Only the visible text belongs to the popup. The main composer's attachments
    /// and quoted replies are not part of this send.
    pub(crate) fn send_workflow_text(&mut self, thread: String, text: String, mode: &str) {
        if text.trim().is_empty()
            || self.product.pending_sends.contains(&thread)
            || self.product.recovery.contains_key(&thread)
            || self.drafts_send_blocked(&thread)
            || !self.product.connected
        {
            return;
        }
        let receipt = uuid::Uuid::new_v4().to_string();
        let params = json!({
            "threadId":thread,"mode":mode,"clientMessageId":receipt,
            "content":[{"type":"text","text":text}]
        });
        let draft = OutgoingDraft {
            text,
            attachments: 0,
            reviews: Vec::new(),
            replies: Vec::new(),
        };
        self.dispatch_submission(
            thread,
            "threads.send",
            FirstSend {
                draft,
                params,
                receipt,
            },
        );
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
        if attachments != 0 {
            self.product
                .composer
                .attachments
                .thumbnails
                .invalidate(&thread);
        }
        self.product.pending_sends.insert(thread.clone());
        if self.draft_owner() == thread {
            self.product.composer.send_failure = None;
            self.see_failed_child();
        }
        let params = Arc::new(params);
        if self.draft_owner() == thread && !self.workflows_open() {
            self.show_outgoing(&thread, method, &params);
        }
        // Worktree creation can finish after the user has changed the draft.
        let cleared_text = self.drafts.get(&thread) == Some(&text);
        if cleared_text {
            self.drafts.remove(&thread);
        }
        // dispatch_draft_rpc flushes this revision before sending. Do not
        // schedule a second autosave of the same pending body afterwards.
        self.mark_draft(&thread);
        self.send_rpc(Pending::Sent {
            thread,
            text,
            cleared_text,
            attachments,
            reviews,
            replies,
            method,
            params,
            generation: self.generation,
        });
    }

    /// Shows the message at the end of an idle conversation at once. Before an agent echoes it,
    /// Codex may resume the thread, start its MCP servers and run hooks, which can take seconds.
    /// The core queues a message behind a turn, and the queue shows it. One that follows a stop
    /// goes before the queue. A new conversation keeps its centred composer in place and shows the
    /// message when it opens.
    fn show_outgoing(&mut self, thread: &str, method: &str, params: &Arc<Value>) {
        if !matches!(
            method,
            "threads.send" | "conversations.submit" | "conversations.preview"
        ) || crate::work_projection::running(self.product.thread.as_ref())
        {
            return;
        }
        let Some(blocks) = params["content"].as_array() else {
            return;
        };
        if blocks.is_empty() {
            return;
        }
        let texts: Vec<&str> = blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect();
        let preview = preview(&texts.join("\n\n"));
        let attachments = blocks.len() - texts.len();
        let drops_files = self
            .product
            .thread
            .as_ref()
            .is_some_and(|thread| arco_proto::harness_of(&thread.agent_id) == "codex");
        let outgoing = super::state::Outgoing {
            params: params.clone(),
            drops_files,
            preview,
            attachments,
            after: self.timeline.newest_ordinal(),
        };
        self.product
            .composer
            .outgoing
            .insert(thread.to_owned(), outgoing);
    }

    /// Whether the selected conversation shows a message it is sending. The agent's copy takes
    /// its place without the arrival fade, and a queued message leaves it to the queue. Both are
    /// checked before settled sends are dropped, because they and the receipt can arrive before
    /// one draw. The core queues the content as sent, so the queue keeps every file block.
    pub(crate) fn outgoing_shown(&mut self) -> bool {
        if let Some(sent) = self.product.composer.outgoing.get(&self.selected) {
            let queued = self
                .product
                .queue
                .iter()
                .any(|queued| sent.carried_by(&queued.content, false));
            let echo = self.timeline.echo_of(sent.after, |content| {
                sent.carried_by(content, sent.drops_files)
            });
            if let Some(ordinal) = echo {
                self.arrivals.settle(ordinal);
            }
            if queued || echo.is_some() {
                self.product.composer.outgoing.remove(&self.selected);
            }
        }
        let pending = &self.product.pending_sends;
        let outgoing = &mut self.product.composer.outgoing;
        outgoing.retain(|thread, _| {
            pending.contains(thread)
                || self.split.elsewhere(thread)
                || (thread == &self.selected
                    && self
                        .product
                        .continuity
                        .routes
                        .get(thread)
                        .is_some_and(|route| route.send_generation == Some(self.generation))
                    && self
                        .product
                        .pending
                        .values()
                        .any(|p| matches!(p, Pending::RoutePreview(id, ..) if id == thread)))
        });
        outgoing.contains_key(&self.selected)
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
        if self.native_dario_selection(thread)
            && self.product.option_edits.keys().any(|(id, _)| id == thread)
        {
            return false;
        }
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
        if self.selected.is_empty()
            && (self.product.new_options.loading() || !self.new_agent_can_send())
        {
            return false;
        }
        // Older drafts saved even a native Dario mode as a cross-agent override.
        if self.native_dario_selection(thread)
            && let Some(route) = self.product.continuity.routes.get_mut(thread)
            && let Some(mode) = &route.target.permission_mode
        {
            if !self.product.options.iter().any(|o| {
                o.id == "mode"
                    && o.category == arco_proto::ConfigCategory::Mode
                    && o.current_value == *mode
            }) {
                route.send_error = Some(
                    if assets::language(&self.product.prefs).starts_with("zh") {
                        "草稿权限已变化。请重新选择权限后发送。"
                    } else {
                        "Draft permissions changed. Choose permissions again before sending."
                    }
                    .into(),
                );
                return false;
            }
            route.target.permission_mode = None;
            route.dismiss_review();
            route.send_error = None;
        }
        let composer = &self.product.composer;
        let text = self.drafts.get(thread).map_or("", String::as_str);
        let attachments = composer
            .attachments
            .get(thread)
            .map_or(&[][..], Vec::as_slice);
        if self.product.pending_sends.contains(thread)
            || self.product.pending.values().any(|p| match p {
                Pending::RoutePreview(id, ..) | Pending::Attachment { thread: id, .. } => {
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
            .map_or(0, Vec::len);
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
        if self.selected.is_empty() {
            if !self.valid_initial_model() {
                return None;
            }
            let mut options = self.product.new_options.submitted(&self.product.options);
            if self.product.agent == "dario" {
                // The live adapter's defaults can change while the catalogue is cached, so send
                // what the composer shows. A cached bypass is only sent once the user picked it.
                for option in &self.product.options {
                    let picked = self.product.new_options.selected.get(&option.id)
                        == Some(&option.current_value);
                    if matches!(option.id.as_str(), "model" | "mode")
                        && option.choices.iter().any(|c| {
                            c.value == option.current_value
                                && (option.id == "model" || !c.danger || picked)
                        })
                    {
                        options.insert(option.id.clone(), option.current_value.clone());
                    }
                }
            }
            let mut params = json!({
               "agentId":self.product.agent,
               "cwd":self.product.cwd,
               "options":options,
               "clientMessageId":receipt
            });
            if let Some(parent) = self.product.new_parent() {
                params["parentId"] = json!(parent);
            }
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
        let Some(selection) = self.product.continuity.routes.get(self.draft_owner()) else {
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
                "The selected model is unavailable. Choose another model."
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
        selection.send_error = None;
        // Switching the destination must never rewrite an owner's budget policy.
        let mut intent =
            json!({"threadId":thread,"target":selection.target,"currentSourceOnly":true});
        intent["content"] = content;
        if selection.history_pages > 0 {
            intent["historyPages"] = json!(selection.history_pages);
        }
        if let Some((previous, preview)) = &selection.preview
            && previous == &intent
        {
            if preview.tokens > preview.available {
                return None;
            }
            let error = if !preview.text.is_empty()
                && preview
                    .access
                    .iter()
                    .any(|v| v.starts_with("Earlier source · "))
            {
                Some((
                    "预览含未经审核的早期账号历史。请重新选择目标。",
                    "The preview contains unreviewed history from an earlier account. Select the destination again.",
                ))
            } else if !(selection.can_send_without_review(preview)
                || (selection.confirmed && selection.can_confirm_review(preview)))
            {
                Some(if selection.can_confirm_review(preview) {
                    (
                        "请先核对切换详情并确认发送。",
                        "Review the switch details and confirm before sending.",
                    )
                } else {
                    (
                        "目标权限无法沿用。请选择兼容的模型或账号。",
                        "Destination permissions could not be carried over. Choose a compatible model or account.",
                    )
                })
            } else {
                None
            };
            if let Some((zh, en)) = error {
                selection.send_error = Some(
                    if assets::language(&self.product.prefs).starts_with("zh") {
                        zh
                    } else {
                        en
                    }
                    .into(),
                );
                return None;
            }
            intent["approval"] = json!(preview.digest);
            intent["allowAccessChange"] = json!(preview.requires_access);
            intent["allowTransfer"] = json!(!preview.text.is_empty());
            intent["approvedSources"] = json!([]);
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
            if fresh {
                self.show_outgoing(thread, "conversations.preview", &Arc::new(intent.clone()));
            }
            let pending = Pending::RoutePreview(
                thread.to_owned(),
                intent.clone(),
                super::PreviewStep::Initial,
            );
            intent["clientMessageId"] = json!(receipt);
            self.rpc("conversations.preview", intent, pending);
            None
        }
    }

    pub(super) fn finish_switch_preview(&mut self, thread: &str) {
        if self.selected != thread || !self.can_submit_draft(thread) {
            return;
        }
        let draft = self.outgoing_draft(thread);
        let content = draft.content(self, thread);
        let Some(selection) = self.product.continuity.routes.get(thread) else {
            return;
        };
        let Some((intent, preview)) = &selection.preview else {
            return;
        };
        if intent["content"] != content || preview.warning || preview.tokens > preview.available {
            return;
        }
        // Reuse the exact draft just compared with the preview, including large attachments.
        self.submit_draft(thread.to_owned(), None, draft, content);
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
            .count();
        let (text, reviews, replies) = params["clientMessageId"]
            .as_str()
            .and_then(|id| self.product.composer.review_receipts.get(id))
            .cloned()
            .unwrap_or((text, Vec::new(), Vec::new()));
        params["recoverOnly"] = json!(true);
        self.product.pending_sends.insert(thread.clone());
        // Before the request: a query refused at once stores the recovery again.
        self.product.recovery.remove(&thread);
        self.send_rpc(Pending::Sent {
            thread: thread.clone(),
            text,
            cleared_text: false,
            attachments,
            reviews,
            replies,
            method,
            params: Arc::new(params),
            generation: self.generation,
        });
        self.mark_draft(&thread);
        true
    }
}

#[cfg(all(test, windows))]
#[test]
#[ignore]
fn perf_native_send_picture() {
    for bytes in [84522, 3197498] {
        let mut app = crate::render_tests::conversation_fixture();
        let id = app.selected.clone();
        let image = ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("a".repeat(bytes)),
            uri: None,
        };
        app.product
            .composer
            .attachments
            .insert(id.clone(), vec![image]);
        let expected = json!(&app.product.composer.attachments[&id]);
        crate::conversation_perf_tests::compare(&format!("send_picture_{bytes}"), |fast| {
            app.product.composer.outgoing.clear();
            let start = std::time::Instant::now();
            if fast {
                let draft = app.outgoing_draft(&id);
                let content = draft.content(&app, &id);
                let params = Arc::new(
                    app.submission_request(&id, None, content, "test")
                        .unwrap()
                        .1,
                );
                app.show_outgoing(&id, "threads.send", &params);
                let command =
                    crate::backend::Command::Submission(1, "threads.send", params.clone());
                let elapsed = start.elapsed();
                std::hint::black_box(command);
                assert_eq!(params["content"], expected);
                assert!(Arc::ptr_eq(
                    &app.product.composer.outgoing[&id].params,
                    &params
                ));
                elapsed
            } else {
                let attachments = app.product.composer.attachments[&id].clone();
                let content = json!(&attachments);
                let params = app
                    .submission_request(&id, None, content, "test")
                    .unwrap()
                    .1;
                let echo =
                    <Vec<ContentBlock> as serde::Deserialize>::deserialize(&params["content"])
                        .unwrap();
                let command = crate::backend::Command::Rpc(1, "threads.send", params.clone());
                let elapsed = start.elapsed();
                std::hint::black_box(command);
                assert_eq!(params["content"], expected);
                assert_eq!(echo, attachments);
                elapsed
            }
        });
    }
}

/// The start of a long message: at most eight lines and 4 KiB with the ellipsis. The outgoing
/// bubble also stops at the height the agent's copy folds to (`user_message::FOLDED`).
fn preview(text: &str) -> String {
    const BYTES: usize = 4096;
    const LINES: usize = 8;
    const MORE: &str = "…";
    let lines = text
        .match_indices('\n')
        .nth(LINES - 1)
        .map_or(text.len(), |(at, _)| at);
    if lines == text.len() && text.len() <= BYTES {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(lines.min(BYTES - MORE.len()));
    format!("{}{MORE}", text[..end].trim_end())
}

#[test]
fn an_outgoing_preview_keeps_eight_lines_and_four_kibibytes_with_its_ellipsis() {
    assert_eq!(preview("short"), "short");
    let long = "a".repeat(4097);
    let shown = preview(&long);
    assert!(shown.len() <= 4096 && shown.ends_with('…'));
    let wide = "中".repeat(2000);
    let shown = preview(&wide);
    assert!(shown.len() <= 4096 && shown.ends_with('…'));
    let lines = (1..=9)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        preview(&lines),
        format!("{}…", lines.rsplit_once('\n').unwrap().0)
    );
}
