//! Earlier sessions that nobody has open, of agents whose records Arco reads as a whole.
use super::*;
use crate::{conversation::timeline::RETAINED, home::Home, registry::Registry};
use arco_agent_api::{
    Agent, AgentOptions, EventSink, ItemDraft, Session, SessionPage, SignIn, StartRequest,
    Transcript,
};
use arco_proto::{
    AgentInfo,
    conversation::{TimelinePage, TimelineRequest},
};
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const OLD: &str = "pi:old";
const CURRENT: &str = "codex:current";

/// An agent with a record of one session. Whoever starts it fails the test.
struct Keeper {
    account: &'static str,
    /// None once the record is gone.
    record: Mutex<Option<Vec<ItemDraft>>>,
    reads: AtomicUsize,
}

impl Keeper {
    fn new(account: &'static str, record: Vec<ItemDraft>) -> Arc<Self> {
        Arc::new(Self {
            account,
            record: Mutex::new(Some(record)),
            reads: AtomicUsize::new(0),
        })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[arco_agent_api::async_trait]
impl Agent for Keeper {
    fn id(&self) -> &str {
        "pi"
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info("pi");
        info.installed = true;
        info.auth.state = AuthState::Ok;
        info.auth.account = Some(self.account.into());
        info
    }
    async fn authenticate(&self, _: &str) -> Result<SignIn> {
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
        Ok(SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        unreachable!("this could start the agent")
    }
    async fn read_without_runtime(&self, _: &str) -> Result<Option<Transcript>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let record = self.record.lock().unwrap().clone();
        let items = record.ok_or_else(|| crate::not_found("The record is gone"))?;
        Ok(Some(Transcript {
            items,
            ..Transcript::default()
        }))
    }
    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

/// Turns of 12 KB each. The answer of the fourth is longer than an excerpt takes at all.
fn record(turns: usize) -> Vec<ItemDraft> {
    let draft = |id: String, turn: usize, kind| ItemDraft {
        id,
        ts: None,
        turn_id: Some(turn.to_string()),
        kind,
    };
    let turn = |turn: usize| {
        let long = if turn == 3 { 100_000 } else { 6_000 };
        let asked = format!("question {turn} {}", "q".repeat(6_000));
        let said = ItemKind::AgentMessage {
            text: format!("answer {turn} {}", "a".repeat(long)),
            streaming: false,
        };
        let asked = ItemKind::user(vec![ContentBlock::Text { text: asked }]);
        [
            draft(format!("u{turn}"), turn, asked),
            draft(format!("a{turn}"), turn, said),
        ]
    };
    (0..turns).flat_map(turn).collect()
}

fn said(record: &[ItemDraft]) -> Vec<(String, String)> {
    let row = |draft: &ItemDraft| match &draft.kind {
        ItemKind::UserMessage { content, .. } => match &content[0] {
            ContentBlock::Text { text } => ("User".to_owned(), text.clone()),
            other => panic!("{other:?}"),
        },
        ItemKind::AgentMessage { text, .. } => ("Assistant".to_owned(), text.clone()),
        other => panic!("{other:?}"),
    };
    record.iter().map(row).collect()
}

/// Arco after a restart. The conversation went on in Codex from the session `id`, whose account
/// was `account` then, and an excerpt of `items` was kept.
async fn restarted(
    agent: Arc<dyn Agent>,
    id: &'static str,
    account: Option<&str>,
    items: &[ItemDraft],
) -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
    let core = Core::new(home, Registry::new([agent]).unwrap());
    let mut old = snapshot();
    let (agent, native) = id.split_once(':').unwrap();
    old.thread = crate::sessions::new_summary(agent, native, "Earlier".into(), Some("work".into()));
    let numbered = items.iter().zip(1..).map(|(draft, ordinal)| Item {
        id: draft.id.clone(),
        ordinal,
        ts: draft.ts,
        turn_id: draft.turn_id.clone(),
        kind: draft.kind.clone(),
    });
    old.items = numbered.collect();
    core.store
        .index(&old.thread, None, &Default::default(), "Earlier")
        .unwrap();
    let scope = source_scope(&old.thread, account).unwrap();
    let excerpt = prepare_history(&old, account).unwrap();
    core.ledger(move |db| {
        db.execute(
            "INSERT INTO route(root,active,revision) VALUES(?1,?2,2)",
            params![id, CURRENT],
        )
        .unwrap();
        for thread in [id, CURRENT] {
            let agent = thread.split_once(':').unwrap().0;
            db.execute(
                "INSERT INTO member VALUES(?1,?2,?3)",
                params![thread, id, agent],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO segment(root,thread,first,last,model,created)
             VALUES(?1,?1,0,100000,'sample',1),(?1,?2,6,NULL,'gpt',2)",
            params![id, CURRENT],
        )
        .unwrap();
        db.execute(
            "INSERT INTO source_identity VALUES(?1,?2)",
            params![id, scope],
        )
        .unwrap();
        if let Some(excerpt) = excerpt {
            save_history(db, id, &excerpt)?;
        }
        Ok(())
    })
    .await
    .unwrap();
    core.remember_member(CURRENT.into()).await.unwrap();
    (dir, core)
}

fn request(after: Option<&TimelinePage>) -> TimelineRequest {
    TimelineRequest {
        thread_id: CURRENT.into(),
        revision: after.map(|page| page.revision),
        segment: after.and_then(|page| page.next),
        before: after.and_then(|page| page.page.before),
        bounds_only: None,
    }
}

/// All pages, the oldest first. Arco lets go of the session between two of them.
async fn pages(core: &Arc<Core>, id: &str) -> Vec<Vec<(String, String)>> {
    let mut pages = Vec::new();
    let mut last: Option<TimelinePage> = None;
    while last.as_ref().is_none_or(|page| page.next.is_some()) {
        assert!(pages.len() < 50, "the reading never ends");
        let page = core.timeline_page(request(last.as_ref())).await;
        let page = page.unwrap().unwrap();
        core.sessions.forget(id);
        let rows = page.page.rows.iter();
        pages.insert(
            0,
            rows.map(|row| (row.role.clone(), row.text.clone()))
                .collect(),
        );
        last = Some(page);
    }
    pages
}

#[tokio::test]
async fn a_closed_session_shows_every_message_of_its_record() {
    let record = record(60);
    let keeper = Keeper::new("Work", record.clone());
    let (_dir, core) = restarted(keeper.clone(), OLD, Some("Work"), &record).await;
    let read = pages(&core, OLD).await;
    assert!(read.len() > 1);
    let (read, expected) = (read.concat(), said(&record));
    assert_eq!(read.len(), expected.len());
    for (read, expected) in read.iter().zip(&expected) {
        assert!(read == expected, "{:.40} is not {:.40}", read.1, expected.1);
    }
    // While Arco has the session, another page does not read the record again.
    let reads = keeper.reads();
    let first = core.timeline_page(request(None)).await.unwrap();
    core.timeline_page(request(first.as_ref())).await.unwrap();
    assert_eq!(keeper.reads(), reads + 1);
}

#[tokio::test]
async fn an_excerpt_says_what_it_is_when_the_record_is_gone() {
    let record = record(60);
    let keeper = Keeper::new("Work", record.clone());
    *keeper.record.lock().unwrap() = None;
    let (_dir, core) = restarted(keeper.clone(), OLD, Some("Work"), &record).await;
    let read = pages(&core, OLD).await;
    assert!(keeper.reads() > 0);
    let notes = |rows: &[(String, String)]| rows.iter().filter(|row| row.1 == RETAINED).count();
    assert_eq!(notes(read.last().unwrap()), 1, "the reader sees it first");
    let read = read.concat();
    assert_eq!(notes(&read), 1);
    assert!(read.iter().any(|row| row.1.starts_with("question 59 ")));
    assert!(!read.iter().any(|row| row.1.starts_with("answer 3 ")));
}

#[tokio::test]
async fn the_record_of_another_account_is_not_read() {
    let record = record(3);
    let keeper = Keeper::new("Private", record.clone());
    let (_dir, core) = restarted(keeper.clone(), OLD, Some("Work"), &record).await;
    assert!(pages(&core, OLD).await.concat().is_empty());
    assert_eq!(keeper.reads(), 0);
}

#[tokio::test]
async fn the_range_alone_costs_no_read_and_is_that_of_the_page() {
    let record = record(60);
    let keeper = Keeper::new("Work", record.clone());
    let (_dir, core) = restarted(keeper.clone(), OLD, Some("Work"), &record).await;
    let ask = async |bounds_only| {
        let request = TimelineRequest {
            bounds_only,
            ..request(None)
        };
        core.timeline_page(request).await.unwrap().unwrap()
    };
    let bounds = ask(Some(true)).await;
    assert_eq!(keeper.reads(), 0);
    assert!(bounds.page.rows.is_empty());
    assert_eq!((bounds.page.before, bounds.next), (None, None));
    for choice in [None, Some(false)] {
        let page = ask(choice).await;
        assert!(!page.page.rows.is_empty());
        let place = |page: &TimelinePage| {
            let segment = (page.page.thread_id.clone(), page.page.segment);
            let range = (page.first, page.start, page.end);
            (page.root.clone(), page.revision, segment, range)
        };
        assert_eq!(place(&bounds), place(&page));
        assert_eq!(bounds.model, page.model);
    }
}

/// The version counts up before the agent takes the messages away.
#[tokio::test]
async fn a_new_version_never_comes_with_the_history_before_a_rollback() {
    let whole = record(4);
    let keeper = Keeper::new("Work", whole.clone());
    let (_dir, core) = restarted(keeper.clone(), OLD, Some("Work"), &whole).await;
    let before = core.timeline_page(request(None)).await.unwrap().unwrap();
    let edit = core.begin_history_edit().await;
    core.invalidate_coverage(CURRENT.into()).await.unwrap();
    let asked = tokio::spawn({
        let core = core.clone();
        async move { core.timeline_page(request(None)).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!asked.is_finished());
    *keeper.record.lock().unwrap() = Some(whole[..2].to_vec());
    core.sessions.forget(OLD);
    drop(edit);
    let after = asked.await.unwrap().unwrap().unwrap();
    assert!(after.revision > before.revision);
    assert_eq!((before.start, before.end), (after.start, after.end));
    assert_eq!((before.page.rows.len(), after.page.rows.len()), (8, 2));
}

#[cfg(feature = "claude")]
#[tokio::test]
async fn a_closed_claude_session_is_read_from_its_file() {
    use serde_json::json;
    const NATIVE: &str = "01a07c95-7d45-7983-a759-ad414c92947e";
    const ID: &str = "claude:01a07c95-7d45-7983-a759-ad414c92947e";
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let (mut lines, mut expected) = (String::new(), Vec::new());
    for turn in 0..90 {
        let asked = format!("question {turn}");
        let answer = format!("answer {turn} {}", "a".repeat(6_000));
        let user = json!({"type":"user","uuid":format!("u{turn}"),"message":{"content":asked}});
        let assistant = json!({"type":"assistant","uuid":format!("a{turn}"),
            "timestamp":"2026-10-03T09:15:21Z","message":{"id":format!("m{turn}"),
                "content":[{"type":"text","text":answer}]}});
        lines.push_str(&format!("{user}\n{assistant}\n"));
        expected.extend([("User".to_owned(), asked), ("Assistant".to_owned(), answer)]);
    }
    std::fs::write(project.join(format!("{NATIVE}.jsonl")), lines).unwrap();
    let agent = arco_agent_claude::ClaudeAgent::from_spec(None, root.path());
    let (_dir, core) = restarted(Arc::new(agent), ID, None, &[]).await;
    let read = pages(&core, ID).await;
    assert!(read.len() > 1);
    assert!(read.concat() == expected, "a message is missing or changed");
}
