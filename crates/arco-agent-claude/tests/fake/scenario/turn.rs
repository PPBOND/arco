use super::*;

#[derive(Default)]
struct Turn {
    streaming: Vec<(String, String)>,
    reasoning: Vec<(String, String, bool)>,
    prompt_id: Option<String>,
    final_id: Option<String>,
    completed: bool,
    notified: bool,
    resolved: bool,
    shell: Vec<(ToolStatus, Vec<ToolContent>)>,
}
pub(super) async fn exercise(
    session: &Arc<dyn Session>,
    receiver: &mut Events,
    temp: &tempfile::TempDir,
) -> String {
    let mut state = Turn::default();
    for step in ["always", "questions", "plan"] {
        state.wait_request(receiver, step).await;
        let resolution = match step {
            "always" => RequestResolution::Selected {
                option_id: "always".into(),
            },
            "questions" => RequestResolution::Answered {
                answers: BTreeMap::from([("Which?".into(), vec!["A".into(), "B".into()])]),
            },
            _ => RequestResolution::Selected {
                option_id: "deny".into(),
            },
        };
        if step == "always" {
            assert!(session.steerable_turn().is_none());
            assert_eq!(
                session
                    .steer(
                        state.prompt_id.as_deref().unwrap(),
                        vec![text("must not send")]
                    )
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Busy
            );
            exercise_side(session, temp).await;
            let checkpoint = state.prompt_id.as_deref().unwrap();
            assert_eq!(
                session
                    .rewind_files(checkpoint, true)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Busy
            );
        }
        if step == "plan" {
            session.send(vec![text("fold this turn")]).await.unwrap();
        }
        session.respond(step, resolution).await.unwrap();
    }
    assert_eq!(
        state.streaming,
        vec![
            ("message:0".into(), "ing".into()),
            ("message:1".into(), "hello".into())
        ]
    );
    assert_eq!(state.final_id.as_deref(), Some("message:1"));
    state.finish(receiver).await;
    state.check_shell();
    assert_eq!(
        next(receiver).await,
        SessionEvent::TurnConfirmed {
            end_item_id: format!("turn:{ASSISTANT_ID}"),
        }
    );
    assert_eq!(
        next(receiver).await,
        SessionEvent::Status(ThreadStatus::Idle)
    );
    state.prompt_id.unwrap()
}
async fn exercise_side(session: &Arc<dyn Session>, temp: &tempfile::TempDir) {
    assert_eq!(
        session.side_question("What now?").await.unwrap(),
        "Side answer"
    );
    let side_id = temp.path().join("side-control-id");
    let cancelled = temp.path().join("side-control-cancelled");
    for desktop in [false, true] {
        let pending_session = session.clone();
        let pending = tokio::spawn(async move {
            if desktop {
                pending_session
                    .ask_side_chat("hold a native side question", &[])
                    .await
            } else {
                pending_session
                    .side_question("hold a native side question")
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !side_id.is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(5), async {
            while !cancelled.is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // This reply is a barrier after the fake's late response to the cancelled request.
        assert_eq!(
            session.side_question("What now?").await.unwrap(),
            "Side answer"
        );
        fs::remove_file(&side_id).unwrap();
        fs::remove_file(&cancelled).unwrap();
    }
    assert_eq!(
        session
            .clone()
            .ask_side_chat(
                "desktop side follow-up",
                &[arco_agent_api::SideExchange {
                    question: "Side question",
                    response: "First side answer",
                }]
            )
            .await
            .unwrap(),
        "Side answer"
    );
    let log = session
        .wire_log()
        .snapshot()
        .into_iter()
        .map(|entry| entry.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!log.contains("hold a native side question"));
    assert!(!log.contains("desktop side follow-up"));
    assert!(!log.contains("Late private answer"));
}
impl Turn {
    async fn wait_request(&mut self, receiver: &mut Events, step: &str) {
        loop {
            match next(receiver).await {
                SessionEvent::TextDelta { item_id, delta } => self.streaming.push((item_id, delta)),
                SessionEvent::Item(item) => match item.kind {
                    ItemKind::UserMessage { content, .. } => {
                        if content.first() == Some(&text(PROMPT)) {
                            self.prompt_id = Some(item.id);
                        } else {
                            assert_eq!(content, vec![text("fold this turn")]);
                        }
                    }
                    ItemKind::Reasoning { text, streaming } => {
                        self.reasoning.push((item.id, text, streaming));
                    }
                    ItemKind::AgentMessage {
                        text,
                        streaming: false,
                    } if text == "hello" => self.final_id = Some(item.id),
                    ItemKind::ToolCall(call) => self.tool(call),
                    ItemKind::Notice {
                        level: NoticeLevel::Warning,
                        text,
                        ..
                    } => {
                        assert_eq!(item.id, "task:shell-task:failed");
                        assert_eq!(
                            text,
                            "Background task failed: Command failed with exit code 3"
                        );
                    }
                    ItemKind::Notice {
                        level: NoticeLevel::Info,
                        text,
                        ..
                    } if text == "Background task completed: Child finished" => {
                        assert!(self.prompt_id.is_some());
                        assert_eq!(item.turn_id, self.prompt_id);
                        self.notified = true;
                    }
                    ItemKind::Request(request)
                        if request.request_id == step && request.resolution.is_none() =>
                    {
                        break;
                    }
                    ItemKind::Request(request) if request.resolution.is_some() => {
                        self.resolved = true
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    fn tool(&mut self, call: arco_proto::ToolCall) {
        if call.kind == ToolKind::Agent && call.status == ToolStatus::Completed {
            assert_eq!(
                call.output.unwrap()["subagentItems"][0]["kind"]["text"],
                "child text"
            );
            self.completed = true;
        } else if call.call_id == "foreground" {
            assert_ne!(call.status, ToolStatus::Failed);
        } else if call.call_id == "shell" {
            self.shell.push((call.status, call.content));
        }
    }
    async fn finish(&mut self, receiver: &mut Events) {
        let mut limits = Vec::new();
        loop {
            match next(receiver).await {
                SessionEvent::Item(item) => match item.kind {
                    ItemKind::Reasoning { text, streaming } => {
                        self.reasoning.push((item.id, text, streaming));
                    }
                    ItemKind::Request(request) if request.resolution.is_some() => {
                        self.resolved = true
                    }
                    ItemKind::TurnEnd {
                        stop_reason: StopReason::EndTurn,
                        duration_ms: Some(123),
                        usage: Some(usage),
                    } => {
                        assert_eq!(usage.input, Some(7));
                        assert_eq!(item.turn_id.as_deref(), Some(ASSISTANT_ID));
                        assert_eq!(item.id, format!("turn:{ASSISTANT_ID}"));
                        break;
                    }
                    _ => {}
                },
                SessionEvent::Usage(usage)
                    if usage.last_turn.is_none() && !usage.rate_limits.is_empty() =>
                {
                    let limit = &usage.rate_limits[0];
                    assert_eq!(limit.label, "five_hour");
                    assert_eq!(limit.resets_at, Some(1_795_392_000_000));
                    limits.push(limit.used_percent);
                }
                _ => {}
            }
        }
        assert_eq!(
            self.reasoning,
            [
                ("message:0".into(), "think".into(), true),
                ("message:0".into(), "thinking".into(), false),
            ]
        );
        assert_eq!(limits, [75.0, 0.0, 100.0, 100.0]);
        assert!(self.completed && self.notified && self.resolved);
    }
    fn check_shell(&self) {
        let terminal = |exit_code| ToolContent::Terminal {
            command: Some("exit 3".into()),
            cwd: None,
            output: "Command running in background with ID: shell-task.".into(),
            output_deferred: None,
            exit_code,
        };
        assert_eq!(
            self.shell,
            [
                (ToolStatus::InProgress, Vec::new()),
                (ToolStatus::InProgress, vec![terminal(None)]),
                (ToolStatus::Failed, vec![terminal(Some(3))]),
            ]
        );
    }
}
