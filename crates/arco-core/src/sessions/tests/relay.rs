use super::*;
use arco_proto::rpc::RelayInterruptParams;

fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<Thread>) {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(
        home,
        crate::registry::Registry::new([Arc::new(QueueAgent) as Arc<dyn arco_agent_api::Agent>])
            .unwrap(),
    );
    let mut state = Timeline::new(new_summary("queue-fixture", "live", "Test".into(), None));
    state.status = ThreadStatus::Running;
    state.session = Some(Arc::new(QuietSession));
    state.relay.attach(true);
    let thread = Arc::new(Thread::new(&core, state));
    (root, core, thread)
}
fn turn(thread: &Thread) -> RelayInterruptParams {
    let actions = thread.relay_actions().unwrap();
    RelayInterruptParams {
        thread_id: thread.state.lock().unwrap().summary.id.clone(),
        incarnation: actions.incarnation.unwrap(),
        turn_id: actions.turn_id.unwrap(),
    }
}

fn finish_choice(thread: &Thread, body: &str, reason: StopReason) {
    thread.handle(0, SessionEvent::Item(assistant("message", Some("t"), body)));
    thread.handle(
        0,
        SessionEvent::Item(ItemDraft {
            id: "end".into(),
            turn_id: Some("t".into()),
            ts: None,
            kind: ItemKind::TurnEnd {
                stop_reason: reason,
                usage: None,
                duration_ms: None,
            },
        }),
    );
    assert!(thread.state.lock().unwrap().suggested_reply.is_none());
    thread.handle(
        0,
        SessionEvent::TurnConfirmed {
            end_item_id: "end".into(),
        },
    );
}

const CHOICE: &str = "请确认你希望按哪种方式精简文档：\n\n1. **一步到位（推荐）**：\n   - 完整改造。\n2. **分两期开发**：\n   - 分步推进。\n\n你拍板选 1 还是 2，我就直接更新。";

enum ChoiceOutcome {
    Echo,
    Busy,
    Started,
    Deferred,
}
struct RejectedChoice(Weak<Thread>, ChoiceOutcome);
#[arco_agent_api::async_trait]
impl Session for RejectedChoice {
    fn native_id(&self) -> &str {
        "live"
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        if matches!(self.1, ChoiceOutcome::Deferred) {
            arco_agent_api::SUGGESTED_INPUT
                .with(|input| input.deferred.store(true, Ordering::Release));
            return Ok(());
        }
        if matches!(self.1, ChoiceOutcome::Started) {
            self.0
                .upgrade()
                .unwrap()
                .handle(0, SessionEvent::Status(ThreadStatus::Running));
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "missing receipt",
            ));
        }
        if matches!(self.1, ChoiceOutcome::Echo) {
            let thread = self.0.upgrade().unwrap();
            thread.handle(0, SessionEvent::Item(user("echo", Some("t2"), "1. 提交")));
            thread.handle(0, SessionEvent::Status(ThreadStatus::Running));
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "fake write failure",
            ));
        }
        Err(AgentError::new(
            ErrorCode::Busy,
            "fake rejection before write",
        ))
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        Ok(vec![])
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        panic!("native request")
    }
    async fn detach(&self) {}
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::new(arco_agent_api::WireLog::default())
    }
}

#[tokio::test]
async fn guarded_choice_failure_after_echo_or_before_write_can_retry() {
    for echo in [false, true] {
        let (_root, core, thread) = fixture();
        thread.state.lock().unwrap().session = Some(Arc::new(RejectedChoice(
            Arc::downgrade(&thread),
            if echo {
                ChoiceOutcome::Echo
            } else {
                ChoiceOutcome::Busy
            },
        )));
        finish_choice(&thread, CHOICE, StopReason::EndTurn);
        let data = thread.relay_actions().unwrap();
        let guard = Some((
            data.incarnation.unwrap(),
            data.pending_actions[0].action_id.clone(),
        ));
        let params = ThreadRespondParams {
            thread_id: "queue-fixture:live".into(),
            request_id: data.pending_actions[0].request_id.clone(),
            resolution: RequestResolution::Answered {
                answers: BTreeMap::from([("reply".into(), vec!["1. 提交".into()])]),
            },
        };
        let lock = thread.operations.lock().await;
        assert_eq!(
            thread
                .respond_guarded(params.clone(), guard.clone(), "phone")
                .await
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        drop(lock);
        thread.add_subscriber();
        thread.state.lock().unwrap().last_activity = Instant::now() - Duration::from_secs(1805);
        thread.maintain(Some(Duration::from_secs(1800))).await;
        assert!(thread.session().is_some());
        thread.remove_subscriber();
        let e = thread
            .respond_guarded(params.clone(), guard, "phone")
            .await
            .unwrap_err();
        assert_eq!(
            e.code,
            if echo {
                ErrorCode::AgentUnavailable
            } else {
                ErrorCode::Busy
            }
        );
        assert_eq!(thread.snapshot(None).pending_requests.len(), 1);
        assert!(!thread.relay_actions().unwrap().pending_actions[0].uncertain);
        thread.handle(
            0,
            SessionEvent::SuggestedEcho(user("late", Some("t2"), "1. 提交")),
        );
        assert_eq!(thread.snapshot(None).pending_requests.len(), 1);
        thread.state.lock().unwrap().session = Some(Arc::new(QuietSession));
        thread.respond_guarded(params, None, "local").await.unwrap();
        assert!(thread.snapshot(None).pending_requests.is_empty());
        drop(core);
    }
}

#[tokio::test]
async fn confirmed_progress_survives_missing_start_receipt_and_rejections_reopen_actions() {
    for deferred in [false, true] {
        let (_root, _core, thread) = fixture();
        thread.state.lock().unwrap().session = Some(Arc::new(RejectedChoice(
            Arc::downgrade(&thread),
            if deferred {
                ChoiceOutcome::Deferred
            } else {
                ChoiceOutcome::Started
            },
        )));
        finish_choice(&thread, CHOICE, StopReason::EndTurn);
        let data = thread.relay_actions().unwrap();
        let action = &data.pending_actions[0];
        let params = ThreadRespondParams {
            thread_id: "queue-fixture:live".into(),
            request_id: action.request_id.clone(),
            resolution: RequestResolution::Answered {
                answers: BTreeMap::from([("reply".into(), vec!["  原文  ".into()])]),
            },
        };
        let guard = Some((data.incarnation.unwrap(), action.action_id.clone()));
        let result = thread.respond_guarded(params.clone(), guard, "phone").await;
        if !deferred {
            assert_eq!(result.unwrap_err().code, ErrorCode::DeliveryUnknown);
            assert!(thread.relay_actions().unwrap().turn_id.is_some());
            assert_eq!(thread.snapshot(None).thread.status, ThreadStatus::Running);
            continue;
        }
        result.unwrap();
        let seq = thread.snapshot(None).seq;
        assert_eq!(thread.snapshot(None).pending_requests.len(), 1);
        thread.handle(
            0,
            SessionEvent::SuggestionReceipt {
                request_id: params.request_id.clone(),
                reply: arco_agent_api::SubmissionReply::Rejected,
            },
        );
        assert!(thread.snapshot(None).seq > seq);
        thread.handle(0, SessionEvent::Status(ThreadStatus::Error));
        assert!(!thread.relay_actions().unwrap().pending_actions[0].uncertain);
        thread.state.lock().unwrap().session = Some(Arc::new(QuietSession));
        thread.respond_guarded(params, None, "local").await.unwrap();
        assert!(thread.snapshot(None).pending_requests.is_empty());
    }
}

#[tokio::test]
async fn sensitive_body_never_offered_and_idle_unobserved_session_releases() {
    let (_root, _core, thread) = fixture();
    thread.handle(
        0,
        SessionEvent::NoSuggestion {
            item_id: "message".into(),
        },
    );
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    assert!(thread.snapshot(None).pending_requests.is_empty());
    let (_root, _core, thread) = fixture();
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    thread.state.lock().unwrap().last_activity = Instant::now() - Duration::from_secs(1801);
    thread.maintain(Some(Duration::from_secs(1800))).await;
    assert!(thread.session().is_none());
}

#[tokio::test]
async fn obsolete_choice_cannot_join_a_new_turn_queue() {
    let (_root, _core, thread) = fixture();
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    let params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id: thread
            .state
            .lock()
            .unwrap()
            .suggested_reply
            .clone()
            .unwrap(),
        resolution: RequestResolution::Cancelled,
    };
    thread.handle(0, SessionEvent::Status(ThreadStatus::Running));
    assert!(
        thread
            .dispatch_input(
                vec![ContentBlock::Text {
                    text: "stale".into()
                }],
                super::super::submission::Input::Suggestion(&params),
                None
            )
            .await
            .is_err()
    );
    assert!(thread.snapshot(None).queue.is_empty());
}

#[tokio::test]
async fn autonomous_choices_use_only_final_text_and_respect_workflows() {
    for (agent, turn, workflow, expected) in [
        ("antigravity", "t", false, 1),
        ("codex", "foreign", false, 0),
        ("claude", "message-id", false, 1),
        ("custom", "t", true, 0),
    ] {
        let (_root, _core, thread) = fixture();
        let wake = Arc::new(tokio::sync::Notify::new());
        {
            let mut state = thread.state.lock().unwrap();
            state.summary.agent_id = agent.into();
            if workflow {
                state.workflow_waiter = Arc::downgrade(&wake);
            }
        }
        thread.handle(
            0,
            SessionEvent::Item(assistant("part1", Some(turn), "1. 全量\n2. 增量")),
        );
        thread.handle(
            0,
            SessionEvent::Item(assistant("part2", Some(turn), "你选 1 还是 2？")),
        );
        thread.handle(
            0,
            SessionEvent::Item(ItemDraft {
                id: "plan".into(),
                ts: None,
                turn_id: Some(turn.into()),
                kind: ItemKind::Plan {
                    entries: vec![PlanEntry {
                        content: "finished".into(),
                        status: PlanStatus::Completed,
                    }],
                },
            }),
        );
        thread.handle(
            0,
            SessionEvent::Item(ItemDraft {
                id: "end".into(),
                turn_id: Some("t".into()),
                ts: None,
                kind: ItemKind::TurnEnd {
                    stop_reason: StopReason::EndTurn,
                    usage: None,
                    duration_ms: None,
                },
            }),
        );
        thread.handle(
            0,
            SessionEvent::AutonomousEnd {
                end_item_id: "end".into(),
            },
        );
        assert_eq!(
            thread.snapshot(None).pending_requests.len(),
            expected,
            "{agent}"
        );
        assert!(thread.state.lock().unwrap().confirmed_turn_ends.is_empty());
    }
}

#[tokio::test]
async fn suggested_reply_is_optional_and_can_be_submitted_only_once() {
    let (_root, _core, thread) = fixture();
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    let snapshot = thread.snapshot(Some(1));
    assert_eq!(snapshot.thread.status, ThreadStatus::Idle);
    assert!(!thread.state.lock().unwrap().has_work());
    let ItemKind::Request(request) = &snapshot.pending_requests[0].kind else {
        panic!()
    };
    let RequestBody::Questions { questions } = &request.body else {
        panic!()
    };
    assert_eq!(questions[0].choices[0].label, "1. 一步到位（推荐）");
    assert_eq!(questions[0].choices[1].label, "2. 分两期开发");
    let actions = thread.relay_actions().unwrap();
    let guard = (
        actions.incarnation.unwrap(),
        actions.pending_actions[0].action_id.clone(),
    );
    let params = ThreadRespondParams {
        thread_id: snapshot.thread.id,
        request_id: request.request_id.clone(),
        resolution: RequestResolution::Answered {
            answers: BTreeMap::from([("reply".into(), vec!["2. 分两期开发".into()])]),
        },
    };
    assert_eq!(
        super::super::choices::reply(&params.resolution)
            .unwrap()
            .as_deref(),
        Some("2. 分两期开发")
    );
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(guard), "phone"),
        thread.respond_guarded(params, None, "local")
    );
    assert_ne!(a.is_ok(), b.is_ok(), "{a:?} {b:?}");
    assert!(thread.snapshot(None).pending_requests.is_empty());
    assert!(
        matches!(&thread.snapshot(None).items.last().unwrap().kind, ItemKind::Request(r)
        if matches!(&r.resolution, Some(RequestResolution::Answered { answers }) if answers["reply"] == ["2. 分两期开发"]))
    );
    assert_eq!(thread.state.lock().unwrap().status, ThreadStatus::Running);
}

#[tokio::test]
async fn suggested_reply_rejects_invalid_answers_and_keeps_failed_sends_retryable() {
    let (_root, _core, thread) = fixture();
    thread.state.lock().unwrap().session = Some(Arc::new(RefusingSession));
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    let request_id = thread
        .state
        .lock()
        .unwrap()
        .suggested_reply
        .clone()
        .unwrap();
    let mut params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id,
        resolution: RequestResolution::Answered {
            answers: BTreeMap::new(),
        },
    };
    assert_eq!(
        thread
            .respond_guarded(params.clone(), None, "client")
            .await
            .unwrap_err()
            .code,
        ErrorCode::BadRequest
    );
    params.resolution = RequestResolution::Answered {
        answers: BTreeMap::from([("reply".into(), vec!["手工说明".into()])]),
    };
    assert!(
        thread
            .respond_guarded(params.clone(), None, "client")
            .await
            .is_err()
    );
    {
        let mut state = thread.state.lock().unwrap();
        assert!(state.suggested_answer.is_none());
        assert_eq!(state.pending.len(), 1);
        state.session = Some(Arc::new(QuietSession));
    }
    thread
        .respond_guarded(params, None, "client")
        .await
        .unwrap();
    assert!(thread.snapshot(None).pending_requests.is_empty());
}

#[tokio::test]
async fn suggested_reply_ignores_history_native_questions_and_unsuccessful_turns() {
    for reason in [
        StopReason::Error,
        StopReason::Cancelled,
        StopReason::MaxTokens,
        StopReason::Refusal,
    ] {
        let (_root, _core, thread) = fixture();
        finish_choice(&thread, CHOICE, reason);
        assert!(thread.snapshot(None).pending_requests.is_empty());
    }
    let (_root, _core, thread) = fixture();
    let mut native = approval_request();
    let ItemKind::Request(r) = &mut native.kind else {
        panic!()
    };
    r.body = RequestBody::Questions { questions: vec![] };
    r.resolution = Some(RequestResolution::Cancelled);
    thread.handle(0, SessionEvent::Item(native));
    finish_choice(&thread, CHOICE, StopReason::EndTurn);
    assert!(thread.snapshot(None).pending_requests.is_empty());
    let mut state = thread.state.lock().unwrap();
    state.clear_items();
    state.load_items(vec![assistant("old", None, CHOICE)]);
    assert!(state.pending_requests().is_empty());
}

#[tokio::test]
async fn suggested_reply_dismissal_and_manual_send_leave_no_stale_action() {
    for cancel in [false, true] {
        let (_root, _core, thread) = fixture();
        finish_choice(&thread, CHOICE, StopReason::EndTurn);
        let request_id = thread
            .state
            .lock()
            .unwrap()
            .suggested_reply
            .clone()
            .unwrap();
        let params = ThreadRespondParams {
            thread_id: "queue-fixture:live".into(),
            request_id,
            resolution: RequestResolution::Cancelled,
        };
        if cancel {
            thread
                .respond_guarded(params.clone(), None, "local")
                .await
                .unwrap();
            assert_eq!(thread.state.lock().unwrap().status, ThreadStatus::Idle);
        } else {
            thread
                .send(
                    vec![ContentBlock::Text {
                        text: "自己回复".into(),
                    }],
                    Some(ThreadSendMode::Queue),
                    None,
                )
                .await
                .unwrap();
        }
        assert!(thread.respond_guarded(params, None, "local").await.is_err());
        assert!(thread.snapshot(None).pending_requests.is_empty());
    }
}

#[tokio::test]
async fn stop_and_send_prioritizes_only_the_confirmed_queue_entry() {
    for managed in [false, true] {
        let (_root, core, thread) = fixture();
        let stale = turn(&thread);
        {
            let mut state = thread.state.lock().unwrap();
            state.managed = managed;
            state.relay.start();
            for body in ["first", "second", "third"] {
                state
                    .enqueue(
                        &core,
                        vec![ContentBlock::Text { text: body.into() }],
                        Some(("device".into(), body.into())),
                    )
                    .unwrap();
            }
        }
        let current = turn(&thread);
        assert!(
            thread
                .stop_and_send_queued("q:2", "device", Some(&stale))
                .await
                .is_err()
        );
        assert!(
            thread
                .stop_and_send_queued("q:2", "other", Some(&current))
                .await
                .is_err()
        );
        thread
            .stop_and_send_queued("q:2", "device", Some(&current))
            .await
            .unwrap();
        assert!(
            thread
                .stop_and_send_queued("q:1", "device", Some(&current))
                .await
                .is_err()
        );
        let mut state = thread.state.lock().unwrap();
        assert_eq!(
            state
                .queue
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["q:2", "q:1", "q:3"]
        );
        assert!(!state.ready_to_send());
        state.status = ThreadStatus::Idle;
        assert!(state.ready_to_send());
    }
}

#[tokio::test]
async fn relay_stop_holds_managed_queue_and_clears_unmanaged_only_for_current_turn() {
    for managed in [false, true] {
        let (_root, core, thread) = fixture();
        let stale = turn(&thread);
        {
            let mut state = thread.state.lock().unwrap();
            state.managed = managed;
            state.relay.start();
            state
                .enqueue(
                    &core,
                    vec![ContentBlock::Text {
                        text: "queued".into(),
                    }],
                    None,
                )
                .unwrap();
        }
        if managed {
            thread.reservation.store(1, Ordering::Release)
        }
        assert!(thread.interrupt_relay(stale).await.is_err());
        assert_eq!(
            thread.reservation.load(Ordering::Acquire),
            u8::from(managed)
        );
        assert_eq!(thread.state.lock().unwrap().queue.len(), 1);
        let valid = turn(&thread);
        thread.interrupt_relay(valid.clone()).await.unwrap();
        assert!(thread.interrupt_relay(valid).await.is_err());
        let state = thread.state.lock().unwrap();
        assert_eq!(state.queue.len(), usize::from(managed));
        assert_eq!(state.queue_held, managed);
        assert_eq!(
            thread.reservation.load(Ordering::Acquire),
            if managed { 2 } else { 0 }
        );
    }
}

#[tokio::test]
async fn relay_approval_reuse_and_concurrency() {
    let (_root, _core, thread) = fixture();
    let request = approval_request();
    thread.state.lock().unwrap().item(request.clone());
    let guard = || {
        let actions = thread.relay_actions().unwrap();
        (
            actions.incarnation.unwrap(),
            actions.pending_actions[0].action_id.clone(),
        )
    };
    let params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id: "71".into(),
        resolution: RequestResolution::Cancelled,
    };
    let stale = guard();
    {
        let mut state = thread.state.lock().unwrap();
        state.generation += 1;
        state.session = Some(Arc::new(QuietSession));
        state.relay.attach(true);
        state.item(request);
    }
    let current = guard();
    assert!(
        thread
            .respond_guarded(
                params.clone(),
                Some((stale.0.clone(), current.1.clone())),
                "phone"
            )
            .await
            .is_err()
    );
    assert!(
        thread
            .respond_guarded(params.clone(), Some((current.0.clone(), stale.1)), "phone")
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(current.clone()), "phone"),
        thread.respond_guarded(params, Some(current), "phone")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(thread.relay_actions().unwrap().pending_actions.is_empty());
}

fn approval_request() -> ItemDraft {
    ItemDraft {
        id: "approval".into(),
        ts: None,
        turn_id: None,
        kind: ItemKind::Request(arco_proto::InteractionRequest {
            request_id: "71".into(),
            call_id: None,
            title: "Approve".into(),
            detail: None,
            body: arco_proto::RequestBody::Permission { options: vec![] },
            resolution: None,
        }),
    }
}

#[tokio::test]
async fn snapshots_keep_all_pending_requests_separate_from_the_history_page() {
    let (_root, _core, thread) = fixture();
    {
        let mut state = thread.state.lock().unwrap();
        for id in ["first", "second", "resolved"] {
            let mut draft = approval_request();
            draft.id = id.into();
            let ItemKind::Request(request) = &mut draft.kind else {
                unreachable!()
            };
            request.request_id = format!("codex:async:{id}");
            if id == "resolved" {
                request.resolution = Some(RequestResolution::Cancelled);
            }
            state.item(draft);
        }
        for index in 0..60 {
            state.item(assistant(&format!("later-{index}"), None, "Still working"));
        }
        let mut recent = approval_request();
        recent.id = "recent".into();
        state.item(recent);
    }
    for limit in [12, 50] {
        let snapshot = thread.snapshot(Some(limit));
        assert_eq!(snapshot.items.len(), limit as usize);
        assert!(snapshot.has_more);
        assert!(!snapshot.items.iter().any(|item| item.id == "first"));
        assert_eq!(
            snapshot
                .pending_requests
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second", "recent"]
        );
        let before = snapshot.items[0].ordinal;
        let previous = thread
            .items(before, Some(limit), Some(snapshot.seq), false)
            .unwrap();
        assert_eq!(previous.items.last().unwrap().ordinal + 1, before);
    }
    {
        let mut state = thread.state.lock().unwrap();
        let _ = state.resolve("codex:async:first", RequestResolution::Cancelled);
    }
    assert_eq!(thread.snapshot(Some(12)).pending_requests.len(), 2);
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn async_question_survives_replay_and_can_only_be_dismissed_once() {
    let (_root, _core, thread) = fixture();
    let mut draft = approval_request();
    let ItemKind::Request(r) = &mut draft.kind else {
        unreachable!()
    };
    r.request_id = "codex:async:call_1".into();
    r.call_id = Some("call_1".into());
    r.body = RequestBody::Questions {
        questions: vec![Question {
            id: "0".into(),
            header: None,
            text: "Which?".into(),
            choices: vec![],
            allow_free_text: true,
            multi_select: false,
            optional: false,
        }],
    };
    let request_id = r.request_id.clone();
    draft.id = "call_1".into();
    let history = assistant("call_1", None, "Which?");
    {
        let mut state = thread.state.lock().unwrap();
        state.summary = new_summary("codex", "live", "Test".into(), None);
        state.item(draft);
        state.update_status();
        assert_eq!(state.summary.status, ThreadStatus::AwaitingInput);
        assert!(!state.blocking_input());
        assert!(state.merge_history(vec![history.clone()]).is_empty());
        state.status = ThreadStatus::Idle;
        state.update_status();
        assert!(!state.active() && state.has_work());
    }
    let actions = thread.relay_actions().unwrap();
    let guard = (
        actions.incarnation.unwrap(),
        actions.pending_actions[0].action_id.clone(),
    );
    let params = ThreadRespondParams {
        thread_id: "codex:live".into(),
        request_id,
        resolution: RequestResolution::Cancelled,
    };
    let (a, b) = tokio::join!(
        thread.respond_guarded(params.clone(), Some(guard), "phone"),
        thread.respond_guarded(params, None, "local")
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(thread.relay_actions().unwrap().pending_actions.is_empty());
    let mut state = thread.state.lock().unwrap();
    assert!(state.merge_history(vec![history]).is_empty());
    assert!(!state.has_work());
    assert_eq!(user_count(&state), 0);
}

#[tokio::test]
async fn relay_approval_survives_disconnected_waiter() {
    let (_root, _core, thread) = fixture();
    thread.state.lock().unwrap().item(approval_request());
    let actions = thread.relay_actions().unwrap();
    let params = ThreadRespondParams {
        thread_id: "queue-fixture:live".into(),
        request_id: "71".into(),
        resolution: RequestResolution::Cancelled,
    };
    let guard = Some((
        actions.incarnation.unwrap(),
        actions.pending_actions[0].action_id.clone(),
    ));
    let lock = thread.operations.lock().await;
    let waiter = thread
        .clone()
        .dispatch_response(params, guard, "phone".into());
    drop(waiter);
    drop(lock);
    tokio::time::timeout(Duration::from_secs(2), async {
        while !thread.relay_actions().unwrap().pending_actions.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
