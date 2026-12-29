mod child_manage;
mod child_tools;
mod follow;
#[cfg(feature = "acp")]
mod magpie;
mod native_children;
mod ordering;
mod projection;
mod relay;
mod replay;
mod retention;
mod settings;
mod side_chat;
mod stopped_queue;
mod switches;
mod takeover;

use super::*;

#[test]
fn live_unstamped_tool_keeps_its_start_across_updates_but_replay_does_not_guess() {
    let mut state = Timeline::new(new_summary("custom", "parent", "Parent".into(), None));
    let draft = || ItemDraft {
        id: "tool:launch".into(),
        turn_id: Some("t".into()),
        ts: None,
        kind: ItemKind::ToolCall(
            serde_json::from_value(serde_json::json!({
                "callId":"launch", "kind":"execute", "title":"pwsh -File run.ps1",
                "status":"in_progress", "content":[], "locations":[], "childThreadIds":[]
            }))
            .unwrap(),
        ),
    };
    state.load_items(vec![draft()]);
    assert_eq!(state.items[0].ts, None);
    let mut state = Timeline::new(new_summary("custom", "live", "Parent".into(), None));
    state.session = Some(Arc::new(QuietSession));
    state.item(draft());
    assert!(state.items[0].ts.is_some());
    Arc::make_mut(&mut state.items)[0].ts = Some(123);
    state.item(draft());
    assert_eq!(state.items[0].ts, Some(123));
    let mut pending = draft();
    let ItemKind::ToolCall(call) = &mut pending.kind else {
        unreachable!()
    };
    call.status = ToolStatus::Pending;
    state.item(pending);
    assert_eq!(state.items[0].ts, None);
    state.item(draft());
    assert!(state.items[0].ts.unwrap() > 123);
    let mut named = draft();
    let ItemKind::ToolCall(call) = &mut named.kind else {
        unreachable!()
    };
    call.child_thread_ids.push("team.agent:run.1".into());
    state.item(named);
    assert!(state.native_children.contains_key("launch"));
    state.item(draft());
    assert!(!state.native_children.contains_key("launch"));
    state
        .children
        .insert("launch".into(), vec!["codex:inferred".into()]);
    state.item(draft());
    state
        .settle_tool("launch", ToolStatus::Completed, Some(0))
        .unwrap();
    assert!(!state.native_children.contains_key("launch"));
}

fn user(id: &str, turn_id: Option<&str>, text: &str) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: turn_id.map(Into::into),
        kind: ItemKind::user(vec![ContentBlock::Text { text: text.into() }]),
    }
}

fn user_count(state: &Timeline) -> usize {
    state
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
        .count()
}

fn assistant(id: &str, turn_id: Option<&str>, text: &str) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: turn_id.map(Into::into),
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        },
    }
}

struct QuietSession;

#[arco_agent_api::async_trait]
impl Session for QuietSession {
    fn native_id(&self) -> &str {
        "live"
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        Ok(Vec::new())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        Ok(())
    }
    async fn detach(&self) {}
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::new(arco_agent_api::WireLog::default())
    }
}

/// A thread whose only item is an agent message of `text_bytes` bytes, last used at `used`.
fn dormant(id: &str, text_bytes: usize, used: Instant) -> Arc<Thread> {
    let mut state = Timeline::new(new_summary("codex", id, id.into(), None));
    state.load_items(vec![assistant("message", None, &"x".repeat(text_bytes))]);
    state.last_access = used;
    state.last_activity = used;
    Arc::new(Thread {
        operations: AsyncMutex::new(()),
        route_gate: Default::default(),
        reservation: Default::default(),
        cancel_route: tokio::sync::watch::channel(0).0,
        state: Mutex::new(state),
        core: Weak::new(),
        index_writer: Mutex::new(live_index::Cache::default()),
        raw_save: Default::default(),
    })
}

fn keyed(threads: Vec<Arc<Thread>>) -> HashMap<String, Arc<Thread>> {
    threads
        .into_iter()
        .map(|thread| {
            let id = thread.state.lock().unwrap().summary.id.clone();
            (id, thread)
        })
        .collect()
}

fn sorted_ids(threads: &HashMap<String, Arc<Thread>>) -> Vec<&str> {
    let mut ids: Vec<_> = threads.keys().map(String::as_str).collect();
    ids.sort_unstable();
    ids
}

struct RefusingSession;

#[arco_agent_api::async_trait]
impl Session for RefusingSession {
    fn native_id(&self) -> &str {
        "queued"
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        Err(AgentError::new(
            ErrorCode::AgentUnavailable,
            "agent stdin is closed",
        ))
    }
    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        Ok(Vec::new())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        Ok(())
    }
    async fn detach(&self) {}
    fn wire_log(&self) -> Arc<arco_agent_api::WireLog> {
        Arc::new(arco_agent_api::WireLog::default())
    }
}

struct QueueAgent;

#[arco_agent_api::async_trait]
impl arco_agent_api::Agent for QueueAgent {
    fn id(&self) -> &str {
        "queue-fixture"
    }
    fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
        arco_proto::HistoryEditCapabilities {
            rollback_conversation: true,
            ..Default::default()
        }
    }
    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info(self.id())
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<arco_agent_api::AgentOptions> {
        unreachable!()
    }
    async fn list(&self, _: Option<String>) -> Result<arco_agent_api::SessionPage> {
        Ok(arco_agent_api::SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript::default())
    }
    async fn start(
        &self,
        _: StartRequest,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn attach(
        &self,
        _: &str,
        _: Option<&Path>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: arco_agent_api::EventSink,
    ) -> Result<Arc<dyn Session>> {
        Ok(Arc::new(QuietSession))
    }
    async fn shutdown(&self) {}
}

#[tokio::test]
async fn child_activity_tracks_exact_parent_without_attaching_or_replaying_a_turn() {
    use crate::{home::Home, registry::Registry};
    let root = tempfile::tempdir().unwrap();
    let core = Core::new(
        Home::open(root.path().join("arco"), root.path().into()).unwrap(),
        Registry::default(),
    );
    let owner = dormant("owner", 0, Instant::now());
    owner.state.lock().unwrap().session = Some(Arc::new(QuietSession));
    core.sessions.insert(owner.clone());
    let mut summary = new_summary("codex", "child", "Worker".into(), None);
    summary.parent = Some(ThreadParent {
        thread_id: "codex:owner".into(),
        confidence: LinkConfidence::Exact,
        delegated: false,
        call_id: None,
    });
    let apply = |update| {
        owner
            .state
            .lock()
            .unwrap()
            .observe_child("child".into(), update)
    };
    assert!(
        apply(arco_agent_api::ChildThreadState {
            status: Some(ThreadStatus::Running),
            model: Some("chosen".into()),
            effort: Some(Some("persistent".into())),
            ..Default::default()
        })
        .is_some()
    );
    assert_eq!(
        core.overlay_with_live(summary.clone()).status,
        ThreadStatus::Running
    );
    let child = core
        .sessions
        .insert(Arc::new(Thread::new(&core, Timeline::new(summary.clone()))));
    let mut events = core.events.subscribe();
    for (title, pin) in [(Some("My worker".to_owned()), None), (None, Some(true))] {
        let reply = core
            .update_thread(ThreadUpdateParams {
                thread_id: summary.id.clone(),
                title,
                pinned: pin,
                archived: None,
            })
            .unwrap();
        assert_eq!(reply.status, ThreadStatus::Running);
        assert_eq!(reply.model.as_deref(), Some("chosen"));
        assert_eq!(reply.title, "My worker");
        let mut count = 0;
        while let Ok(event) = events.try_recv() {
            match event.as_ref() {
                ServerEvent::Thread {
                    event: ThreadEvent::Summary { thread },
                    ..
                } => {
                    assert_eq!(thread, &reply);
                    count += 1;
                }
                ServerEvent::ThreadsUpserted { threads } => {
                    assert_eq!(threads.as_slice(), std::slice::from_ref(&reply));
                    count += 1;
                }
                _ => {}
            }
        }
        assert_eq!(count, 2);
    }
    child.state.lock().unwrap().paged_history = true;
    child.refresh_history(summary.clone(), Transcript::default());
    assert!(
        matches!(events.try_recv().unwrap().as_ref(),ServerEvent::Thread{event:ThreadEvent::Summary{thread},..}
        if thread.status==ThreadStatus::Running && thread.model.as_deref()==Some("chosen") && thread.title=="My worker" && thread.pinned)
    );
    let mut options = vec![];
    core.inspect_child(&summary)
        .await
        .unwrap()
        .apply_options(&mut options);
    assert_eq!(options[0].current_value, "chosen");
    assert_eq!(options[1].current_value, "persistent");
    assert!(!core.overlay_with_live(summary.clone()).resumable);
    let change = apply(arco_agent_api::ChildThreadState {
        input: Some(arco_agent_api::ChildInput::Direct),
        ..Default::default()
    })
    .unwrap();
    assert!(
        !change.settings_changed,
        "changing input eligibility must not replace the option catalogue"
    );
    assert!(core.overlay_with_live(summary.clone()).resumable);
    assert!(
        core.read_child_activity(&summary, true).await.is_none(),
        "a previous grant cannot authorize a write when the runtime does not answer"
    );
    apply(arco_agent_api::ChildThreadState {
        model: Some("next".into()),
        effort: Some(None),
        ..Default::default()
    });
    core.inspect_child(&summary)
        .await
        .unwrap()
        .apply_options(&mut options);
    assert_eq!(options[0].current_value, "next");
    assert!(options[1].current_value.is_empty());
    assert!(options[1].choices.iter().any(|c| c.value == "persistent"));
    assert!(!core.overlay_with_live(summary.clone()).live);
    apply(arco_agent_api::ChildThreadState {
        status: Some(ThreadStatus::Idle),
        ..Default::default()
    });
    assert_eq!(
        core.overlay_with_live(summary.clone()).status,
        ThreadStatus::Idle
    );
    summary.parent.as_mut().unwrap().delegated = true;
    assert!(core.child_activity(&summary).is_none());
    summary.parent.as_mut().unwrap().delegated = false;
    owner.state.lock().unwrap().generation += 1;
    assert!(core.child_activity(&summary).is_none());
}
