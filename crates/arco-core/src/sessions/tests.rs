mod ordering;
mod projection;
mod relay;
mod replay;
mod retention;
mod side_chat;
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
        kind: ItemKind::UserMessage {
            content: vec![ContentBlock::Text { text: text.into() }],
        },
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
        changed_access: Default::default(),
        reservation: Default::default(),
        cancel_route: tokio::sync::watch::channel(0).0,
        state: Mutex::new(state),
        core: Weak::new(),
        index_writer: Mutex::new(live_index::Cache::default()),
        raw_generation: Arc::new(Mutex::new(0)),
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
    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info(self.id())
    }
    async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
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
