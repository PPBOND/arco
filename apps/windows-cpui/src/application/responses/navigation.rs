use super::{ContentBlock, Conversation, Pending, Value, assets, json};
impl Conversation {
    pub(super) fn reply_restore_body(&mut self, id: String, value: Value) {
        self.request_bindings(vec![id.clone()]);
        if self.selected == id {
            self.request_past();
        }
        if self.drafts.get(&id).is_none_or(String::is_empty)
            && self
                .product
                .composer
                .attachments
                .get(&id)
                .is_none_or(|parts| parts.is_empty())
        {
            let context = value["context"].as_str().map(str::to_owned);
            let blocks = if value.is_array() {
                value
            } else {
                value["content"].clone()
            };
            if let Ok(body) = serde_json::from_value::<Vec<ContentBlock>>(blocks) {
                self.restore_held_body(&id, body, context);
                self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                    "已恢复到草稿，请先核对目标和历史记录。"
                } else {
                    "Restored to draft only. Check the destination before sending."
                }
                .into();
            }
        } else {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "请先保存当前草稿，暂存消息仍可恢复。"
            } else {
                "Save the current draft first. Held content is still available."
            }
            .into();
        }
    }

    pub(super) fn reply_reservation_status(&mut self, id: String, generation: u64, value: Value) {
        if generation == self.generation
            && let Some(s) = self.product.continuity.routes.get_mut(&id)
        {
            s.phase = value["phase"].as_str().unwrap_or_default().to_owned();
        }
    }

    pub(super) fn reply_apply_health(&mut self, id: String, generation: u64, value: Value) {
        if self.selected == id && self.generation == generation {
            if value["status"] == "ready" {
                self.rpc(
                    "conversations.usage",
                    json!({"threadId":id}),
                    Pending::ConversationUsage(id, generation),
                );
            } else {
                self.product.continuity.usage = Some((id, value));
            }
        }
    }

    pub(super) fn reply_apply_bindings(&mut self, ids: Vec<String>, value: Value) {
        for id in ids {
            self.product.continuity.logical.requested.remove(&id);
        }
        if let Ok(groups) = serde_json::from_value::<Vec<arco_proto::conversation::Binding>>(value)
        {
            for group in groups {
                self.product.continuity.logical.apply(group);
            }
            self.product.sidebar.dirty = true;
        }
    }

    pub(super) fn reply_apply_past(&mut self, id: String, generation: u64, value: Value) {
        if id == self.selected && generation == self.generation {
            self.product.continuity.past.pending = false;
            let empty = value.is_null();
            if let Ok(page) =
                serde_json::from_value::<arco_proto::conversation::TimelinePage>(value)
            {
                let zh = assets::language(&self.product.prefs).starts_with("zh");
                self.product.continuity.past.extend(page, zh);
            } else if self.product.continuity.past.rebuilding && empty {
                self.product.continuity.past = Default::default();
            }
        }
    }

    pub(super) fn reply_restore_target(&mut self, saved: String, value: Value) {
        let target = value
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(saved);
        self.finish_restore(target);
    }

    pub(super) fn reply_active_member(&mut self, id: String, generation: u64, value: Value) {
        if id == self.selected && generation == self.generation {
            self.product.continuity.inactive_route = value
                .as_str()
                .filter(|dest| *dest != id)
                .map(|dest| (id, dest.to_owned()));
        }
    }

    pub(super) fn reply_apply_usage(&mut self, id: String, generation: u64, value: Value) {
        if self.selected == id && self.generation == generation {
            self.product.continuity.inactive_route = value["active"]
                .as_str()
                .filter(|dest| *dest != id)
                .map(|dest| (id.clone(), dest.to_owned()));
            self.product.continuity.policy_fields = ["warning", "limit"].map(|field| {
                value[field]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            });
            if value["warnNow"] == true {
                self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                    "会话或模型用量已达到提醒值"
                } else {
                    "Conversation or model token warning threshold reached"
                }
                .into();
            }
            self.product.continuity.usage = Some((id, value));
        }
    }

    pub(super) fn reply_apply_preview(&mut self, thread: String, params: Value, value: Value) {
        if let Some(selection) = self.product.continuity.routes.get_mut(&thread)
            && json!(selection.target) == params["target"]
        {
            let send = selection.send_generation == Some(self.generation);
            selection.dismiss_review();
            selection.preview = serde_json::from_value(value).ok().map(|v| (params, v));
            if send {
                self.finish_switch_preview(&thread);
            }
        }
    }

    pub(super) fn reply_active_threads(&mut self, started: u64, request: u64, value: Value) {
        if self.product.revisions.get("active") != Some(&request) {
            return;
        }
        match serde_json::from_value::<arco_proto::rpc::ThreadsListResult>(value) {
            Ok(result) => self.upsert_page(result.threads, started),
            Err(error) => self.status = error.to_string(),
        }
    }
}
