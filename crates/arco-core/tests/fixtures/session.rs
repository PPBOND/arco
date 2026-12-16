use super::*;

impl FakeSession {
    pub(super) fn event(&self, event: SessionEvent) {
        if let SessionEvent::Options(options) = &event {
            self.options.lock().unwrap().clone_from(options);
        }
        if let SessionEvent::Item(item) = &event {
            let mut items = self.items.lock().unwrap();
            match items.iter_mut().find(|known| known.id == item.id) {
                Some(known) => known.clone_from(item),
                None => items.push(item.clone()),
            }
        }
        self.sink.send(event).unwrap();
    }

    pub(super) fn item(&self, id: &str, kind: ItemKind) {
        self.event(SessionEvent::Item(draft(id, kind)));
    }

    pub(super) fn request_permission(&self) {
        self.item(
            "permission",
            ItemKind::Request(InteractionRequest {
                request_id: "permission".into(),
                call_id: None,
                title: "Confirm?".into(),
                detail: None,
                body: RequestBody::Permission {
                    options: vec![PermissionOption {
                        id: "allow".into(),
                        label: "Allow once".into(),
                        kind: PermissionOptionKind::AllowOnce,
                    }],
                },
                resolution: None,
            }),
        );
    }

    pub(super) fn input(&self, content: Vec<ContentBlock>) {
        let mut prompts = self.prompts.lock().unwrap();
        self.event(SessionEvent::Item(ItemDraft {
            turn_id: Some(format!("turn-{}", prompts.len())),
            ..draft(
                &format!("user-{}", prompts.len()),
                ItemKind::UserMessage {
                    content: content.clone(),
                },
            )
        }));
        prompts.push(content);
        self.event(SessionEvent::Status(ThreadStatus::Running));
    }

    pub(super) fn end(&self, id: &str, stop_reason: StopReason) {
        self.item(
            id,
            ItemKind::TurnEnd {
                stop_reason,
                usage: None,
                duration_ms: None,
            },
        );
    }
}

#[async_trait]
impl Session for FakeSession {
    fn native_id(&self) -> &str {
        &self.id
    }

    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.options.lock().unwrap().clone())
    }

    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        require_auth(&self.authenticated)?;
        if content.iter().any(
            |block| matches!(block, ContentBlock::Text { text } if text == "Reject queued steering"),
        ) {
            self.steering.notify_one();
            self.finish_steer.notified().await;
            return Err(AgentError::new(ErrorCode::BadRequest, "Fake steering rejected"));
        }
        let finish = content.iter().any(
            |block| matches!(block, ContentBlock::Text { text } if text == "Finish queue fixture turn"),
        );
        let permission = content.iter().any(
            |block| matches!(block, ContentBlock::Text { text } if text == "Request approval before stop"),
        );
        let fail = content.iter().any(
            |block| matches!(block, ContentBlock::Text { text } if text == "Show a reviewable failure"),
        );
        self.input(content);
        if permission {
            self.request_permission();
        }
        if fail {
            let attempt = self.prompts.lock().unwrap().len();
            self.item(
                &format!("error-{attempt}"),
                ItemKind::Notice {
                    level: arco_proto::NoticeLevel::Error,
                    text: "Fake reviewable failure".into(),
                    detail: None,
                },
            );
            self.end(&format!("failed-{attempt}"), StopReason::Error);
        }
        if finish {
            let attempt = self.prompts.lock().unwrap().len();
            self.end(&format!("queue-end-{attempt}"), StopReason::EndTurn);
        }
        Ok(())
    }

    async fn interrupt(&self) -> Result<()> {
        self.end("interrupt", StopReason::Cancelled);
        Ok(())
    }

    async fn set_option(&self, _: &str, value: &str) -> Result<Vec<ConfigOption>> {
        let options = vec![model(value)];
        self.options.lock().unwrap().clone_from(&options);
        Ok(options)
    }

    async fn respond(&self, id: &str, resolution: RequestResolution) -> Result<()> {
        assert_eq!(id, "permission");
        assert_eq!(
            resolution,
            RequestResolution::Selected {
                option_id: "allow".into()
            }
        );
        for item in self.items.lock().unwrap().iter_mut() {
            if let ItemKind::Request(request) = &mut item.kind {
                request.resolution = Some(resolution.clone());
            }
        }
        self.item(
            "message",
            ItemKind::AgentMessage {
                text: "Fake stream".into(),
                streaming: false,
            },
        );
        self.item(
            "end",
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: Some(TokenUsage {
                    input: Some(12),
                    output: Some(7),
                    ..Default::default()
                }),
                duration_ms: Some(4_000),
            },
        );
        for _ in 0..2 {
            self.event(SessionEvent::TurnConfirmed {
                end_item_id: "end".into(),
            });
        }
        Ok(())
    }

    async fn side_question(&self, question: &str) -> Result<String> {
        Ok(format!("Side answer: {question}"))
    }

    async fn detach(&self) {
        self.detaches.fetch_add(1, Ordering::Relaxed);
    }

    fn wire_log(&self) -> Arc<WireLog> {
        self.log.clone()
    }

    fn background_processes(&self) -> usize {
        usize::from(self.background.load(Ordering::Relaxed))
    }
}

pub(super) fn draft(id: &str, kind: ItemKind) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: Some("turn".into()),
        kind,
    }
}
