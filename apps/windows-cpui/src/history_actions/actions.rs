use super::*;

impl Target {
    fn can_apply(&self) -> bool {
        !self.rewind
            || match &self.result {
                Some(result) => result.dry_run && result.can_rewind,
                None => !self.preview,
            }
    }
}

impl Conversation {
    pub(crate) fn incomplete_turn(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let Some(reason) = self.incomplete_reason() else {
            return;
        };
        let id = &self.selected;
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let tr = |cn, en| if zh { cn } else { en };
        let label = match reason {
            Incomplete::NoAnswer => tr(
                "本轮已结束，未收到最终回复",
                "Turn ended without a final answer",
            ),
            Incomplete::Interrupted => tr("本轮已停止", "Turn interrupted"),
            Incomplete::Failed => tr("本轮执行失败", "Turn failed"),
            Incomplete::Disconnected => tr(
                "连接已断开，任务结果尚未确认",
                "Connection lost. The outcome is unconfirmed.",
            ),
            Incomplete::Unknown => tr("历史记录缺少结束信息", "No recorded outcome for this turn"),
        };
        let prompt = tr(
            "请先核对上一次任务的执行结果，避免重复已完成的操作。继续未完成的部分并汇报结果。",
            "Check the previous task's results first. Avoid repeating completed actions, continue any unfinished work, and report the outcome.",
        );
        // What was queued before a stop follows the next message, so that can be this one.
        let first = self.product.queue.is_empty() || matches!(reason, Incomplete::Interrupted);
        let ready = self.composer_enabled()
            && first
            && self.drafts.get(id).is_none_or(String::is_empty)
            && self
                .product
                .composer
                .attachments
                .get(id)
                .is_none_or(Vec::is_empty)
            && self
                .product
                .composer
                .replies
                .get(id)
                .is_none_or(Vec::is_empty)
            && self
                .product
                .composer
                .reviews
                .get(id)
                .is_none_or(Vec::is_empty)
            && !self.product.continuity.routes.contains_key(id);
        let resume = Self::resume_banner(ui, inset, ready, label, prompt, zh);
        if resume {
            // Reuse the normal draft/receipt path. No command or previous prompt is replayed.
            self.drafts.insert(self.selected.clone(), prompt.into());
            self.send_draft();
        }
    }

    /// Whether a row above the composer says that the last turn did not end well.
    pub(crate) fn is_incomplete(&self) -> bool {
        self.incomplete_reason().is_some()
    }

    pub(super) fn incomplete_reason(&self) -> Option<Incomplete> {
        let thread = self.product.thread.as_ref()?;
        if self.opening
            || !self.snapshot_ready
            || self.timeline.has_pending_final()
            || thread.id != self.selected
            || crate::work_projection::running(Some(thread))
            || arco_proto::harness_of(&thread.agent_id) != "codex"
        {
            return None;
        }
        let timeline = &self.timeline;
        let work = timeline.projection.last_work();
        // Native children can keep working in the parent's runtime without a local attachment.
        let native_child = thread.parent.as_ref().is_some_and(|parent| {
            !parent.delegated
                && parent.confidence == arco_proto::LinkConfidence::Exact
                && !parent.thread_id.starts_with("workflow:")
        });
        timeline
            .actions
            .incomplete(work, thread.live || native_child)
    }

    fn resume_banner(
        ui: &mut Ui<'_>,
        inset: f32,
        ready: bool,
        label: &str,
        prompt: &str,
        zh: bool,
    ) -> bool {
        let tr = |cn, en| if zh { cn } else { en };
        let theme = ui.theme();
        let mut resume = false;
        ui.row()
            .w_fill()
            .mx(inset)
            .rounded(12)
            .bg(theme.background.mix(theme.foreground, 0.04))
            .pl(12)
            .pr(6)
            .py(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                let icon = assets::icon_color_at(
                    ui,
                    "triangle-alert",
                    false,
                    crate::work_header::token("warningForeground"),
                    15.,
                );
                ui.image(&icon).size(15, 15);
                ui.text(label).w_fill().text_size(13.).line_height(20.);
                if ready {
                    let mut accent = ui.theme();
                    accent.foreground = accent.accent;
                    accent.font_size_sm = 13.;
                    resume = ui.with_theme(accent, |ui| {
                        ui.button(tr("继续任务", "Continue"))
                            .small()
                            .ghost()
                            .tooltip(prompt)
                            .clicked()
                    });
                }
            });
        resume
    }

    pub(super) fn restore_history_draft(
        &mut self,
        thread: &str,
        content: Vec<ContentBlock>,
    ) -> bool {
        let mut text = Vec::new();
        let mut attachments = Vec::new();
        let mut complete = true;
        for part in content {
            match part {
                ContentBlock::Text { text: value } => text.push(value),
                ContentBlock::Image {
                    mime_type,
                    data,
                    uri,
                } => {
                    let data = data.filter(|data| !data.is_empty()).or_else(|| {
                        uri.and_then(|uri| {
                            uri.strip_prefix(&format!("data:{mime_type};base64,"))
                                .filter(|data| !data.is_empty())
                                .map(str::to_owned)
                        })
                    });
                    if let Some(data) = data {
                        attachments.push(ContentBlock::Image {
                            mime_type,
                            data: Some(data),
                            uri: None,
                        });
                    } else {
                        complete = false;
                    }
                }
                part => attachments.push(part),
            }
        }
        let current = self.drafts.entry(thread.into()).or_default();
        let mut restored = text.join("\n");
        if !restored.trim().is_empty() {
            if !current.trim().is_empty() {
                restored.push_str("\n\n");
                restored.push_str(current);
            }
            *current = restored;
        }
        let stored = &mut self.product.composer.attachments;
        attachments.extend(stored.remove(thread).unwrap_or_default());
        if !attachments.is_empty() {
            stored.insert(thread.into(), attachments);
        }
        self.mark_draft(thread);
        complete
    }

    pub(crate) fn history_caps(&self) -> Caps {
        let thread = self.product.thread.as_ref();
        let caps = thread
            .and_then(|t| {
                self.product
                    .agents
                    .iter()
                    .find(|agent| agent.id == t.agent_id)
            })
            .map(|agent| agent.capabilities.clone())
            .unwrap_or_default();
        Caps {
            has_more: self.has_more,
            running: crate::work_projection::at_work(thread),
            after_answer: thread.and_then(|t| t.after_answer.clone()),
            fork: caps.fork,
            edit: caps.history_edit,
            idle: self.product.connected
                && self.snapshot_ready
                && !self.opening
                && thread.is_some_and(|t| t.id == self.selected && t.resumable)
                && !crate::work_projection::running(thread),
        }
    }

    pub(crate) fn history_action(&mut self, action: Action) {
        let rewind = matches!(&action, Action::Rewind(_));
        match action {
            Action::Fork(turn) => {
                if self.history_caps().idle {
                    self.action(
                        "threads.fork",
                        json!({"threadId":self.selected,"turnId":turn}),
                    );
                }
            }
            Action::Edit(item) | Action::Rewind(item) => {
                if self
                    .product
                    .history_edit
                    .target
                    .as_ref()
                    .is_some_and(|target| target.pending)
                {
                    return;
                }
                let caps = self.history_caps();
                if !caps.idle
                    || (rewind && !caps.edit.rewind_files)
                    || (!rewind && !caps.edit.rollback_conversation)
                {
                    return;
                }
                self.confirm_rewind(item, rewind, caps);
            }
            Action::Quote(text) => {
                let draft = self.drafts.entry(self.selected.clone()).or_default();
                if !draft.is_empty() && !draft.ends_with("\n\n") {
                    draft.push_str(if draft.ends_with('\n') { "\n" } else { "\n\n" });
                }
                draft.push_str(&quote(&text));
                draft.push_str("\n\n");
                self.product.composer.request_focus = true;
                let thread = self.selected.clone();
                self.mark_draft(&thread);
            }
            Action::Reply(text) => {
                self.product
                    .dialogs
                    .fields
                    .insert("reply:quote".into(), text);
                self.product
                    .dialogs
                    .fields
                    .insert("reply:thread".into(), self.selected.clone());
                self.product.dialogs.fields.remove("reply:text");
                self.product.dialogs.fields.remove("reply:id");
                self.product.composer.reply_open = true;
            }
        }
    }

    fn confirm_rewind(
        &mut self,
        item: arco_proto::Item,
        rewind: bool,
        caps: crate::history_actions::Caps,
    ) {
        let last = self.timeline.actions.last_user_id().to_owned();
        self.product.history_edit.epoch += 1;
        let epoch = self.product.history_edit.epoch;
        let loading = !rewind && left_out_images(&item);
        // Editing the last message discards no later prompts. The core still
        // rejects a stale target or background work before detaching anything.
        let direct = !rewind && !loading && !last.is_empty() && item.id == last;
        let ordinal = item.ordinal;
        self.product.history_edit.target = Some(Target {
            epoch,
            shown: false,
            thread: self.selected.clone(),
            cwd: self
                .product
                .thread
                .as_ref()
                .and_then(|thread| thread.cwd.clone()),
            item,
            last,
            rewind,
            preview: caps.edit.preview_rewind_files,
            pending: false,
            loading,
            leftover: false,
            result: None,
            error: String::new(),
        });
        if direct {
            self.history_submit(false);
        } else if loading {
            self.rpc(
                "threads.items",
                json!({"threadId":self.selected,"before":ordinal+1,"limit":1,"snapshotSeq":self.snapshot_seq}),
                crate::application::Pending::EditedMessage { epoch },
            );
        } else if rewind && caps.edit.preview_rewind_files {
            self.history_submit(true);
        }
    }

    /// Puts the whole message in place of the one its page left images out of. Without it the
    /// message can still be edited, and the draft tells that its images are missing.
    pub(crate) fn edited_message(
        &mut self,
        epoch: u64,
        page: Option<crate::backend::HistoryReply>,
    ) {
        let Some(target) = self
            .product
            .history_edit
            .target
            .as_mut()
            .filter(|target| target.epoch == epoch)
        else {
            return;
        };
        target.loading = false;
        target.shown = false;
        let whole = page.and_then(|page| page.items().ok()).and_then(|page| {
            page.items.into_iter().find(|item| {
                item.id == target.item.id
                    && item.ordinal == target.item.ordinal
                    && item.turn_id == target.item.turn_id
                    && matches!(item.kind, ItemKind::UserMessage { .. })
                    && !left_out_images(item)
            })
        });
        match whole {
            Some(item) => {
                let latest = item.id == target.last && !target.last.is_empty();
                target.item = item;
                if latest {
                    self.history_submit(false);
                }
            }
            None => target.error = assets::t("history.imagesNotRestored").to_owned(),
        }
    }

    pub(super) fn history_submit(&mut self, dry_run: bool) {
        if !self.history_caps().idle {
            return;
        }
        let Some(target) = self.product.history_edit.target.as_mut() else {
            return;
        };
        if target.pending
            || target.loading
            || target.thread != self.selected
            || (dry_run && !(target.rewind && target.preview))
            || (!dry_run && !target.can_apply())
        {
            return;
        }
        // A different client may have run another turn since the preview or force warning.
        if self.timeline.actions.last_user_id() != target.last {
            self.product.history_edit.target = None;
            self.status = assets::t("review.stale").into();
            return;
        }
        target.pending = true;
        target.shown = false;
        target.error.clear();
        let (method, params) = if target.rewind {
            (
                "threads.rewindFiles",
                json!({"threadId":target.thread,"userMessageId":target.item.id,"dryRun":dry_run,"displaysSkippedLinks":true}),
            )
        } else {
            (
                "threads.rollback",
                json!({"threadId":target.thread,"beforeTurnId":target.item.turn_id,
                    "lastSeenUserMessageId":target.last,"force":target.leftover}),
            )
        };
        let epoch = target.epoch;
        self.rpc(
            method,
            params,
            crate::application::Pending::History { epoch, dry_run },
        );
    }

    pub(crate) fn history_receipt(
        &mut self,
        epoch: u64,
        dry_run: bool,
        result: Result<Value, (String, String)>,
    ) {
        let Some(target) = self
            .product
            .history_edit
            .target
            .as_mut()
            .filter(|target| target.epoch == epoch)
        else {
            return;
        };
        target.pending = false;
        if !target.rewind {
            target.shown = false;
        }
        // A failed apply may already have changed files. Its preview is no longer current.
        target.result = None;
        match result {
            Err((code, _)) if code == "background_work" && !target.rewind => {
                target.leftover = true;
            }
            Err((code, error)) => {
                target.error = error;
                // The relay encodes the snapshot after rollback has changed the conversation.
                if matches!(code.as_str(), "delivery_unknown" | "response_too_large") {
                    if !target.rewind {
                        self.recover_uncertain_rollback();
                    } else if !dry_run
                        && self.product.connected
                        && let Some(cwd) = target.cwd.clone()
                    {
                        self.refresh_workspace_after_history(&cwd);
                    }
                }
            }
            Ok(value) if target.rewind => self.finish_rewind(dry_run, value),
            Ok(value) => self.finish_rollback(value),
        }
    }

    fn recover_uncertain_rollback(&mut self) {
        let Some(target) = self.product.history_edit.target.take() else {
            return;
        };
        let thread = target.thread;
        let content = match target.item.kind {
            ItemKind::UserMessage { content, .. } => content,
            _ => Vec::new(),
        };
        let warning = target.error;
        self.restore_history_draft(&thread, content);
        if self.selected != thread {
            self.recent
                .mark_dirty(&thread, crate::hot_sessions::DirtyReason::Resync);
        } else if self.product.connected && !self.opening {
            self.reopen();
        }
        self.status = warning;
    }

    fn finish_rewind(&mut self, dry_run: bool, value: Value) {
        let Some(target) = self.product.history_edit.target.as_mut() else {
            return;
        };
        let cwd = target.cwd.clone();
        match serde_json::from_value::<arco_proto::rpc::RewindFilesResult>(value) {
            Ok(result) => {
                if result.dry_run != dry_run {
                    target.error =
                        "The file rewind response has a different operation mode.".into();
                    return;
                }
                let refresh = !dry_run && result.can_rewind;
                // The core omits its own warning because we promised to display skipped links.
                if refresh && (result.skipped_links == 0 || target.thread != self.selected) {
                    self.status = if result.skipped_links == 0 {
                        assets::t("history.rewound").into()
                    } else {
                        skipped_links(result.skipped_links)
                    };
                    self.product.history_edit.target = None;
                } else {
                    target.result = Some(result);
                }
                if refresh && let Some(cwd) = cwd.as_deref() {
                    self.refresh_workspace_after_history(cwd);
                }
            }
            Err(error) => target.error = error.to_string(),
        }
    }

    fn finish_rollback(&mut self, value: Value) {
        let Some(target) = self.product.history_edit.target.as_mut() else {
            return;
        };
        let open = match serde_json::from_value::<arco_proto::rpc::ThreadOpenResult>(value) {
            Ok(open) => open,
            Err(error) => {
                target.error = error.to_string();
                return self.recover_uncertain_rollback();
            }
        };
        let thread = target.thread.clone();
        if open.thread.id != thread {
            target.error = "The rollback response belongs to another conversation.".into();
            return self.recover_uncertain_rollback();
        }
        let target = self.product.history_edit.target.take().unwrap();
        let cwd = target.cwd;
        let content = match target.item.kind {
            ItemKind::UserMessage { content, .. } => content,
            _ => Vec::new(),
        };
        let images = self.restore_history_draft(&thread, content);
        if thread == self.selected {
            // AppResync can install a newer snapshot before the RPC receipt arrives.
            if self.seq <= open.seq {
                self.bookmarks.remove(&thread);
                self.upsert(vec![open.thread]);
                self.product.composer.request_focus = true;
            }
            if !self.opening && self.snapshot_seq < open.seq {
                self.reopen();
            }
        } else {
            self.recent
                .mark_dirty(&thread, crate::hot_sessions::DirtyReason::Resync);
        }
        if let Some(cwd) = cwd.as_deref() {
            self.refresh_workspace_after_history(cwd);
        }
        if !images {
            self.status = assets::t("history.imagesNotRestored").into();
        }
    }

    pub(crate) fn history_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(target) = &self.product.history_edit.target else {
            ui.close_dialog("history-edit");
            return;
        };
        if target.thread != self.selected {
            ui.close_dialog("history-edit");
            if !target.pending {
                self.product.history_edit.target = None;
            }
            return;
        }
        if (target.pending || target.loading && target.item.id == target.last) && !target.rewind {
            ui.close_dialog("history-edit");
            if !target.shown {
                self.product.history_edit.target.as_mut().unwrap().shown = true;
                ui.toast(assets::t("common.loading"))
                    .key("rollback-pending");
            }
            return;
        }
        let pending = target.pending;
        let open = ui.is_dialog_open("history-edit");
        if !target.shown || (pending && !open) {
            self.product.history_edit.target.as_mut().unwrap().shown = true;
            ui.open_dialog("history-edit");
        } else if !open {
            self.product.history_edit.target = None;
            return;
        }
        let idle = self.history_caps().idle;
        let target = self.product.history_edit.target.as_ref().unwrap();
        let title = assets::t(if target.rewind {
            "history.rewindTitle"
        } else {
            "history.rollbackTitle"
        });
        let mut cancel = false;
        let mut submit = false;
        let mut preview = false;
        ui.dialog("history-edit")
            .title(title)
            .w(crate::settings::DIALOG_WIDTH)
            .dismissible(!pending)
            .children(|ui| {
                Self::history_details(ui, target);
                (cancel, preview, submit) = Self::history_buttons(ui, target, idle);
            });
        if cancel {
            self.product.history_edit.target = None;
            ui.close_dialog("history-edit");
        } else if submit || preview {
            self.history_submit(preview);
        }
    }

    fn history_details(ui: &mut Ui<'_>, target: &Target) {
        ui.text(assets::t(if target.rewind {
            "history.rewindBody"
        } else {
            "history.rollbackBody"
        }))
        .muted()
        .w_fill();
        if target.leftover {
            ui.row().w_fill().gap(8).items_start().children(|ui| {
                let ink = crate::work_header::token("warningForeground");
                let icon = assets::icon_color_at(ui, "triangle-alert", false, ink, 16.);
                ui.column().pt(2).children(|ui| {
                    ui.image(&icon).size(16, 16);
                });
                ui.text(assets::t("history.leftoverBody")).w_fill();
            });
        }
        if target.pending || target.loading {
            crate::activity::loading(ui, 16.);
        }
        if !target.error.is_empty() {
            ui.text(&target.error).w_fill().selectable();
        }
        if let Some(result) = &target.result {
            if let Some(error) = &result.error {
                ui.text(error).w_fill().selectable();
            } else if !result.can_rewind {
                ui.text(assets::t("history.rewindUnavailable")).w_fill();
            }
            if result.skipped_links > 0 {
                ui.text(skipped_links(result.skipped_links)).w_fill();
            }
            if result.insertions.is_some() || result.deletions.is_some() {
                ui.text(format!(
                    "+{} −{}",
                    result.insertions.unwrap_or(0),
                    result.deletions.unwrap_or(0)
                ))
                .text_sm();
            }
            ui.list(result.files_changed.len())
                .row_height(24)
                .h((result.files_changed.len() as f32 * 24.).min(240.))
                .show(|ui, i| {
                    ui.text(&result.files_changed[i])
                        .text_sm()
                        .mono()
                        .truncate()
                        .w_fill()
                        .tooltip(&result.files_changed[i]);
                });
        }
    }
    fn history_buttons(ui: &mut Ui<'_>, target: &Target, idle: bool) -> (bool, bool, bool) {
        let mut cancel = false;
        let mut preview = false;
        let mut submit = false;
        crate::settings::dialog_footer(ui, |ui| {
            cancel = ui
                .button(assets::t("common.cancel"))
                .ghost()
                .disabled(target.pending)
                .clicked();
            if target.rewind && target.preview && !target.error.is_empty() {
                preview = ui
                    .button(assets::t("common.retry"))
                    .outline()
                    .disabled(target.pending || !idle)
                    .clicked();
            }
            let blocked = !idle || target.pending || target.loading || !target.can_apply();
            let button = ui.button(assets::t(if target.leftover {
                "history.leftoverConfirm"
            } else if target.rewind {
                "history.rewindConfirm"
            } else {
                "history.rollbackConfirm"
            }));
            let button = if target.leftover {
                button.danger()
            } else {
                button.primary()
            };
            submit = button.disabled(blocked).clicked();
        });
        (cancel, preview, submit)
    }
}

fn skipped_links(count: u64) -> String {
    assets::t("history.rewoundSkipped").replace("{n}", &count.to_string())
}

/// Whether the page left images of this message out.
pub(super) fn left_out_images(item: &arco_proto::Item) -> bool {
    let ItemKind::UserMessage { content, .. } = &item.kind else {
        return false;
    };
    content
        .iter()
        .any(|part| matches!(part, ContentBlock::Image { data: Some(data), .. } if data.is_empty()))
}
