use super::{ContentBlock, Conversation, ToolLoad, Value, json};
impl Conversation {
    pub(super) fn reply_apply_worktrees(&mut self, path: String, id: u64, value: Value) {
        if !self.finish_worktree_request(&path, id) {
            return;
        }
        match serde_json::from_value(value) {
            Ok(result) => {
                self.product.worktrees.cache.replace(&path, id, result);
            }
            Err(_) => {
                self.product.worktrees.cache.failed(&path);
            }
        }
        self.product.sidebar.dirty = true;
        self.pump_worktrees();
    }

    pub(super) fn reply_apply_context(
        &mut self,
        generation: u64,
        snapshot: String,
        old_line: u32,
        new_line: u32,
        count: u32,
        value: Value,
    ) {
        if generation != self.workspace.detail_revision {
            return;
        }
        self.workspace.context_pending = false;
        if self.workspace.review["snapshot"] != snapshot {
            return;
        }
        let result = (|| {
            let mut review = serde_json::from_value::<arco_proto::rpc::GitReviewResult>(
                self.workspace.review.clone(),
            )
            .map_err(|error| error.to_string())?;
            let rows: Vec<arco_proto::rpc::GitReviewRow> =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            let inserted_texts = rows.iter().map(|row| row.text.clone()).collect();
            crate::workspace::expand_context(&mut review, old_line, new_line, count, rows)?;
            self.workspace.code.inserted(inserted_texts);
            self.workspace
                .install_expanded_review(json!(review), count as usize);
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            self.workspace.error = error;
        }
    }

    pub(super) fn reply_apply_action(
        &mut self,
        method: &'static str,
        generation: u64,
        params: Value,
        id: u64,
        value: Value,
    ) {
        match method {
            "conversations.chooseRoute" | "conversations.acknowledgeUnknown" => {
                if let Some(owner) = params["threadId"].as_str() {
                    let chosen = params["chosenThreadId"].as_str().unwrap_or(owner);
                    self.request_bindings(vec![owner.to_owned(), chosen.to_owned()]);
                    if self.generation == generation && self.selected == owner {
                        if chosen == owner {
                            self.reopen();
                        } else {
                            self.open(chosen.to_owned());
                        }
                    }
                }
            }
            "threads.fork" => {
                match serde_json::from_value::<arco_proto::rpc::ThreadResult>(value) {
                    Ok(result) => {
                        let id = result.thread.id.clone();
                        self.upsert(vec![result.thread]);
                        if generation == self.generation {
                            self.open(id);
                        }
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
            "agents.authenticate" => {
                if self.product.authentication.request != Some(id) {
                    return;
                }
                match serde_json::from_value::<arco_proto::rpc::AuthenticateResult>(value) {
                    Ok(auth) => {
                        if let Some(url) = &auth.url {
                            self.open_link(url);
                        }
                        self.product.authentication.result = Some(auth);
                        self.fetch("agents.refresh", json!({}), "agents");
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
            "remote.revokeDevice" => self.fetch("remote.status", json!({}), "remote"),
            "threads.update" | "threads.acknowledgeFailure" => {
                if let Ok(result) = serde_json::from_value::<arco_proto::rpc::ThreadResult>(value) {
                    self.upsert(vec![result.thread]);
                }
            }
            _ => {}
        }
    }

    pub(super) fn reply_tool_output(
        &mut self,
        generation: u64,
        id: String,
        ordinal: u64,
        revision: u64,
        value: Value,
    ) {
        if generation != self.generation {
            return;
        }
        if self
            .timeline
            .tools
            .get(&id)
            .is_none_or(|tool| tool.revision != revision)
        {
            self.product.tools.loads.insert(
                id,
                ToolLoad::Failed("工具内容已更新，请重试读取完整输出。".into()),
            );
            return;
        }
        match serde_json::from_value::<arco_proto::rpc::ThreadItemsResult>(value) {
            Ok(page) => {
                if let Some(item) = page.items.into_iter().find(|item| {
                    item.id == id
                        && item.ordinal == ordinal
                        && matches!(&item.kind, arco_proto::ItemKind::ToolCall(_))
                }) {
                    self.set_item(item);
                    self.product.tools.loads.remove(&id);
                } else {
                    self.product.tools.loads.insert(id,ToolLoad::Failed("The tool output no longer matches this history snapshot. Reopen the conversation.".into()));
                }
            }
            Err(error) => {
                self.product
                    .tools
                    .loads
                    .insert(id, ToolLoad::Failed(error.to_string()));
            }
        }
    }

    pub(super) fn reply_apply_attachment(
        &mut self,
        thread: String,
        path: String,
        inline_images: bool,
        value: Value,
    ) {
        let preview = match serde_json::from_value::<arco_proto::rpc::WorkspaceFileResult>(value) {
            Ok(preview) => preview,
            Err(error) => {
                self.status = error.to_string();
                self.attach_path_hint(&thread, &path);
                return;
            }
        };
        let part = match preview.content {
            arco_proto::rpc::FilePreviewContent::Image { mime_type, base64 } if inline_images => {
                ContentBlock::Image {
                    mime_type,
                    data: Some(base64),
                    uri: None,
                }
            }
            _ => {
                self.attach_path_hint(&thread, &path);
                return;
            }
        };
        self.product
            .composer
            .attachments
            .entry(thread.clone())
            .or_default()
            .push(part);
        self.mark_draft(&thread);
    }
}
