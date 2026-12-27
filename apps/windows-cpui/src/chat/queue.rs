use super::{
    ContentBlock, Conversation, Pending, Ui, append_path_hint, assets, attachment_summary,
    composer_style, json, request_form,
};

impl Conversation {
    /// The requests of `thread` whose answer is on its way: their forms stay disabled until the
    /// core replies, so a second click on a slow connection sends nothing more, and a failed
    /// answer can be sent again.
    pub(super) fn responding(&self, thread: &str) -> Vec<String> {
        self.product
            .pending
            .values()
            .filter_map(|pending| match pending {
                Pending::Action {
                    method: "threads.respond",
                    params,
                    ..
                } if params["threadId"] == thread => {
                    params["requestId"].as_str().map(str::to_owned)
                }
                _ => None,
            })
            .collect()
    }
    pub(super) fn approvals(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.timeline.requests.is_empty() {
            return;
        }
        let mut requests: Vec<_> = self
            .timeline
            .requests
            .iter()
            .filter(|(_, r)| r.resolution.is_none())
            .collect();
        requests.sort_unstable_by_key(|(id, _)| self.timeline.ordinal(id));
        let owner = self.selected.clone();
        let responding = self.responding(&owner);
        let switching = self.product.continuity.routes.contains_key(&owner);
        let running = self.main_turn_running();
        let changing = self
            .product
            .option_edits
            .keys()
            .any(|(thread, _)| thread == &owner);
        let mut replies = Vec::new();
        let mut draw = |ui: &mut Ui<'_>| {
            for (item_id, request) in &requests {
                let suggested = request
                    .request_id
                    .starts_with(arco_agent_api::SUGGESTED_REPLY);
                if suggested && switching {
                    ui.text(assets::t("request.cancelSwitch"))
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                if let Some(resolution) = request_form(
                    ui,
                    (owner.clone(), (*item_id).clone()),
                    request,
                    &mut self.product.composer.question_drafts,
                    !self.product.connected
                        || responding.contains(&request.request_id)
                        || suggested && (switching || changing || running),
                ) {
                    replies.push((request.request_id.clone(), resolution));
                }
            }
        };
        if requests.len() > 1 {
            ui.scroll()
                .w_fill()
                .mx(inset)
                .max_h(260)
                .gap(8)
                .children(draw);
        } else {
            ui.column().w_fill().mx(inset).children(|ui| draw(ui));
        }
        for (id, resolution) in replies {
            self.action(
                "threads.respond",
                json!({"threadId":owner,"requestId":id,"resolution":resolution}),
            );
        }
    }
    pub(super) fn queued(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.product.queue.is_empty() {
            return;
        }
        let queue = std::mem::take(&mut self.product.queue);
        let can_steer = self.can_steer();
        let theme = ui.theme();
        let gap = if self.is_incomplete() { 6 } else { 0 };
        // Use the same column as the editor, including in split and wide conversations.
        ui.column()
            .w_fill()
            .mx(inset)
            .mt(gap)
            .rounded(14)
            .border(1, theme.border)
            .bg(theme.background.mix(theme.foreground, 0.025))
            .clip_children()
            .children(|ui| {
                ui.scroll().w_fill().max_h(144).gap(0).children(|ui| {
                    for (i, message) in queue.iter().enumerate() {
                        if i > 0 {
                            ui.column()
                                .w_fill()
                                .mx(12)
                                .h(1)
                                .bg(theme.border)
                                .children(|_| {});
                        }
                        ui.key(&message.id, |ui| self.queued_row(ui, message, can_steer));
                    }
                });
            });
        self.product.queue = queue;
    }

    fn queued_row(
        &mut self,
        ui: &mut Ui<'_>,
        message: &arco_proto::QueuedMessage,
        can_steer: bool,
    ) {
        let text = Self::queued_text(&message.content);
        let attached = attachment_summary(&message.content);
        // A slow cancellation must also exclude editing or steering this same message.
        let pending = self
            .product
            .pending
            .values()
            .find_map(|pending| match pending {
                Pending::EditQueue {
                    thread, queue_id, ..
                } if thread == &self.selected && queue_id == &message.id => {
                    Some("threads.editQueued")
                }
                Pending::Action { method, params, .. }
                    if matches!(*method, "threads.steerQueued" | "threads.cancelQueued")
                        && params["threadId"] == self.selected
                        && params["queueId"] == message.id =>
                {
                    Some(if params["stopAndSend"] == true {
                        "stopAndSend"
                    } else {
                        *method
                    })
                }
                _ => None,
            });
        let theme = ui.theme();
        let compact = ui.available_width() < 480. * theme.text_scale;
        ui.row()
            .w_fill()
            .pl(14)
            .pr(8)
            .py(4)
            .gap(8)
            .items_center()
            .children(|ui| {
                let zh = assets::current_language().starts_with("zh");
                let label = match pending {
                    Some("stopAndSend") => {
                        if zh {
                            "正在停止…"
                        } else {
                            "Stopping…"
                        }
                    }
                    Some("threads.steerQueued") => match (self.queue_waits(), zh) {
                        (true, true) => "发送中…",
                        (true, false) => "Sending…",
                        (false, true) => "引导中…",
                        (false, false) => "Steering…",
                    },
                    Some("threads.cancelQueued") => {
                        if zh {
                            "取消中…"
                        } else {
                            "Cancelling…"
                        }
                    }
                    Some("threads.editQueued") => {
                        if zh {
                            "退回中…"
                        } else {
                            "Returning…"
                        }
                    }
                    _ => assets::t("composer.queued"),
                };
                let icon = assets::icon_color_at(ui, "layers", false, theme.muted_foreground, 15.);
                ui.image(&icon).size(15, 15).aria_label(label);
                if !compact {
                    ui.text(label).text_size(12.).muted();
                }
                ui.column().w_fill().gap(2).children(|ui| {
                    let empty = text.trim().is_empty();
                    let preview = if empty {
                        attached.as_deref().unwrap_or_default()
                    } else {
                        text.as_ref()
                    };
                    ui.text(preview)
                        .w_fill()
                        .text_size(13.)
                        .line_height(19.)
                        .line_clamp(2);
                    if !empty && let Some(attached) = &attached {
                        ui.text(attached).text_size(12.).muted().w_fill().truncate();
                    }
                });
                ui.row()
                    .gap(2)
                    .items_center()
                    .disabled(!self.product.connected || pending.is_some())
                    .children(|ui| {
                        self.queue_actions(ui, message, can_steer, compact);
                    });
            });
    }

    fn queued_text(content: &[ContentBlock]) -> std::borrow::Cow<'_, str> {
        // CPUI copies the text before clamping to two lines. Keep the full blocks for Edit.
        const LIMIT: usize = 4096;
        let mut parts = content.iter().filter_map(|c| match c {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        });
        let first = parts.next().unwrap_or_default();
        if first.len() > LIMIT {
            return std::borrow::Cow::Borrowed(&first[..first.floor_char_boundary(LIMIT)]);
        }
        let mut text = std::borrow::Cow::Borrowed(first);
        for part in parts {
            if text.len() == LIMIT {
                break;
            }
            let text = text.to_mut();
            text.push('\n');
            let end = part.floor_char_boundary(LIMIT - text.len());
            text.push_str(&part[..end]);
            if end < part.len() {
                break;
            }
        }
        text
    }

    fn queue_actions(
        &mut self,
        ui: &mut Ui<'_>,
        message: &arco_proto::QueuedMessage,
        can_steer: bool,
        compact: bool,
    ) {
        let params = |thread: &str| json!({"threadId": thread, "queueId": message.id});
        if assets::button(ui, "pencil", assets::t("composer.editQueued")) {
            if message.content.iter().any(|part| {
                matches!(part, ContentBlock::Image { data, .. } if data.as_ref().is_none_or(String::is_empty))
            }) {
                self.status = assets::t("composer.editQueuedImageUnavailable").to_owned();
            } else {
                let owner = self.selected.clone();
                self.rpc(
                    "threads.editQueued",
                    params(&self.selected),
                    Pending::EditQueue {
                        thread: owner.clone(),
                        queue_id: message.id.clone(),
                        content: message.content.to_vec(),
                    },
                );
                self.mark_draft(&owner);
            }
        }
        if assets::button(ui, "x", assets::t("composer.cancelQueued")) {
            self.action("threads.cancelQueued", params(&self.selected));
        }
        let can_interrupt = self.can_stop_and_send();
        let waits = self.queue_waits();
        if can_steer || can_interrupt || waits {
            let zh = assets::current_language().starts_with("zh");
            let label = if can_steer {
                assets::t("composer.steer")
            } else if waits {
                assets::t("composer.send")
            } else if zh {
                "停止并发送"
            } else {
                "Stop and send"
            };
            let mut tint = composer_style::controls(ui);
            tint.foreground = tint.accent;
            tint.font_size_sm = 13.;
            let icon = assets::icon_color_at(ui, "arrow-up", false, tint.accent, 14.);
            let send = ui.with_theme(tint, |ui| {
                let button = ui.button(label).icon(&icon).icon_size(14.).small().ghost();
                if compact {
                    button.icon_only().tooltip(label).clicked()
                } else {
                    button.clicked()
                }
            });
            if send && can_interrupt {
                let mut params = params(&self.selected);
                params["stopAndSend"] = json!(true);
                params["confirmationContext"] = json!([self.generation, self.timeline.last_end]);
                let title = if zh {
                    "停止当前任务，并优先发送这条排队消息？"
                } else {
                    "Stop the current task and send this queued message next?"
                };
                self.product.dialogs.confirm = Some(("threads.steerQueued", params, title.into()));
            } else if send {
                self.action("threads.steerQueued", params(&self.selected));
            }
        }
    }

    /// The agent the composer sends to: the open conversation's, else the new one's.
    pub(crate) fn composer_agent(&self) -> Option<&arco_proto::AgentInfo> {
        let agent = self
            .product
            .thread
            .as_ref()
            .map(|thread| thread.agent_id.as_str())
            .unwrap_or(&self.product.agent);
        self.product.agents.iter().find(|entry| entry.id == agent)
    }
    pub(crate) fn attachment_agent(&self) -> Option<&arco_proto::AgentInfo> {
        if let Some(selection) = self.product.continuity.routes.get(self.draft_owner()) {
            return self
                .product
                .agents
                .iter()
                .find(|a| a.id == selection.target.agent_id);
        }
        self.composer_agent()
    }
    /// Files picked or dropped for the composer: images the agent takes are read and attached,
    /// anything else is mentioned by path in the message. Returns the paths to mention.
    pub(super) fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>) -> Vec<String> {
        let inline_images = self
            .attachment_agent()
            .is_some_and(|entry| entry.capabilities.image_input);
        let mut hints = Vec::new();
        for path in paths {
            let image_name = path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(image_extension);
            let path = path.to_string_lossy().into_owned();
            if !inline_images || !image_name {
                hints.push(path);
                continue;
            }
            self.rpc(
                "workspace.readFile",
                json!({"cwd":"","path":path}),
                Pending::Attachment {
                    thread: self.draft_owner().to_owned(),
                    path,
                    inline_images,
                },
            );
        }
        hints
    }
    /// An image pasted into the message, attached when the agent takes images.
    pub(super) fn attach_pasted(
        &mut self,
        image: &cpui::ClipboardImage,
        attachments: &mut Vec<ContentBlock>,
    ) -> bool {
        use base64::Engine;
        if !self
            .attachment_agent()
            .is_some_and(|entry| entry.capabilities.image_input)
        {
            self.report(self.no_images());
            return false;
        }
        attachments.push(ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(base64::engine::general_purpose::STANDARD.encode(image.png())),
            uri: None,
        });
        true
    }
    pub(crate) fn no_images(&self) -> String {
        let name = self
            .attachment_agent()
            .map_or(assets::t("composer.agent"), |agent| agent.name.as_str());
        assets::t("composer.noImages").replace("{agent}", name)
    }
    pub(crate) fn attach_path_hint(&mut self, owner: &str, path: &str) {
        let draft = self.drafts.entry(owner.into()).or_default();
        append_path_hint(draft, path);
        self.product
            .composer
            .mentioned
            .entry(owner.into())
            .or_default()
            .insert(path.into());
        self.mark_draft(owner);
        if owner == self.draft_owner() {
            self.product.composer.request_focus = true;
        }
    }
}

pub(super) fn image_extension(extension: &str) -> bool {
    ["png", "jpg", "jpeg", "gif", "webp"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

#[test]
fn queued_previews_bound_single_and_joined_text_at_utf8_boundaries() {
    let block = |text: &str| ContentBlock::Text { text: text.into() };
    let long = block(&"文".repeat(4096));
    let first = Conversation::queued_text(std::slice::from_ref(&long));
    assert!(matches!(first, std::borrow::Cow::Borrowed(_)));
    assert_eq!(first, "文".repeat(1365));
    let parts = [block("a"), long, block("z")];
    assert_eq!(
        Conversation::queued_text(&parts),
        format!("a\n{}", "文".repeat(1364))
    );
    assert_eq!(Conversation::queued_text(&[block("a"), block("b")]), "a\nb");
}
