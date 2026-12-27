#[cfg(feature = "codex")]
mod codex;
mod fingerprints;
mod paging;
#[cfg(feature = "pi")]
mod pi;
mod projections;
mod queue;
#[cfg(all(feature = "claude", feature = "pi"))]
mod scanned;
mod stores;
mod usage;
mod watch;

use super::batch_size::ITEM_BYTES;
use arco_proto::{ItemKind, ToolContent};
use std::{collections::BTreeMap, sync::Mutex};

use arco_agent_api::{
    AgentError, AgentOptions, EventSink, Session, SessionEvent, SessionPage, StartRequest, WireLog,
    async_trait,
};
use arco_proto::{
    AgentInfo, AuthState, ConfigOption, ContentBlock, RateLimit, RequestResolution, ThreadSource,
    ThreadStatus, ThreadUsage,
    rpc::{AgentOptionsParams, SearchParams, ThreadStartParams, ThreadsListParams},
};
use serde_json::json;

use super::*;
use crate::home::Home;

struct InventoryAgent {
    id: &'static str,
    auth: Mutex<Option<AuthState>>,
    listing: Mutex<Result<SessionPage>>,
    initial_usage: Option<ThreadUsage>,
}

#[async_trait]
impl Agent for InventoryAgent {
    fn id(&self) -> &str {
        self.id
    }

    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id);
        info.installed = true;
        info.auth.state = self.process_auth().unwrap_or(AuthState::Ok);
        info
    }

    fn process_auth(&self) -> Option<AuthState> {
        *self.auth.lock().unwrap()
    }

    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }

    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        unreachable!()
    }

    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        self.listing.lock().unwrap().clone()
    }

    async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
        Ok((self.id == "antigravity").then(SessionPage::default))
    }

    async fn delete_conversation(&self, native_id: &str) -> Result<()> {
        let mut listing = self.listing.lock().unwrap();
        let page = listing.as_mut().map_err(|error| error.clone())?;
        page.sessions.retain(|record| record.native_id != native_id);
        Ok(())
    }

    fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
        arco_proto::HistoryEditCapabilities {
            delete_conversation: (self.id == "codex").then_some(true),
            ..Default::default()
        }
    }

    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        if self.id == "deepseek" {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "ACP agent does not support history replay",
            ));
        }
        Ok(Transcript::default())
    }

    async fn start(&self, _: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        if let Some(usage) = &self.initial_usage {
            sink.send(SessionEvent::Usage(usage.clone())).unwrap();
        }
        Ok(Arc::new(LiveSession("in-memory".into(), sink)))
    }

    async fn attach(
        &self,
        native_id: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        assert_eq!(self.id, "deepseek");
        Ok(Arc::new(LiveSession(native_id.into(), sink)))
    }

    async fn shutdown(&self) {
        *self.auth.lock().unwrap() = None;
    }
}

struct LiveSession(String, EventSink);

#[async_trait]
impl Session for LiveSession {
    fn native_id(&self) -> &str {
        &self.0
    }

    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        self.1
            .send(SessionEvent::Status(ThreadStatus::Idle))
            .unwrap();
        Ok(())
    }

    async fn interrupt(&self) -> Result<()> {
        unreachable!()
    }

    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        unreachable!()
    }

    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }

    async fn detach(&self) {}

    fn wire_log(&self) -> Arc<WireLog> {
        Arc::new(WireLog::new(1024))
    }
}

pub(super) fn record(id: &str) -> SessionRecord {
    SessionRecord {
        native_id: id.into(),
        title: id.into(),
        preview: None,
        cwd: None,
        created_at: None,
        updated_at: 1,
        source: ThreadSource::Cli,
        origin: None,
        model: None,
        resumable: true,
        parent_native_id: None,
        internal: false,
    }
}

fn input() -> WatchInput {
    WatchInput {
        disk_store: false,
        installed: true,
        fully_watched: true,
        requested: false,
        explicit: false,
        runtime_running: false,
        visible: false,
        returned_at: None,
        has_open: false,
    }
}

struct CountingAgent {
    id: &'static str,
    listing: Mutex<Vec<SessionRecord>>,
    listed: std::sync::atomic::AtomicUsize,
    reads: std::sync::atomic::AtomicUsize,
    read_error: std::sync::atomic::AtomicBool,
}

impl CountingAgent {
    fn new(id: &'static str, records: Vec<SessionRecord>) -> Arc<Self> {
        Arc::new(Self {
            id,
            listing: Mutex::new(records),
            listed: Default::default(),
            reads: Default::default(),
            read_error: Default::default(),
        })
    }

    #[cfg(feature = "antigravity-store")]
    fn listed(&self) -> usize {
        self.listed.load(Ordering::SeqCst)
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Agent for CountingAgent {
    fn id(&self) -> &str {
        self.id
    }

    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id);
        info.installed = true;
        info
    }

    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }

    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        unreachable!()
    }

    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        self.listed.fetch_add(1, Ordering::SeqCst);
        Ok(SessionPage {
            sessions: self.listing.lock().unwrap().clone(),
            ..SessionPage::default()
        })
    }

    async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
        Ok((self.id == "antigravity").then(|| SessionPage {
            sessions: self.listing.lock().unwrap().clone(),
            ..SessionPage::default()
        }))
    }

    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.read_error.load(Ordering::SeqCst) {
            return Err(internal("Controlled history read failure"));
        }
        Ok(Transcript::default())
    }

    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn shutdown(&self) {}
}

/// Reads transcripts from disk only, sized per thread, and can hold one read.
struct OfflineAgent {
    rollback: bool,
    /// Item count and extra text bytes per item of each thread's transcript.
    bodies: HashMap<String, (usize, usize)>,
    reads: Mutex<Vec<String>>,
    /// Once set, the number of indexed threads is noted as each read starts.
    index: std::sync::OnceLock<Arc<crate::storage::Index>>,
    indexed_at_read: Mutex<Vec<usize>>,
    started: mpsc::UnboundedSender<String>,
    held: Mutex<Option<(String, tokio::sync::oneshot::Receiver<()>)>>,
}

impl OfflineAgent {
    fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }

    fn indexed_at_read(&self) -> Vec<usize> {
        self.indexed_at_read.lock().unwrap().clone()
    }
}

#[async_trait]
impl Agent for OfflineAgent {
    fn id(&self) -> &str {
        "kiro"
    }

    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info("kiro");
        info.installed = true;
        info
    }

    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }

    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        unreachable!()
    }

    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        unreachable!()
    }

    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        unreachable!()
    }

    async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
        self.reads.lock().unwrap().push(native_id.into());
        if let Some(index) = self.index.get() {
            let marks = index.marks("kiro").unwrap();
            let indexed = marks.iter().filter(|(_, _, done)| done.is_some()).count();
            self.indexed_at_read.lock().unwrap().push(indexed);
        }
        let _ = self.started.send(native_id.into());
        let held = {
            let mut held = self.held.lock().unwrap();
            if held.as_ref().is_some_and(|(id, _)| id == native_id) {
                held.take()
            } else {
                None
            }
        };
        if let Some((_, release)) = held {
            let _ = release.await;
        }
        let (count, extra) = self.bodies[native_id];
        let items = (0..count)
            .map(|index| arco_agent_api::ItemDraft {
                id: format!("{native_id}:{index}"),
                ts: None,
                turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: format!("offline body {native_id}{}", "x".repeat(extra)),
                    streaming: false,
                },
            })
            .collect();
        Ok(Some(Transcript {
            items,
            ..Transcript::default()
        }))
    }

    fn history_edit_capabilities(&self) -> arco_proto::HistoryEditCapabilities {
        arco_proto::HistoryEditCapabilities {
            rollback_conversation: self.rollback,
            ..Default::default()
        }
    }

    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn shutdown(&self) {}
}

type OfflineDrain = (
    tempfile::TempDir,
    Arc<Core>,
    Arc<OfflineAgent>,
    mpsc::UnboundedReceiver<String>,
    Synced,
);

/// Three listed threads with a full batch of items each, queued so that "first" is indexed
/// first, then "second" and "third".
fn offline_drain(rollback: bool) -> OfflineDrain {
    let threads = ["first", "second", "third"].map(|id| (id.to_owned(), (BATCH_ITEMS, 0)));
    offline_queue(rollback, threads.to_vec())
}

/// Listed threads with their item count and extra text bytes per item, indexed in order.
fn offline_queue(rollback: bool, threads: Vec<(String, (usize, usize))>) -> OfflineDrain {
    let root = tempfile::tempdir().unwrap();
    let (started, reads) = mpsc::unbounded_channel();
    let agent = Arc::new(OfflineAgent {
        rollback,
        bodies: threads.iter().cloned().collect(),
        reads: Mutex::default(),
        index: std::sync::OnceLock::new(),
        indexed_at_read: Mutex::default(),
        started,
        held: Mutex::default(),
    });
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(
        home,
        Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
    );
    let mut queue = Vec::new();
    for (id, _) in threads.iter().rev() {
        let thread = summary("kiro", record(id));
        core.store
            .mark(&thread, None, "listed", &thread.title)
            .unwrap();
        queue.push((thread, "listed".to_owned()));
    }
    let synced = Synced {
        total: queue.len(),
        queue,
        ..Synced::default()
    };
    (root, core, agent, reads, synced)
}

fn indexed_mark(marks: &[Mark], native: &str) -> Option<String> {
    marks
        .iter()
        .find(|(id, _, _)| id.strip_prefix("kiro:") == Some(native))
        .and_then(|(_, _, indexed)| indexed.clone())
}

/// Drains `threads` in order and returns how many were indexed as each read started.
async fn indexed_at_each_read(threads: Vec<(String, (usize, usize))>) -> Vec<usize> {
    let count = threads.len();
    let (_root, core, agent, _reads, mut synced) = offline_queue(false, threads);
    assert!(agent.index.set(core.store.clone()).is_ok());
    let registry = core.registry();
    let erased: Arc<dyn Agent> = agent.clone();
    core.drain(&registry, &erased, &mut synced, None)
        .await
        .unwrap();
    assert_eq!((synced.indexed, synced.scanned), (count, count));
    assert_eq!(agent.reads().len(), count, "every transcript is read once");
    agent.indexed_at_read()
}
