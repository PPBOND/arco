use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Session, SessionPage, StartRequest, async_trait,
};
use arco_proto::{
    AgentInfo, ContentBlock, ItemKind, ThreadEvent, ToolCall, ToolContent, ToolKind, ToolStatus,
    rpc::{ErrorCode, ServerEvent, ThreadFindParams, ThreadItemsParams},
};
use tokio::sync::Semaphore;

use super::*;
use crate::{home::Home, registry::Registry, service::summary};

const ID: &str = "goose:one";

/// An agent whose conversations only its own process can give, one permit for each.
struct ReplayAgent {
    history: Mutex<Result<Vec<ItemDraft>>>,
    permits: Semaphore,
}

impl ReplayAgent {
    fn new(items: Vec<ItemDraft>) -> Arc<Self> {
        Arc::new(Self {
            history: Mutex::new(Ok(items)),
            permits: Semaphore::new(0),
        })
    }
}

#[async_trait]
impl Agent for ReplayAgent {
    fn id(&self) -> &str {
        "goose"
    }

    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info("goose")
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
        self.permits.acquire().await.unwrap().forget();
        Ok(Transcript {
            items: self.history.lock().unwrap().clone()?,
            replayed: true,
            ..Transcript::default()
        })
    }

    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }

    async fn shutdown(&self) {}
}

fn message(id: &str, text: &str) -> ItemDraft {
    let kind = if id.starts_with('u') {
        ItemKind::UserMessage {
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    } else {
        ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        }
    };
    ItemDraft {
        id: id.into(),
        ts: Some(7),
        turn_id: Some("replay:u1".into()),
        kind,
    }
}

fn talk() -> Vec<ItemDraft> {
    vec![message("u1", "question"), message("a1", "answer")]
}

struct Place(tempfile::TempDir);

impl Place {
    /// Arco as it starts with an indexed conversation of `agent`.
    fn start(&self, agent: &Arc<ReplayAgent>) -> Arc<Core> {
        let root = self.0.path();
        let core = Core::new(
            Home::open(root.join(".arco"), root.into()).unwrap(),
            Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap(),
        );
        let thread = summary("goose", crate::history::tests::record("one"));
        core.store.mark(&thread, None, "listed", "one").unwrap();
        core
    }

    /// Reads the conversation from the agent once, so that a copy exists, and starts Arco again.
    async fn restart_with_copy(&self, agent: &Arc<ReplayAgent>) -> Arc<Core> {
        let core = self.start(agent);
        agent.permits.add_permits(1);
        assert_eq!(texts(&core).await, ["question", "answer"]);
        until(|| core.store.kept_history(ID).unwrap().is_some()).await;
        drop(core);
        self.start(agent)
    }
}

async fn until(done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the background work ends");
}

async fn texts(core: &Arc<Core>) -> Vec<String> {
    let opened = tokio::time::timeout(Duration::from_secs(10), core.open_thread(ID, None))
        .await
        .expect("opening does not wait for the agent")
        .unwrap();
    opened
        .items
        .iter()
        .filter_map(|item| crate::transcript::message_text(&item.kind))
        .map(|text| text.into_owned())
        .collect()
}

async fn settled(core: &Arc<Core>) {
    core.thread(ID).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_opens_from_its_copy_and_then_gains_what_was_added() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    let core = place.restart_with_copy(&agent).await;
    let mut events = core.events.subscribe();

    // The agent has not answered, yet the conversation can be read, paged and searched.
    assert_eq!(texts(&core).await, ["question", "answer"]);
    let page = core
        .thread_page(ThreadItemsParams {
            thread_id: ID.into(),
            before: 2,
            limit: None,
            snapshot_seq: Some(0),
            defer_terminal_output: None,
            defer_images: None,
        })
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let found = core
        .find_in_thread(ThreadFindParams {
            thread_id: ID.into(),
            query: "answer".into(),
        })
        .await
        .unwrap();
    assert_eq!(found.matches.len(), 1);

    let longer = [talk(), vec![message("a2", "and more")]].concat();
    *agent.history.lock().unwrap() = Ok(longer);
    agent.permits.add_permits(1);
    settled(&core).await;
    let mut added = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::Thread { seq, event, .. } = event.as_ref() {
            let ThreadEvent::ItemAdded { item } = event else {
                panic!("{event:?}");
            };
            added.push((*seq, item.id.clone()));
        }
    }
    assert_eq!(added, [(1, "a2".to_owned())]);
    assert_eq!(texts(&core).await, ["question", "answer", "and more"]);

    // The copy follows, so the next start shows the newer history.
    until(|| {
        let (_, copy) = core.kept_history(ID).unwrap().unwrap();
        copy.items.len() == 3
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_conversation_is_confirmed_without_telling_anyone() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    let core = place.restart_with_copy(&agent).await;
    assert_eq!(texts(&core).await, ["question", "answer"]);
    agent.permits.add_permits(1);
    settled(&core).await;
    let opened = core.open_thread(ID, None).await.unwrap();
    assert_eq!((opened.seq, opened.items.len()), (0, 2));
    // Confirmed once; opening it again does not ask the agent.
    assert_eq!(agent.permits.available_permits(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rewritten_conversation_replaces_its_copy() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    let core = place.restart_with_copy(&agent).await;
    assert_eq!(texts(&core).await, ["question", "answer"]);
    *agent.history.lock().unwrap() = Ok(vec![message("u9", "other question")]);
    agent.permits.add_permits(1);
    settled(&core).await;
    let opened = core.open_thread(ID, None).await.unwrap();
    assert!(opened.seq > 1, "clients notice the gap and reopen");
    assert_eq!(texts(&core).await, ["other question"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_copy_stays_readable_when_the_agent_fails_but_nothing_acts_on_it() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    let core = place.restart_with_copy(&agent).await;
    *agent.history.lock().unwrap() = Err(AgentError::new(
        ErrorCode::AgentUnavailable,
        "not installed",
    ));
    agent.permits.add_permits(8);
    assert_eq!(texts(&core).await, ["question", "answer"]);
    let error = core.thread(ID).await.err().unwrap();
    assert_eq!(error.code, ErrorCode::AgentUnavailable);
    assert_eq!(texts(&core).await, ["question", "answer"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_with_files_of_its_own_needs_no_copy() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    drop(place.restart_with_copy(&agent).await);
    let root = place.0.path();
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>])
        .unwrap()
        .watch_history("goose", vec![root.join("sessions")]);
    let core = Core::new(
        Home::open(root.join(".arco"), root.into()).unwrap(),
        registry,
    );
    assert!(core.store.kept_history(ID).unwrap().is_some());
    assert!(core.kept_history(ID).unwrap().is_none());
    core.forget_copies().await;
    assert_eq!(core.store.kept_history(ID).unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_conversation_leaves_no_copy() {
    let place = Place(tempfile::tempdir().unwrap());
    let agent = ReplayAgent::new(talk());
    let core = place.restart_with_copy(&agent).await;
    core.store.remove(vec![ID.into()]).unwrap();
    assert_eq!(core.store.kept_history(ID).unwrap(), None);
    // A replay that was still being packed must not bring it back.
    core.store.keep_history(ID, b"late").unwrap();
    assert_eq!(core.store.kept_history(ID).unwrap(), None);
}

#[test]
fn a_copy_gives_back_every_kind_of_item() {
    let mut items = talk();
    items.push(ItemDraft {
        id: "t1".into(),
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: "t1".into(),
            kind: ToolKind::Execute,
            name: Some("Bash".into()),
            title: "Run".into(),
            status: ToolStatus::Failed,
            input: Some(serde_json::json!({ "command": "ls", "at": 1.5 })),
            output: None,
            content: vec![
                ToolContent::Terminal {
                    command: Some("ls".into()),
                    cwd: None,
                    output: "\u{1b}[1mé\n".into(),
                    output_deferred: None,
                    exit_code: Some(2),
                },
                ToolContent::Image {
                    mime_type: "image/png".into(),
                    data: "AAAA".into(),
                },
            ],
            locations: Vec::new(),
            child_thread_ids: vec!["codex:child".into()],
        }),
    });
    let transcript = Transcript {
        items,
        ..Transcript::default()
    };
    let copy = unpack(&pack(&transcript).unwrap()).unwrap();
    assert_eq!(copy.items, transcript.items);
    assert_eq!(copy.usage, transcript.usage);
    assert!(unpack(b"not a copy").is_none());
}
