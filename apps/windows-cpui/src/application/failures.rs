use super::{Conversation, Pending, ToolLoad, assets, json};
use crate::application::{CatalogueRequest, SettingsRequest, SuggestionsRequest, WorkspaceRequest};

impl Conversation {
    pub(crate) fn reject_reply(&mut self, id: u64, code: String, message: String) {
        if self
            .product
            .composer
            .stopping
            .as_ref()
            .is_some_and(|stop| stop.request == id)
        {
            self.product.composer.stopping = None;
        }
        self.discard_draft_rpc(id);
        if self.product.updates.auto_request == Some(id) {
            self.product.updates.auto_request = None;
            self.product.pending.remove(&id);
            return;
        }
        let Some(pending) = self.product.pending.remove(&id) else {
            self.show_failure(message);
            return;
        };
        let pending = match pending {
            Pending::Asked(reply) => {
                let _ = reply.send(Err(super::asked::Refusal { code, message }));
                return;
            }
            pending => pending,
        };
        if let Pending::Action {
            method: "threads.respond",
            params,
            generation,
        } = &pending
        {
            if let (Some(owner), Some(request)) =
                (params["threadId"].as_str(), params["requestId"].as_str())
                && request.starts_with(arco_agent_api::SUGGESTED_REPLY)
                && let Some(draft) = self
                    .product
                    .composer
                    .question_drafts
                    .get_mut(&(owner.to_owned(), request.to_owned()))
            {
                draft.error = Some(message);
                return;
            }
            if *generation != self.generation || params["threadId"] != self.selected {
                return;
            }
        }
        if let Pending::RoutePreview(thread, params, super::PreviewStep::Initial) = &pending
            && message == "Refresh the model catalogue"
            && self.refresh_route_model(thread, params)
        {
            return;
        }
        let mut message = message;
        let affected = match &pending {
            Pending::Sent { thread, .. } | Pending::RoutePreview(thread, ..) => {
                thread == self.draft_owner()
            }
            _ => false,
        };
        if affected
            && code != "delivery_unknown"
            && (message.contains("Open Usage") || message.contains("reservation in Usage"))
        {
            self.show_route_resolution();
        }
        if self.timeline_failure(&pending, id, &mut message)
            || self.composer_failure(&pending, &mut message)
            || self.review_failure(&pending, &code, &mut message)
        {
            return;
        }
        // A transient status can disappear while the draft is being restored.
        let target = match &pending {
            Pending::RoutePreview(thread, params, _) => Some((thread, params)),
            Pending::Sent {
                thread,
                params,
                method: "conversations.submit",
                ..
            } => Some((thread, params.as_ref())),
            _ => None,
        };
        let switch = target.and_then(|(thread, params)| {
            self.product
                .continuity
                .routes
                .get(thread)
                .is_some_and(|s| json!(s.target) == params["target"])
                .then(|| thread.clone())
        });
        let ordinary_send = matches!(&pending,
            Pending::Sent { method: "threads.send" | "threads.start", generation, .. }
                if affected && *generation == self.generation);
        self.reject_tracked(id, pending, code, message);
        if ordinary_send && !self.product.recovery.contains_key(self.draft_owner()) {
            self.product.composer.send_failure = Some((
                self.generation,
                self.draft_owner().to_owned(),
                self.status.clone(),
            ));
        }
        if let Some(thread) = switch
            && let Some(selection) = self.product.continuity.routes.get_mut(&thread)
        {
            selection.send_error = Some(self.status.clone());
        }
    }
    fn reject_tracked(&mut self, id: u64, pending: Pending, code: String, message: String) {
        if let Pending::Workflow(crate::workflows::Request::Interrupted { thread, .. }) = &pending {
            self.product.pending_sends.remove(thread);
        }
        if self.product.workflows.popup.is_some() {
            match &pending {
                Pending::Sent { thread, .. }
                | Pending::Workflow(crate::workflows::Request::Interrupted { thread, .. })
                    if *thread == self.child.id =>
                {
                    self.workflow_message_error(&message)
                }
                Pending::Workflow(crate::workflows::Request::Run) => {
                    self.workflow_message_error(&message)
                }
                _ => {}
            }
        }
        if let Pending::Workflow(request) = &pending {
            self.workflow_failed(request);
        }
        match pending {
            Pending::Data(key, generation, revision) => {
                if key.starts_with("mcp-") {
                    if self.product.revisions.get(key) == Some(&revision) {
                        self.mcp_failed(key, &code, message);
                    }
                    return;
                }
                self.data_failure(key, generation, revision, message)
            }
            Pending::Sent {
                thread,
                mut text,
                cleared_text,
                method,
                params,
                ..
            } => {
                self.product
                    .composer
                    .attachments
                    .thumbnails
                    .invalidate(&thread);
                if cleared_text && !text.is_empty() {
                    if let Some(next) = self.drafts.get(&thread).filter(|s| !s.is_empty()) {
                        text.push_str("\n\n");
                        text.push_str(next);
                    }
                    self.drafts.insert(thread.clone(), text);
                }
                self.delivery_failure(thread, method, params, &code, message);
            }
            Pending::EditQueue {
                thread, content, ..
            } => {
                self.mark_draft(&thread);
                if code == "delivery_unknown" {
                    self.restore_draft(&thread, content);
                    self.status = assets::t("composer.editQueuedUnknown").to_owned();
                    return;
                }
                self.show_failure(message);
            }
            Pending::Option(change) => self.option_failure(change, id, &code, message),
            Pending::Action {
                method: "threads.steerQueued",
                params,
                ..
            } if assets::language(&self.product.prefs).starts_with("zh") => {
                if params["stopAndSend"] == true {
                    self.show_failure(format!(
                        "未确认停止并发送，请先核对当前会话和队列。{message}"
                    ));
                    return;
                }
                self.show_failure(match code.as_str() {
                    "delivery_unknown" => {
                        "引导送达情况未知，请先核对会话记录，避免重复发送。".into()
                    }
                    "unauthorized" => "只能引导本设备排队的消息。".into(),
                    "busy" => "当前轮次暂时无法接收引导，消息仍在队列中。".into(),
                    _ => format!("引导失败，{message}"),
                });
            }
            Pending::Action {
                method, mut params, ..
            } if code == "background_work"
                && matches!(method, "threads.detach" | "app.installUpdate") =>
            {
                params["force"] = json!(true);
                self.product.dialogs.confirm = Some((method, params, message));
            }
            Pending::Tool { generation, id, .. } => {
                if generation == self.generation {
                    self.product
                        .tools
                        .loads
                        .insert(id, ToolLoad::Failed(message.clone()));
                    self.show_failure(message);
                }
            }
            _ => self.request_failure(id, pending, code, message),
        }
    }

    fn timeline_failure(&mut self, pending: &Pending, id: u64, message: &mut String) -> bool {
        if let Pending::Bindings(ids) = pending {
            for id in ids {
                self.product.continuity.logical.requested.remove(id);
            }
            return true;
        }
        if let Pending::Past(id, generation) = pending {
            if *id == self.selected && *generation == self.generation {
                self.product.continuity.past.pending = false;
                if *message == "Timeline changed" && !self.product.continuity.past.rebuilding {
                    // Keep the current rows visible until a replacement arrives.
                    self.product.continuity.past.rebuilding = true;
                    self.request_past();
                } else {
                    self.product.continuity.past.failed = true;
                }
            }
            return true;
        }
        if let Pending::RestoreLast(id) = pending {
            self.finish_restore(id.clone());
            return true;
        }
        if matches!(pending, Pending::ActiveMember(..)) {
            return true;
        }
        if let Pending::ConversationHealth(thread, generation)
        | Pending::ConversationUsage(thread, generation) = pending
        {
            if thread == &self.selected
                && *generation == self.generation
                && self.product.usage_view.accepts(id)
            {
                self.product.usage_view.error = std::mem::take(message);
            }
            return true;
        }
        matches!(pending, Pending::ReservationStatus(..))
    }

    fn composer_failure(&mut self, pending: &Pending, message: &mut String) -> bool {
        if matches!(
            pending,
            Pending::Suggestions(
                SuggestionsRequest::Preload(_) | SuggestionsRequest::MenuModels(..)
            )
        ) {
            return true;
        }
        if let Pending::Suggestions(SuggestionsRequest::SwitchTargets(request))
        | Pending::Suggestions(SuggestionsRequest::PrepareSwitch(request)) = pending
        {
            let state = &mut self.product.continuity.switch_menu;
            if state.request == *request
                && state.generation == self.generation
                && state.owner == self.selected
            {
                state.loading = false;
                state.error = std::mem::take(message);
            }
            return true;
        }
        if let Pending::Suggestions(SuggestionsRequest::SlashCatalog(epoch)) = pending {
            let state = &mut self.product.completions;
            if state.epoch == *epoch {
                state.fetching_commands = false;
                state.commands = Some(Vec::new());
                state.error_commands = std::mem::take(message);
                state.dirty = true;
            }
            return true;
        }
        if let Pending::Suggestions(SuggestionsRequest::Models(epoch)) = pending {
            let state = &mut self.product.completions;
            if state.epoch == *epoch {
                state.models = Some(Vec::new());
                state.dirty = true;
            }
            return true;
        }
        if let Pending::Action {
            method: "agents.authenticate",
            params,
            ..
        } = pending
            && let Some(agent) = params["agentId"].as_str()
        {
            // Shown where the user chose the method.
            let failed = arco_proto::SignIn {
                agent_id: agent.into(),
                error: Some(std::mem::take(message)),
                ..arco_proto::SignIn::default()
            };
            self.product
                .accounts
                .sign_in_changed(agent.into(), Some(failed));
            return true;
        }
        false
    }

    fn review_failure(&mut self, pending: &Pending, code: &str, message: &mut String) -> bool {
        if let Pending::Action {
            method: "agents.connectService",
            params,
            ..
        } = pending
        {
            let accounts = &mut self.product.accounts;
            return accounts.service_failed(params, code, message);
        }
        if let Pending::Workspace(WorkspaceRequest::ReviewNote { generation, .. }) = pending {
            if *generation == self.workspace.detail_revision {
                self.workspace.after_save = None;
                self.workspace.note_blocked |=
                    message.contains("snapshot changed") || message.contains("diff changed");
                self.workspace.error = std::mem::take(message);
            }
            return true;
        }
        if let Pending::Attachment { thread, path, .. } = pending {
            self.attach_path_hint(thread, path);
            self.status = std::mem::take(message);
            return true;
        }
        // An older computer cannot tell. Its pictures get their room when they arrive.
        if let Pending::ImageSizes(_) = pending {
            return true;
        }
        if let Pending::InlineImage(key) = pending {
            self.inline_images.read_error(
                key.clone(),
                matches!(code, "busy" | "disconnected" | "delivery_unknown"),
                std::mem::take(message),
            );
            return true;
        }
        if let Pending::Workspace(WorkspaceRequest::Blame { generation, epoch }) = pending {
            if *generation == self.workspace.detail_revision && *epoch == self.workspace.blame.epoch
            {
                self.workspace.blame.fail(std::mem::take(message));
            }
            return true;
        }
        if let Pending::Workspace(WorkspaceRequest::Context {
            generation,
            snapshot,
            ..
        }) = pending
        {
            if *generation != self.workspace.detail_revision {
                return true;
            }
            self.workspace.context_pending = false;
            if self.workspace.review["snapshot"].as_str() == Some(snapshot.as_str()) {
                self.workspace.error = std::mem::take(message);
            }
            return true;
        }
        false
    }

    fn option_failure(
        &mut self,
        change: super::OptionChange,
        id: u64,
        code: &str,
        message: String,
    ) {
        let key = (change.thread.clone(), change.option.id.clone());
        if self.product.option_edits.get(&key) != Some(&id) {
            return;
        }
        self.product.option_edits.remove(&key);
        if change.generation == self.generation && change.thread == self.selected {
            if message != arco_agent_api::MODEL_RESTORE_FAILED {
                self.restore_option(&change);
            }
            self.status = if code == "not_resumable" {
                assets::t("composer.readOnly").to_owned()
            } else {
                message
            };
        }
    }

    fn request_failure(&mut self, id: u64, pending: Pending, code: String, message: String) {
        match pending {
            Pending::Workspace(WorkspaceRequest::WorkspaceFiles { cwd, read }) => {
                self.workspace_files_reply(&cwd, read, Err(message))
            }
            Pending::Suggestions(SuggestionsRequest::Completion {
                epoch,
                request,
                files,
            }) => self.completion_reply(epoch, request, files, Err(message)),
            Pending::SideQuestion { chat, entry } => {
                self.side_reply(chat, entry, Err((code, message)))
            }
            Pending::History { epoch, dry_run } => {
                self.history_receipt(epoch, dry_run, Err((code, message)))
            }
            Pending::EditedMessage { epoch } => self.edited_message(epoch, None),
            Pending::Child { epoch, read } => self.child_rejected(epoch, read, &code, message),
            #[cfg(windows)]
            Pending::Settings(SettingsRequest::Voice {
                epoch,
                operation,
                cleanup,
            }) => self.voice_reply(epoch, operation, cleanup, Err(message)),
            Pending::Settings(SettingsRequest::Preferences(write)) => {
                self.preferences_rejected(write, message)
            }
            Pending::Workspace(WorkspaceRequest::Worktrees(path)) => {
                // A failure keeps what an earlier answer said; the next new conversation or menu
                // asks again.
                if !self.finish_worktree_request(&path, id) {
                    return;
                }
                self.product.worktrees.cache.failed(&path);
                self.pump_worktrees();
            }
            Pending::Workspace(WorkspaceRequest::GitBranches(cwd)) => {
                self.git_branches_reply(id, cwd, Err(message))
            }
            Pending::Workspace(WorkspaceRequest::CreateWorktree {
                cwd,
                base,
                generation,
            }) => self.worktree_created(cwd, base, generation, Err(message)),
            // A missing inline label must not interrupt the main conversation.
            Pending::Catalogue(CatalogueRequest::LinkedChildren { .. }) => {}
            Pending::Catalogue(CatalogueRequest::Page {
                scope, revision, ..
            }) => {
                self.reject_catalogue_page(scope, revision, message);
            }
            Pending::Download => self.download_reply(id, Err(message)),
            // The page shows the failure. It never reaches the conversation's status.
            #[cfg(windows)]
            Pending::Asset(job) => self.asset_reply(job, Err((code, message))),
            _ => self.show_failure(message),
        }
    }
    fn reject_catalogue_page(
        &mut self,
        scope: crate::catalogue::Scope,
        revision: u64,
        message: String,
    ) {
        if !self
            .product
            .catalogue
            .pages
            .get_mut(&scope)
            .is_some_and(|page| page.complete(revision, false))
        {
            self.pump_project_pages();
            return;
        }
        self.product.sidebar.dirty = true;
        self.pump_project_pages();
        self.show_failure(message);
    }

    fn data_failure(&mut self, key: &str, generation: u64, revision: u64, message: String) {
        if !matches!(key, "ignore" | "action" | "settings-write")
            && self.product.revisions.get(key) != Some(&revision)
        {
            return;
        }
        #[cfg(windows)]
        if matches!(key, "relayCheck" | "relayProfile") {
            self.relay_setup_failed();
            return;
        }
        #[cfg(windows)]
        if matches!(key, "computerFolders" | "computerProject") {
            self.computer_folders_failed(message);
            return;
        }
        if key == "harness-check" {
            // It can run without being asked for, so the page shows it instead of a notice.
            self.product.harnesses.check_failed(message);
            return;
        }
        if key == "search" {
            self.product.search.waiting = false;
        }
        if key == "search-item" && generation == self.generation {
            self.search_jump = None;
        }
        if key == "settings-custom" {
            self.custom_agents_failed();
        }
        if key == "prefs" {
            self.preferences_read_failed();
        }
        if key.starts_with("workspace:") {
            if generation == self.workspace.request_revision(key) {
                match key {
                    "workspace:status" => self.workspace_files_status_failed(message),
                    "workspace:log" => self.workspace.log.fail(message),
                    "workspace:find-commit" => {
                        self.workspace.find_pending = false;
                        self.workspace.find_error = message;
                    }
                    // An older host keeps its own state and sign-ins to itself.
                    _ if message.starts_with("This file stays private to the host")
                        && assets::language(&self.product.prefs).starts_with("zh") =>
                    {
                        self.workspace.error = "这个文件只能在那台电脑上查看。".into();
                    }
                    _ => self.workspace.error = message,
                }
            }
            return;
        }
        if matches!(key, "options" | "mentions" | "find" | "raw") && generation != self.generation {
            return;
        }
        if key == "voice" {
            self.product.host.voice = json!({"error":message});
            #[cfg(windows)]
            if self.voice.refresh_again {
                self.refresh_voice();
            }
            return;
        }
        if key == "autostart" {
            // Shown again once the page asks the next time.
            self.product.host.autostart = Some(None);
        }
        if key == "raw" {
            self.product.tools.raw.loading = false;
            self.product.tools.raw.dirty = false;
        }
        if key == "options" && self.selected.is_empty() {
            self.product
                .new_options
                .failed_with(&mut self.product.options, message.clone());
        }
        if key == "settings-write" && self.product.connected {
            self.fetch("settings.get", json!({}), "settings");
        }
        self.show_failure(message);
    }

    fn delivery_failure(
        &mut self,
        thread: String,
        method: &'static str,
        params: std::sync::Arc<serde_json::Value>,
        code: &str,
        message: String,
    ) {
        self.product.pending_sends.remove(&thread);
        if method == "conversations.submit"
            && let Some(s) = self.product.continuity.routes.get_mut(&thread)
        {
            s.dismiss_review();
        }
        self.mark_draft(&thread);
        if method == "conversations.submit"
            && matches!(
                message.as_str(),
                "Review refreshed context before sending" | arco_agent_api::TARGET_ACCESS_CHANGED
            )
        {
            self.refresh_preview(&thread, &params);
        }
        // A receipt query that never ran, unsent or refused as busy by the client or the core,
        // leaves the original send as uncertain as before. Any other error is the core's answer
        // about the original, such as a failed start.
        let query = params["recoverOnly"] == true;
        if code == "delivery_unknown"
            || (query && matches!(code, "not_sent" | "busy"))
            || (query && method == "conversations.submit" && code != "rejected")
        {
            self.product
                .recovery
                .insert(thread, (method, std::sync::Arc::unwrap_or_clone(params)));
            self.product.dialogs.recovery_shown = false;
        } else if let Some(receipt) = params["clientMessageId"].as_str() {
            self.product.composer.review_receipts.remove(receipt);
        }
        self.show_failure(message);
    }

    fn refresh_preview(&mut self, thread: &str, params: &serde_json::Value) {
        let mut updated = params.clone();
        for key in [
            "allowAccessChange",
            "allowTransfer",
            "approvedSources",
            "approval",
            "handoff",
            "clientMessageId",
        ] {
            if let Some(map) = updated.as_object_mut() {
                map.remove(key);
            }
        }
        let review = Pending::RoutePreview(
            thread.to_owned(),
            updated.clone(),
            super::PreviewStep::Initial,
        );
        updated["clientMessageId"] = json!(uuid::Uuid::new_v4().to_string());
        self.rpc("conversations.preview", updated, review);
    }

    fn show_failure(&mut self, message: String) {
        // A computer with an older Arco keeps some actions to its own desktop. Say what to do
        // about that instead of naming the check.
        #[cfg(windows)]
        let message =
            if self.guest.is_some() && message.starts_with("Local authentication required") {
                if assets::language(&self.product.prefs).starts_with("zh") {
                    "那台电脑上的 Arco 版本较旧，更新后就能在这里操作。".into()
                } else {
                    "Arco on that computer is older. Update it to do this from here.".into()
                }
            } else {
                message
            };
        self.status = if assets::language(&self.product.prefs).starts_with("zh") {
            match message.as_str() {
                "Review refreshed context before sending" => {
                    "对话内容已更新，请核对后再发送。".into()
                }
                arco_agent_api::TARGET_ACCESS_CHANGED => {
                    "目标设置已变化，消息未发送。请重新选择模型。".into()
                }
                "Refresh the model catalogue" => "所选模型或设置不可用，请重新选择。".into(),
                "Target unavailable" => "目标助手不可用，请检查登录状态并重新选择模型。".into(),
                s if s.starts_with("Inactive conversation member") => {
                    "此会话已切换到其他模型，请前往当前会话。".into()
                }
                s if s.starts_with("Uncertain delivery") => {
                    "消息送达状态未知，请在用量面板核对历史。".into()
                }
                s if s.starts_with("Rejected delivery") => {
                    "发送被拒绝，请在用量面板选择会话。".into()
                }
                s if s.starts_with("Recover the earlier reservation") => {
                    "请先在用量面板处理上次暂存的预约。".into()
                }
                s if s.starts_with("Native send completed") => {
                    "原生消息可能已送达，回执保存失败。请先核对历史，切勿重复发送。".into()
                }
                s if s.starts_with("A managed delivery") => "正在等待上一条消息的回执。".into(),
                // A paired computer accepts answers and Stop only for what it still waits on.
                s if s.starts_with(crate::backend::STALE_REQUEST)
                    || s.starts_with("Stale or uncertain approval") =>
                {
                    "这条请求已不再等待回答，请查看会话的最新状态。".into()
                }
                s if s.starts_with(crate::backend::STALE_TURN)
                    || s.starts_with("Turn ended")
                    || s.starts_with("Stale turn") =>
                {
                    "这一轮已经结束。".into()
                }
                s if s.starts_with("Session replaced") => {
                    "那台电脑上的会话已重新连接，请查看最新的请求后再回答。".into()
                }
                _ => message,
            }
        } else {
            message
        };
    }
}
