use super::*;
use arco_agent_api::{
    Agent, AgentOptions, EventSink, Session, SessionPage, StartRequest, Transcript, async_trait,
};
use arco_proto::rpc::ServerEvent;
use serde_json::Value;

#[tokio::test]
async fn paired_candidate_filters_requests_approvals_and_catalog_events() {
    let dir = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = crate::Core::new(
        home,
        crate::registry::Registry::new(Vec::<Arc<dyn Agent>>::new()).unwrap(),
    );
    let candidate = crate::sessions::new_summary("claude", "candidate", "Hidden".into(), None);
    core.home
        .change_state(|s| {
            s.provisional
                .insert("op".into(), ("claude".into(), Some(candidate.id.clone())));
        })
        .unwrap();
    assert!(rpc::restricted(
        &core,
        &serde_json::json!({"threadId":candidate.id,"requestId":"approval"})
    ));
    assert!(!rpc::restricted(
        &core,
        &serde_json::json!({"threadId":"claude:other"})
    ));
    let event = ServerEvent::ThreadsUpserted {
        threads: vec![candidate],
    };
    assert!(!rpc::paired_event(&core, &event));
    core.home.change_state(|s| s.provisional.clear()).unwrap();
    assert!(rpc::paired_event(&core, &event));
}
struct BlockedHistory {
    started: mpsc::UnboundedSender<String>,
    gate: tokio::sync::Semaphore,
    transcript: Transcript,
}

#[async_trait]
impl Agent for BlockedHistory {
    fn id(&self) -> &str {
        "blocked"
    }

    async fn info(&self) -> arco_proto::AgentInfo {
        let mut info = crate::registry::disabled_info(self.id());
        info.installed = true;
        info.auth.state = arco_proto::AuthState::Ok;
        info.capabilities.resume = true;
        info
    }

    async fn authenticate(&self, _: &str) -> Result<arco_proto::rpc::AuthenticateResult> {
        unreachable!()
    }

    async fn options(
        &self,
        _: Option<&Path>,
        _: &std::collections::BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        Ok(AgentOptions::default())
    }

    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(SessionPage::default())
    }

    async fn read(&self, native_id: &str, _: Option<&Path>) -> Result<Transcript> {
        self.started.send(native_id.into()).unwrap();
        let _permit = self.gate.acquire().await.map_err(internal)?;
        Ok(self.transcript.clone())
    }

    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn shutdown(&self) {}
}

struct BlockedUpdater {
    started: mpsc::UnboundedSender<()>,
    gate: Arc<tokio::sync::Semaphore>,
}

impl crate::updater::UpdateDriver for BlockedUpdater {
    fn check(&self) -> crate::updater::UpdateFuture<'_, arco_proto::rpc::UpdateCheckResult> {
        Box::pin(async move {
            let _ = self.started.send(());
            let _permit = self.gate.acquire().await.map_err(internal)?;
            Ok(arco_proto::rpc::UpdateCheckResult {
                current_version: "test".into(),
                latest_version: None,
                available: false,
                can_auto_install: false,
                release_url: None,
                notes: None,
                published_at: None,
            })
        })
    }

    fn install(
        &self,
        _publish: Arc<dyn Fn(ServerEvent) + Send + Sync>,
    ) -> crate::updater::UpdateFuture<'_, arco_proto::rpc::UpdateInstallResult> {
        Box::pin(async { Err(internal("The test never installs an update")) })
    }
}

fn fixture() -> (tempfile::TempDir, Arc<HttpState>, watch::Sender<bool>) {
    fixture_with_registry(crate::registry::Registry::default())
}

fn fixture_with_registry(
    registry: crate::registry::Registry,
) -> (tempfile::TempDir, Arc<HttpState>, watch::Sender<bool>) {
    let root = tempfile::tempdir().unwrap();
    let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let (stop, stopping) = watch::channel(false);
    let state = Arc::new(HttpState {
        core,
        auth: auth::Auth::new(),
        address: "127.0.0.1:47600".parse().unwrap(),
        web_dir: None,
        stopping,
        starts: rpc::StartReceipts::default(),
        lan_router: Mutex::new(None),
    });
    (root, state, stop)
}

async fn request(
    connection: &mut DesktopConnection,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    connection
        .send(json!({"id":id,"method":method,"params":params}).to_string())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let response = connection
                .recv()
                .await
                .expect("the connection remains open");
            let response = json_of(response);
            if response["id"] == id {
                return response;
            }
        }
    })
    .await
    .expect("the in-process RPC completes without a TCP connection")
}

/// What a WebSocket client would have parsed from the same frame.
fn json_of(frame: DesktopFrame) -> Value {
    serde_json::from_str(&frame.text().unwrap()).unwrap()
}

async fn hello(connection: &mut DesktopConnection) {
    let session = connection.session().to_owned();
    let response = request(
        connection,
        1,
        "app.hello",
        json!({"protocolVersion":1,"clientName":"desktop-test","session":session}),
    )
    .await;
    assert!(response.get("error").is_none());
    assert_eq!(response["result"]["remoteClient"], false);
}

fn history_transcript() -> Transcript {
    use arco_proto::{ItemKind, ToolCall, ToolContent, ToolKind, ToolStatus};
    let mut items: Vec<_> = (0..6)
        .map(|index| arco_agent_api::ItemDraft {
            id: format!("message-{index}"),
            ts: Some(index),
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: format!("message {index}"),
                streaming: false,
            },
        })
        .collect();
    items.push(arco_agent_api::ItemDraft {
        id: "shell".into(),
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: "shell".into(),
            kind: ToolKind::Execute,
            name: Some("Bash".into()),
            title: "ls".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content: vec![ToolContent::Terminal {
                command: Some("ls".into()),
                cwd: None,
                output: "x".repeat(9 * 1024),
                output_deferred: None,
                exit_code: Some(0),
            }],
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        }),
    });
    Transcript {
        items,
        ..Transcript::default()
    }
}

async fn desktop_reply(connection: &mut DesktopConnection, id: u64) -> DesktopReply {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let DesktopFrame::Reply(reply) = connection.recv().await.unwrap()
                && reply.id() == id
            {
                return reply;
            }
        }
    })
    .await
    .expect("the in-process history request completes")
}

#[path = "desktop_tests/connection.rs"]
mod connection;
#[path = "desktop_tests/history.rs"]
mod history;
