use super::{CatalogueRequest, SettingsRequest, SuggestionsRequest, WorkspaceRequest};
mod content;
mod data;
mod delivery;
mod navigation;
mod options;
use super::{
    ContentBlock, Conversation, FindResults, HashMap, HashSet, OptionChange, Pending,
    ThreadSummary, ToolLoad, Value, assets, json,
};

impl Conversation {
    pub(crate) fn receive_history_reply(&mut self, id: u64, page: crate::backend::HistoryReply) {
        match self.product.pending.get(&id) {
            None => return,
            Some(Pending::Child { .. } | Pending::Tool { .. } | Pending::EditedMessage { .. }) => {}
            // A generic caller (including Asked) still expects the JSON contract.
            Some(_) => {
                return match page.json() {
                    Ok(value) => self.receive_reply(id, value),
                    Err(error) => {
                        self.reject_reply(id, "delivery_unknown".into(), error.to_string())
                    }
                };
            }
        }
        self.discard_draft_rpc(id);
        match self.product.pending.remove(&id).unwrap() {
            Pending::Child { epoch, read } => self.child_reply(epoch, read, page),
            Pending::Tool {
                generation,
                id,
                ordinal,
                revision,
            } => self.reply_tool_output(generation, id, ordinal, revision, page),
            Pending::EditedMessage { epoch } => self.edited_message(epoch, Some(page)),
            _ => unreachable!(),
        }
    }

    pub(crate) fn receive_reply(&mut self, id: u64, value: Value) {
        if self.product.updates.auto_request == Some(id) {
            self.product.updates.auto_request = None;
        }
        self.discard_draft_rpc(id);
        let Some(pending) = self.product.pending.remove(&id) else {
            return;
        };
        if matches!(
            &pending,
            Pending::ConversationHealth(..) | Pending::ConversationUsage(..)
        ) && !self.product.usage_view.accepts(id)
        {
            return;
        }
        self.dispatch_reply(id, pending, value);
    }

    fn dispatch_reply(&mut self, id: u64, pending: Pending, value: Value) {
        match pending {
            Pending::Download => self.download_reply(id, Ok(value)),
            Pending::Workspace(request) => self.dispatch_workspace(id, request, value),
            Pending::Workflow(request) => self.workflow_reply(request, value),
            Pending::Settings(request) => self.dispatch_settings(request, value),
            Pending::Suggestions(request) => self.dispatch_suggestions(id, request, value),
            Pending::Catalogue(request) => self.dispatch_catalogue(request, value),
            Pending::RecoveredBody(id) => self.reply_restore_body(id, value),
            Pending::ReservationStatus(id, generation) => {
                self.reply_reservation_status(id, generation, value)
            }
            Pending::ConversationHealth(id, generation) => {
                self.reply_apply_health(id, generation, value)
            }
            Pending::Bindings(ids) => self.reply_apply_bindings(ids, value),
            Pending::Past(id, ticket) => self.reply_apply_past(&id, ticket, value),
            Pending::RestoreLast(saved) => self.reply_restore_target(saved, value),
            Pending::ActiveMember(id, generation) => {
                self.reply_active_member(id, generation, value)
            }
            Pending::ConversationUsage(id, generation) => {
                self.reply_apply_usage(id, generation, value)
            }
            Pending::RoutePreview(
                thread,
                params,
                step @ (super::PreviewStep::Options | super::PreviewStep::Targets),
            ) => self.models_refreshed(thread, params, step, value),
            Pending::RoutePreview(thread, intent, super::PreviewStep::Preview) => {
                self.switch_prepared(thread, intent, value)
            }
            Pending::SideControl { chat, entry } => self.side_control_reply(chat, entry, None),
            Pending::SideQuestion { chat, entry } => self.side_reply(chat, entry, Ok(value)),
            Pending::History { epoch, dry_run } => self.history_receipt(epoch, dry_run, Ok(value)),
            Pending::UsageBoard(epoch) => self.product.usage_board.received(
                epoch,
                serde_json::from_value(value).map_err(|e| e.to_string()),
            ),
            Pending::EditedMessage { epoch } => self.edited_message(epoch, Some(value.into())),
            Pending::Child { epoch, read } => self.child_reply(epoch, read, value),
            Pending::Option(change) => self.reply_confirm_option(change, id, value),
            Pending::Action {
                method,
                generation,
                params,
            } => self.reply_apply_action(method, generation, params, value),
            Pending::Tool {
                generation,
                id,
                ordinal,
                revision,
            } => self.reply_tool_output(generation, id, ordinal, revision, value.into()),
            Pending::Sent { .. } => self.finish_delivery(id, pending, value),
            Pending::Attachment {
                thread,
                path,
                inline_images,
            } => self.reply_apply_attachment(thread, path, inline_images, value),
            Pending::EditQueue {
                thread, content, ..
            } => self.restore_draft(&thread, content),
            Pending::ImageSizes(keys) => {
                let result = serde_json::from_value(value);
                if let Ok(arco_proto::rpc::WorkspaceImageSizesResult { sizes }) = result {
                    self.inline_images.measured(keys, sizes);
                }
            }
            Pending::InlineImage(key) => {
                let mut payload = value;
                if let Some(content) = payload.get_mut("content") {
                    payload = content.take();
                }
                self.inline_images
                    .finish(key, serde_json::from_value(payload).ok());
            }
            Pending::Data(key, generation, revision) => {
                if key != "options" || self.finish_option_read(id) {
                    self.reply_data(key, generation, revision, value);
                }
                self.reread_settings();
            }
            #[cfg(windows)]
            Pending::Asset(job) => self.asset_json_reply(job, value),
            // It can be gone by now.
            Pending::Asked(reply) => drop(reply.send(Ok(value))),
        }
    }

    fn dispatch_workspace(&mut self, id: u64, request: WorkspaceRequest, value: Value) {
        match request {
            WorkspaceRequest::WorkspaceFiles { cwd, read } => {
                self.workspace_files_reply(&cwd, read, Ok(value))
            }
            WorkspaceRequest::ReviewNote {
                stage,
                generation,
                text,
                selection,
            } => {
                self.stage_review(stage, &value);
                self.workspace_note_reply(id, generation, text, selection, value);
            }
            WorkspaceRequest::Worktrees(path) => self.reply_apply_worktrees(path, id, value),
            WorkspaceRequest::GitBranches(cwd) => self.git_branches_reply(id, cwd, Ok(value)),
            WorkspaceRequest::CreateWorktree {
                cwd,
                base,
                generation,
            } => self.worktree_created(id, cwd, base, generation, Ok(value)),
            WorkspaceRequest::Context {
                generation,
                snapshot,
                old_line,
                new_line,
                count,
            } => self.reply_apply_context(generation, snapshot, old_line, new_line, count, value),
            WorkspaceRequest::Blame { generation, epoch } => {
                self.blame_reply(generation, epoch, value)
            }
        }
    }

    fn dispatch_settings(&mut self, request: SettingsRequest, value: Value) {
        match request {
            #[cfg(windows)]
            SettingsRequest::VoiceModel { id, install } => {
                self.product.host.voice = value;
                if install && self.product.host.voice["activeModelId"] != id {
                    let mut settings = self.product.settings["voice"].clone();
                    if !settings.is_object() {
                        settings = json!({});
                    }
                    settings["modelId"] = json!(id);
                    self.setting("voice", settings);
                }
            }
            SettingsRequest::Preferences(write) => self.preferences_written(write),
            #[cfg(windows)]
            SettingsRequest::Voice {
                epoch,
                operation,
                cleanup,
            } => self.voice_reply(epoch, operation, cleanup, Ok(value)),
        }
    }

    fn dispatch_suggestions(&mut self, id: u64, request: SuggestionsRequest, value: Value) {
        match request {
            SuggestionsRequest::Preload(request) => self.receive_preload(id, request, value),
            SuggestionsRequest::MenuModels(read) => {
                self.reply_prepare_switch(id);
                self.apply_menu_models(id, *read, value);
            }
            SuggestionsRequest::SwitchTargets => self.reply_switch_targets(id, value),
            SuggestionsRequest::SlashCatalog(epoch) => self.reply_slash_catalog(epoch, value),
            SuggestionsRequest::ConversationPage(id, generation) => {
                if self.selected == id
                    && self.generation == generation
                    && let Some((owner, data)) = &mut self.product.continuity.usage
                    && owner == &id
                {
                    data["page"] = value;
                }
            }
            SuggestionsRequest::Offer {
                epoch,
                agent,
                model,
            } => self.offer_reply(epoch, &agent, model.as_deref(), Ok(value)),
            SuggestionsRequest::Completion {
                epoch,
                request,
                files,
            } => self.completion_reply(epoch, request, files, Ok(value)),
        }
    }

    fn dispatch_catalogue(&mut self, request: CatalogueRequest, value: Value) {
        match request {
            CatalogueRequest::LinkedChildren {
                generation,
                started,
                cursor,
            } => {
                self.receive_linked_children(generation, started, cursor, value);
            }
            CatalogueRequest::Unread {
                requested,
                remaining,
                started,
                epoch,
            } => self.receive_unread(requested, remaining, started, epoch, value),
            CatalogueRequest::Active { started, request } => {
                self.reply_active_threads(started, request, value)
            }
            CatalogueRequest::Working { requested, started } => {
                self.receive_working(requested, started, value)
            }
            CatalogueRequest::Page {
                scope,
                revision,
                started,
            } => self.receive_page(scope, revision, started, value),
        }
    }
}
