use super::*;
use arco_proto::StopReason;

#[tokio::test]
async fn advertised_side_settings_are_bound_to_the_actual_fork_model() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::new(
        crate::home::Home::open(temp.path().join("arco"), temp.path().into()).unwrap(),
        Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let mut state = Timeline::new(super::super::new_summary(
        "codex",
        "native",
        "Parent".into(),
        None,
    ));
    state.summary.model = Some("fixture-model".into());
    state.options=serde_json::from_value(serde_json::json!([
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"medium","choices":[{"name":"High","value":"high"},{"name":"Other","value":"other","danger":true}]},
        {"id":"serviceTier","name":"Speed","category":"other","currentValue":"default","choices":[{"name":"Fast","value":"priority"}]}
    ])).unwrap();
    let thread = Thread::new(&core, state);
    let mut settings = SideChatOptions {
        effort: Some("high".into()),
        service_tier: Some("priority".into()),
    };
    assert!(
        thread
            .check_side_options(&settings, Some("fixture-model"))
            .is_ok()
    );
    assert!(thread.check_side_options(&settings, Some("wrong")).is_err());
    settings.effort = Some("other".into());
    assert!(thread.check_side_options(&settings, None).is_err());
    settings.effort = None;
    settings.service_tier = Some("ultrafast".into());
    assert!(thread.check_side_options(&settings, None).is_err());
}

fn item(ordinal: u64, kind: ItemKind) -> Item {
    Item {
        id: ordinal.to_string(),
        ordinal,
        ts: None,
        turn_id: Some("native-turn".into()),
        kind,
    }
}

fn answer(ordinal: u64, text: &str, streaming: bool) -> Item {
    item(
        ordinal,
        ItemKind::AgentMessage {
            text: text.into(),
            streaming,
        },
    )
}

#[test]
fn progress_cursor_keeps_growth_at_the_same_ordinal_and_the_turn_end() {
    let mut state = Timeline::new(super::super::new_summary(
        "codex",
        "native",
        "Parent".into(),
        None,
    ));
    let user = item(
        1,
        ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: "The native fork already has this user prompt".into(),
            }],
        },
    );
    state.items = Arc::new(vec![user.clone(), answer(2, "Partial", true)]);
    let (first, cursor, boundary) = Cursor::capture(&state, None);
    assert!(boundary.is_none());
    assert!(first.contains("Partial"));
    assert!(!first.contains("already has"));
    state.items = Arc::new(vec![
        user,
        answer(2, "Partial with a final suffix", false),
        item(
            3,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
        ),
    ]);
    let (delta, cursor, _) = Cursor::capture(&state, Some(&cursor));
    assert!(delta.contains("with a final suffix"));
    assert!(delta.contains("Turn status"));
    assert!(!delta.contains("Partial"));
    assert!(Cursor::capture(&state, Some(&cursor)).0.is_empty());
    let (at_boundary, _, boundary) = Cursor::capture(&state, None);
    assert_eq!(boundary.as_deref(), Some("native-turn"));
    assert!(at_boundary.is_empty());
}

#[tokio::test]
async fn fixed_snapshot_keeps_its_cursor_when_the_main_answer_grows() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::new(
        crate::home::Home::open(temp.path().join("arco"), temp.path().into()).unwrap(),
        Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    let mut state = Timeline::new(super::super::new_summary(
        "codex",
        "native",
        "Parent".into(),
        None,
    ));
    state.items = Arc::new(vec![answer(1, "Initial progress", true)]);
    let thread = Thread::new(&core, state);
    let (reference, cursor, _) = thread.side_reference(None, false).unwrap();
    assert!(reference.contains("Initial progress"));
    let cursor = cursor.unwrap();
    thread.state.lock().unwrap().items =
        Arc::new(vec![answer(1, "Initial progress with new detail", true)]);
    let (fixed, next, _) = thread.side_reference(Some(&cursor), false).unwrap();
    assert!(fixed.is_empty() && next.is_none());
    let (live, _, _) = thread.side_reference(Some(&cursor), true).unwrap();
    assert!(live.contains("with new detail"));
    assert!(!live.contains("Initial progress"));
}

#[test]
fn progress_reference_limits_rows_bytes_and_serializes_history_as_data() {
    let mut state = Timeline::new(super::super::new_summary(
        "codex",
        "native",
        "Parent".into(),
        None,
    ));
    state.items = Arc::new(
        (1..260)
            .map(|ordinal| {
                answer(
                    ordinal,
                    &format!("{} marker {ordinal}", "引\n\"".repeat(3_100)),
                    true,
                )
            })
            .collect(),
    );
    let (reference, cursor, _) = Cursor::capture(&state, None);
    assert!(reference.contains("marker 259"));
    assert!(!reference.contains("marker 1\""));
    assert!(reference.len() <= REFERENCE_BYTES + REFERENCE_HEADER.len());
    assert_eq!(cursor.marks.len(), SCAN_ITEMS);
    assert!(
        reference
            .lines()
            .skip(1)
            .all(|row| serde_json::from_str::<(String, String)>(row).is_ok())
    );
}

#[test]
fn close_cancels_only_matching_connection_chat_and_rejects_late_admission() {
    let params = |chat_id| SideChatParams {
        id: SideChatId {
            thread_id: "codex:test".into(),
            chat_id,
        },
        question: "A question".into(),
        follow: true,
        require_existing: false,
        inference: Default::default(),
    };
    let mut first = Slot::default();
    let mut second = Slot::default();
    let started = first.prepare(params(1)).unwrap();
    let mut other = params(2);
    other.id.thread_id = "codex:other".into();
    let concurrent = first.prepare(other.clone()).unwrap();
    assert!(started.closed.has_changed().is_ok());
    let independent = second.prepare(params(1)).unwrap();
    assert!(first.prepare(params(1)).is_err());
    first.close(&params(2).id);
    assert!(started.closed.has_changed().is_ok());
    first.close(&params(1).id);
    assert!(started.closed.has_changed().is_err());
    assert!(concurrent.closed.has_changed().is_ok());
    drop(concurrent);
    other.require_existing = true;
    let continued = first.prepare(other).unwrap();
    let mut at_capacity = Vec::new();
    for id in 3..=13 {
        let mut ask = params(id);
        ask.id.thread_id = format!("codex:{id}");
        at_capacity.push(first.prepare(ask).unwrap());
    }
    assert!(matches!(first.prepare(params(14)), Err(e) if e.code == ErrorCode::Busy));
    assert!(continued.closed.has_changed().is_ok());
    assert!(at_capacity.iter().all(|q| q.closed.has_changed().is_ok()));
    first.close_thread("codex:other");
    assert!(continued.closed.has_changed().is_err());
    assert!(independent.closed.has_changed().is_ok());
    assert!(first.prepare(params(1)).is_err());
    assert!(first.prepare(params(14)).is_ok());
    let mut continuation = params(1);
    continuation.require_existing = true;
    let missing = Slot::default().prepare(continuation);
    assert!(matches!(missing, Err(error) if error.code == ErrorCode::HistoryChanged));
}

struct FixtureSide(SideChatAccount);

#[arco_agent_api::async_trait]
impl SideChat for FixtureSide {
    fn model(&self) -> &str {
        "fixture"
    }
    fn reasoning_effort(&self) -> Option<&str> {
        Some("high")
    }
    fn service_tier(&self) -> Option<&str> {
        Some("default")
    }
    fn account(&self) -> &SideChatAccount {
        &self.0
    }
    fn can_continue(&self) -> bool {
        true
    }
    async fn ask(
        &self,
        question: &str,
        _reference: &str,
        _inference: &SideChatOptions,
    ) -> Result<String> {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        Ok(question.to_owned())
    }
}

async fn fixture_chat() -> Chat {
    let access = Arc::new(tokio::sync::RwLock::new(())).read_owned().await;
    let side = Arc::new(FixtureSide(SideChatAccount {
        runtime: 1,
        revision: 0,
        provider: "fixture".into(),
    }));
    Chat {
        native: Some(Fork {
            session: side,
            _access: access,
            cursor: Cursor {
                history: 1,
                through: Some(42),
                marks: Vec::new(),
            },
            initial_reference: format!("{REFERENCE_HEADER}\n[\"Assistant\",\"Seed\"]"),
            submitting: false,
        }),
        ..Chat::default()
    }
}

#[tokio::test(start_paused = true)]
async fn slow_answers_keep_the_same_fork_until_explicit_close() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::new(
        crate::home::Home::open(temp.path().join("arco"), temp.path().into()).unwrap(),
        Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    core.ledger_ready().await;
    let state = Timeline::new(super::super::new_summary(
        "codex",
        "parent",
        "Main".into(),
        None,
    ));
    let mut params = SideChatParams {
        id: SideChatId {
            thread_id: state.summary.id.clone(),
            chat_id: 1,
        },
        question: "slow".into(),
        follow: false,
        require_existing: false,
        inference: Default::default(),
    };
    core.sessions.insert(Arc::new(Thread::new(&core, state)));
    let mut slot = Slot::default();
    let mut first = slot.prepare(params.clone()).unwrap();
    *first.chat = fixture_chat().await;
    assert_eq!(first.run(&core).await.unwrap().answer, "slow");
    params.require_existing = true;
    params.question = "follow-up".into();
    let next = slot.prepare(params.clone()).unwrap();
    assert!(next.chat.native.is_some() && !next.chat.ended);
    assert_eq!(next.run(&core).await.unwrap().answer, "follow-up");

    let pending = slot.prepare(params.clone()).unwrap().run(&core);
    tokio::pin!(pending);
    tokio::select! {
        biased;
        _ = &mut pending => panic!("the slow answer finished early"),
        _ = tokio::time::sleep(std::time::Duration::from_secs(900)) => {}
    }
    slot.close(&params.id);
    assert!(pending.await.is_err());
    assert!(!core.sessions.has_active_work());
}

#[tokio::test]
async fn retryable_failure_preserves_a_fork_but_unconfirmed_turn_loss_ends_its_handle() {
    let mut chat = fixture_chat().await;
    let rejected = chat.finish_error(AgentError::new(ErrorCode::Busy, "before dispatch"));
    assert_eq!(rejected.code, ErrorCode::Busy);
    let fork = chat.native.as_mut().unwrap();
    assert_eq!(fork.cursor.through, Some(42));
    assert!(fork.initial_reference.contains("Seed"));
    fork.submitting = true;
    let lost = chat.finish_error(AgentError::new(
        ErrorCode::AgentUnavailable,
        "unconfirmed turn",
    ));
    assert_eq!(lost.code, ErrorCode::HistoryChanged);
    assert!(chat.ended && chat.native.is_none());
}

#[tokio::test]
async fn cancelled_native_side_charge_releases_budget_but_keeps_possible_usage() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::new(
        crate::home::Home::open(temp.path().join("arco"), temp.path().into()).unwrap(),
        Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap(),
    );
    // The ledger schema is initialized lazily on the first write.
    core.settle_side(0, None).await.unwrap();
    let db = rusqlite::Connection::open(core.home.root().join("conversations.sqlite3")).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('codex:side','codex:side');
             INSERT INTO member VALUES('codex:side','codex:side','codex');
             INSERT INTO operation(receipt,root,source,target,agent,model,fingerprint,phase,created,estimate,reserved)
             VALUES('side-test','codex:side','codex:side','codex:side','codex','fixture','h','possible',0,20,1024);",
    ).unwrap();
    let seq = db.last_insert_rowid();
    let charge = Charge {
        core: core.clone(),
        seq,
        target: WriteTarget {
            agent: "codex".into(),
            account: None,
            model: "fixture".into(),
            access: None,
        },
        trace: None,
        settled: false,
    };
    let (started, receipt) = tokio::sync::oneshot::channel();
    let pending = tokio::spawn(Charge::submit(Some(charge), Arc::default(), async move {
        arco_agent_api::writing_prompt(None);
        started.send(()).unwrap();
        std::future::pending::<Result<String>>().await
    }));
    receipt.await.unwrap();
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let (reserved, estimate, phase) = db
                .query_row(
                    "SELECT reserved,estimate,phase FROM operation WHERE seq=?",
                    [seq],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .unwrap();
            if reserved == 0 {
                assert_eq!(estimate, 20);
                assert_eq!(phase, "possible");
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
