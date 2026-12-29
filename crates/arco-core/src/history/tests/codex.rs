use super::*;
use rusqlite::{Connection, params};

const ID: &str = "01a20000-0000-7000-8000-000000000001";
/// The file that Codex went on in after the user had gone back.
const LATER: &str = "01a20000-0000-7000-8000-0000000000b1";

/// A Codex folder whose table is as far as its files.
struct Folder {
    path: std::path::PathBuf,
    state: Connection,
    store: Connection,
}

impl Folder {
    fn new(root: &Path) -> Self {
        let path = root.join("codex");
        fs::create_dir_all(path.join("sessions")).unwrap();
        let state = Connection::open(path.join("state_5.sqlite")).unwrap();
        state
            .execute_batch(
                "CREATE TABLE threads(id TEXT PRIMARY KEY, rollout_path TEXT, source TEXT,
                    title TEXT, updated_at_ms INTEGER);",
            )
            .unwrap();
        let store = Connection::open(path.join("thread_history_1.sqlite")).unwrap();
        store
            .execute_batch(
                "CREATE TABLE thread_items(thread_id TEXT, turn_id TEXT, item_id TEXT,
                    rollout_ordinal INTEGER, created_at_ms INTEGER, item_json TEXT, item_type TEXT,
                    updated_at_ordinal INTEGER, started_at_ms INTEGER, completed_at_ms INTEGER,
                    PRIMARY KEY(thread_id, turn_id, item_id));
                 CREATE TABLE thread_turns(thread_id TEXT, turn_id TEXT, rollout_ordinal INTEGER,
                    status TEXT, error_json TEXT, started_at INTEGER, completed_at INTEGER,
                    duration_ms INTEGER, rollout_byte_offset INTEGER, rollout_end_ordinal INTEGER,
                    PRIMARY KEY(thread_id, turn_id));
                 CREATE TABLE thread_history_projection_state(thread_id TEXT PRIMARY KEY,
                    next_rollout_byte_offset INTEGER, next_rollout_ordinal INTEGER,
                    items_revision TEXT, items_revision_byte_offset INTEGER);",
            )
            .unwrap();
        Self { path, state, store }
    }

    /// Writes one turn with a question and an answer into a file, and the same into the table.
    /// `goes_on` names the file before and the line where that ends.
    fn turn(&self, file: &str, goes_on: Option<(&str, i64)>, words: &str) -> std::path::PathBuf {
        let first = goes_on.map_or(0, |(_, end)| end);
        let base = goes_on.map(|(file, end)| json!({"thread_id":file,"end_ordinal_exclusive":end}));
        let question = json!([{"type":"text","text":words}]);
        let answer = format!("About {words}");
        let turn = format!("turn-{words}");
        let done = |item| json!({"type":"item_completed","turn_id":turn,"item":item});
        let lines = [
            (
                "session_meta",
                json!({"id":ID,"source":"cli","history_mode":"paginated","history_base":base}),
            ),
            ("event_msg", json!({"type":"task_started","turn_id":turn})),
            (
                "event_msg",
                done(json!({"type":"UserMessage","id":format!("u-{words}"),"content":question})),
            ),
            (
                "event_msg",
                done(json!({"type":"AgentMessage","id":format!("a-{words}"),
                    "content":[{"type":"Text","text":answer}]})),
            ),
            (
                "event_msg",
                json!({"type":"task_complete","turn_id":turn,"duration_ms":10}),
            ),
        ];
        let text: String = (first..)
            .zip(&lines)
            .map(|(line, (kind, payload))| {
                let time = "2026-12-24T00:00:00Z";
                format!(
                    r#"{{"timestamp":"{time}","ordinal":{line},"type":"{kind}","payload":{payload}}}"#
                ) + "\n"
            })
            .collect();
        for (at, id, item) in [
            (
                2,
                format!("u-{words}"),
                json!({"type":"userMessage","content":question}),
            ),
            (
                3,
                format!("a-{words}"),
                json!({"type":"agentMessage","text":answer}),
            ),
        ] {
            let kind = item["type"].as_str().unwrap().to_owned();
            let mut item = item;
            item["id"] = json!(id);
            let row = params![file, turn, id, first + at, item.to_string(), kind];
            self.store
                .execute(
                    "INSERT INTO thread_items VALUES (?1,?2,?3,?4,1,?5,?6,?4,NULL,NULL)",
                    row,
                )
                .unwrap();
        }
        self.store
            .execute(
                "INSERT INTO thread_turns VALUES (?1,?2,?3,'completed',NULL,1,2,10,0,?4)",
                params![file, turn, first + 1, first + 4],
            )
            .unwrap();
        self.store
            .execute(
                "INSERT INTO thread_history_projection_state VALUES (?1,?2,?3,hex(randomblob(16)),?2)",
                params![file, text.len(), first + 5],
            )
            .unwrap();
        let own = if file == ID {
            ID.to_owned()
        } else {
            format!("{ID}_{file}")
        };
        let path = self.path.join("sessions");
        let path = path.join(format!("rollout-2026-12-24T09-00-00-{own}.jsonl"));
        fs::write(&path, text).unwrap();
        self.state
            .execute(
                "INSERT OR REPLACE INTO threads VALUES (?1,?2,'cli','Kept',1000)",
                params![ID, path.to_string_lossy()],
            )
            .unwrap();
        path
    }
}

#[tokio::test]
async fn codex_titles_survive_partial_listings_and_recover_without_a_send() {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    let file = folder.turn(ID, None, "First question");
    let agent = CountingAgent::new("codex", Vec::new());
    let registry = Registry::new([agent as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![folder.path.clone()]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let title = || {
        core.store
            .get(&format!("codex:{ID}"))
            .unwrap()
            .unwrap()
            .title
    };
    folder.state.execute("DELETE FROM threads", []).unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "First question");

    let index = Connection::open(root.path().join(".arco/index-v7.db")).unwrap();
    index
        .execute(
            "UPDATE threads SET mark=replace(mark,?1,':worded-2'),
          indexed=replace(indexed,?1,':worded-2'),
          summary=json_set(summary,'$.title','Codex thread')",
            [WORDING],
        )
        .unwrap();
    assert_eq!(title(), "Codex thread");
    core.refresh_history().await;
    assert_eq!(title(), "First question");
    folder
        .state
        .execute(
            "INSERT INTO threads VALUES (?1,?2,'cli','Kept',1000)",
            params![ID, file.to_string_lossy()],
        )
        .unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "Kept");
    folder
        .state
        .execute("UPDATE threads SET title=NULL", [])
        .unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "Kept");
    let query = serde_json::from_value(json!({"query":"Kept"})).unwrap();
    assert_eq!(core.search(query).unwrap().hits.len(), 1);
    folder
        .state
        .execute("UPDATE threads SET title='Renamed'", [])
        .unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "Renamed");
    folder.state.execute("DELETE FROM threads", []).unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "Renamed");
    folder
        .state
        .execute("INSERT INTO threads VALUES (?1,NULL,'cli',NULL,2000)", [ID])
        .unwrap();
    let id = format!("codex:{ID}");
    let rename = json!({"threadId":id, "title":"My own title"});
    core.update_thread(serde_json::from_value(rename).unwrap())
        .unwrap();
    fs::remove_file(&file).unwrap();
    folder
        .state
        .execute("UPDATE threads SET title=NULL", [])
        .unwrap();
    core.refresh_history().await;
    assert_eq!(title(), "Renamed");
    assert_eq!(
        core.overlay(core.store.get(&id).unwrap().unwrap()).title,
        "My own title"
    );
}

#[tokio::test]
async fn codex_protocol_placeholder_uses_a_local_question_until_a_name_arrives() {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    folder.turn(ID, None, "Local question");
    drop(folder.state);
    fs::remove_file(folder.path.join("state_5.sqlite")).unwrap();
    let mut listing = record(ID);
    listing.title = "Codex thread".into();
    let agent = CountingAgent::new("codex", vec![listing]);
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![folder.path]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let title = || {
        core.store
            .get(&format!("codex:{ID}"))
            .unwrap()
            .unwrap()
            .title
    };
    core.refresh_history().await;
    assert_eq!(title(), "Local question");
    agent.listing.lock().unwrap()[0].title = "Named".into();
    core.refresh_history().await;
    assert_eq!(title(), "Named");
    agent.listing.lock().unwrap()[0].title = "Codex thread".into();
    core.refresh_history().await;
    assert_eq!(title(), "Named");
}

/// The user goes back in a conversation in Codex itself. What follows is in another file, which
/// Codex's table lists as if it were a conversation. Nobody saw that one, or what was in it.
#[tokio::test]
async fn a_codex_conversation_goes_on_in_another_file() {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    folder.turn(ID, None, "apples");
    let agent = CountingAgent::new("codex", Vec::new());
    let registry = Registry::new([agent.clone() as Arc<dyn Agent>])
        .unwrap()
        .watch_history("codex", vec![folder.path.clone()]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let listed = || {
        let params = serde_json::from_value(json!({"includeInternal":true})).unwrap();
        let threads = core.threads(params).unwrap().threads;
        let mut threads: Vec<_> = threads.into_iter().map(|thread| thread.id).collect();
        threads.sort();
        threads
    };
    let hits = |query: &str| {
        let query = serde_json::from_value(json!({"query":query})).unwrap();
        let hits = core.search(query).unwrap().hits;
        hits.into_iter()
            .map(|hit| hit.thread.id)
            .collect::<Vec<_>>()
    };
    let id = format!("codex:{ID}");
    core.refresh_history().await;
    assert_eq!(listed(), [id.as_str()]);
    assert_eq!(hits("apples"), [id.as_str()]);

    // Only the table is there at first, as it looked to earlier versions of Arco.
    let path = folder.turn(LATER, Some((ID, 1)), "pears");
    let away = root.path().join("away.jsonl");
    fs::rename(&path, &away).unwrap();
    core.refresh_history().await;
    assert_eq!(listed().len(), 2);
    fs::rename(&away, &path).unwrap();
    core.refresh_history().await;
    assert_eq!(listed(), [id.as_str()]);
    // The first turn was taken back.
    assert_eq!(hits("apples"), [""; 0]);
    assert_eq!(hits("pears"), [id.as_str()]);

    // Going back in Arco leaves a note to ask the agent. The files say it as well.
    core.home
        .change_state(|state| {
            let thread = state.threads.entry(id.clone()).or_default();
            thread.history_rolled_back = true;
        })
        .unwrap();
    for limit in [1, 50] {
        let open = core.open_thread(&id, Some(limit)).await.unwrap();
        let mut items = open.items;
        let mut more = open.has_more;
        while more {
            let params = json!({"threadId":id,"before":items[0].ordinal,"limit":limit});
            let page = core.thread_page(serde_json::from_value(params).unwrap());
            let page = page.await.unwrap();
            items.splice(0..0, page.items);
            more = page.has_more;
        }
        let shown: Vec<_> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(shown, ["u-pears", "a-pears", "turn-pears:end"]);
    }
    assert_eq!(agent.reads(), 0, "the agent was not asked");
}

/// Arco puts the name that Codex gave a child into words. An update can bring other words. They show
/// in the list, and no transcript is read again for them.
#[tokio::test]
async fn other_words_for_a_name_leave_the_transcripts_alone() {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    folder.turn(ID, None, "apples");
    let source = json!({"subagent":{"thread_spawn":{"parent_thread_id":"parent",
        "agent_path":"/root/client_io"}}});
    let source = source.to_string();
    folder
        .state
        .execute("UPDATE threads SET source=?1, title=NULL", [&source])
        .unwrap();
    let agent: Arc<dyn Agent> = CountingAgent::new("codex", Vec::new());
    let registry = Registry::new([agent.clone()])
        .unwrap()
        .watch_history("codex", vec![folder.path.clone()]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    let registry = core.registry();
    let round = async || {
        let past = PastReads::default();
        let scan = core.scan(&registry, &agent, false, false, &past);
        let mut synced = scan.await.unwrap();
        let queued = synced.queue.len();
        core.drain(&registry, &agent, &mut synced, None)
            .await
            .unwrap();
        let [(id, mark, indexed)] = <[_; 1]>::try_from(core.store.marks("codex").unwrap()).unwrap();
        assert_eq!(mark, indexed, "what the index has is as new as the list");
        let title = core.store.get(&id).unwrap().unwrap().title;
        (queued, title, mark.unwrap())
    };
    let (queued, title, mark) = round().await;
    assert_eq!((queued, title.as_str()), (1, "Client io"));
    assert_eq!(round().await.0, 0);

    // As earlier versions left it.
    let index = Connection::open(root.path().join(".arco/index-v7.db")).unwrap();
    let changed = index.execute(
        "UPDATE threads SET mark=?1, indexed=?1, summary=json_set(summary,'$.title','client_io')",
        [unworded(&mark).as_ref()],
    );
    assert_eq!(changed.unwrap(), 1);
    assert_ne!(unworded(&mark), mark);
    assert_eq!(round().await, (0, "Client io".to_owned(), mark.clone()));
    assert_eq!(round().await.0, 0);

    // Whatever else changes still counts.
    let another = source.replace("client_io", "server_io");
    folder
        .state
        .execute("UPDATE threads SET source=?1", [another])
        .unwrap();
    let (queued, title, _) = round().await;
    assert_eq!((queued, title.as_str()), (1, "Server io"));
    let next = "UPDATE thread_history_projection_state SET next_rollout_ordinal=9";
    folder.store.execute(next, []).unwrap();
    assert_eq!(round().await.0, 1);
}

#[test]
fn a_mark_keeps_all_but_the_wording() {
    let mark = native_mark(&format!("seconds:1:source:compressed{WORDING}"));
    let plain = native_mark("seconds:1:source:compressed");
    assert_eq!(mark, [plain.as_str(), WORDING].concat());
    let here = |mark: &str| [mark, "|arco"].concat();
    let later = here(&mark.replace(WORDING, ":worded-31"));
    for (one, other, same) in [
        (&plain, &mark, true),
        (&here(&plain), &here(&mark), true),
        (&later, &here(&mark), true),
        (&here(&plain), &mark, false),
        (&native_mark("2"), &mark, false),
    ] {
        assert_eq!(same_transcript(one, other), same, "{one} {other}");
    }
}
