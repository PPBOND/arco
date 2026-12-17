use std::{fs::OpenOptions, io::Write};

use arco_proto::ToolStatus;
use serde_json::json;

use super::{
    tests::{answer, call, cut, same, texts, user},
    *,
};

const ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";

struct Session {
    root: tempfile::TempDir,
    path: PathBuf,
    cache: Cache,
}

impl Session {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        let path = project.join(format!("{ID}.jsonl"));
        fs::write(&path, "").unwrap();
        Self {
            root,
            path,
            cache: Cache::with_limits(4, u64::MAX, 0),
        }
    }

    fn append(&self, text: &str) {
        let mut file = OpenOptions::new().append(true).open(&self.path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn append_rows(&self, rows: &[Value]) {
        self.append(&lines(rows));
    }

    fn size(&self) -> u64 {
        fs::metadata(&self.path).unwrap().len()
    }

    /// Reads through the cache, checks the result against a read without it, and returns where
    /// the main file's parse started and where the cached state ends.
    fn reopen(&self) -> (Transcript, u64, u64) {
        let cached = read(self.root.path(), ID, &self.cache).unwrap();
        let full = read(self.root.path(), ID, &Cache::with_limits(0, 0, 1)).unwrap();
        same(&cached, &full);
        let main = self.cache.take(&self.path).unwrap();
        let (from, offset) = (main.parsed_from, main.offset);
        self.cache.put(self.path.clone(), main);
        (cached, from, offset)
    }
}

fn lines(rows: &[Value]) -> String {
    rows.iter().map(|row| format!("{row}\n")).collect()
}

fn agent_call(id: &str, parent: &str, call: &str) -> Value {
    json!({"type":"assistant","uuid":id,"parentUuid":parent,"message":{"id":format!("api-{id}"),
        "model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":1},
        "content":[{"type":"tool_use","id":call,"name":"Agent","input":{"description":"Child task"}}]}})
}

fn agent_result(id: &str, parent: &str, call: &str, agent: &str) -> Value {
    json!({"type":"user","uuid":id,"parentUuid":parent,
        "toolUseResult":{"agentId":agent,"status":"completed"},
        "message":{"content":[{"type":"tool_result","tool_use_id":call,"content":"Child done"}]}})
}

fn child(id: &str, text: &str) -> Value {
    json!({"type":"assistant","uuid":id,"isSidechain":true,"agentId":"child",
        "message":{"content":[{"type":"text","text":text}]}})
}

#[test]
fn index_reads_keep_state_only_for_a_session_read_again() {
    let session = Session::new();
    session.append_rows(&[user("one", None, "First"), answer("one-a", "one", "Answer")]);
    let reads = IndexReads {
        cache: Cache::with_limits(4, u64::MAX, 0),
        recent: Mutex::default(),
    };
    let root = session.root.path();
    let first = reads.read(root, ID).unwrap();
    assert!(
        reads.cache.take(&session.path).is_none(),
        "indexing every session once keeps nothing"
    );
    same(&first, &reads.read(root, ID).unwrap());
    let parsed = session.size();
    session.append_rows(&[user("two", Some("one-a"), "Second")]);
    let third = reads.read(root, ID).unwrap();
    same(&third, &read(root, ID, &Cache::disabled()).unwrap());
    assert_eq!(texts(&third), ["First", "Answer", "Second"]);
    let main = reads.cache.take(&session.path).unwrap();
    assert_eq!(
        (main.parsed_from, main.offset),
        (parsed, session.size()),
        "a session still being written parses only its appended lines"
    );
}

#[test]
fn appended_rows_continue_after_the_last_complete_line() {
    let session = Session::new();
    session.append_rows(&[
        user("one", None, "First"),
        agent_call("one-a", "one", "call"),
    ]);
    let (_, from, offset) = session.reopen();
    assert_eq!((from, offset), (0, session.size()));

    let parsed = session.size();
    let result = agent_result("one-r", "one-a", "call", "child").to_string();
    let (first, second) = result.split_at(result.len() / 2);
    session.append_rows(&[answer("one-b", "one-a", "Waiting")]);
    let complete = session.size();
    session.append(first);
    let (_, from, offset) = session.reopen();
    assert_eq!((from, offset), (parsed, complete));

    // A complete row without its newline is read, but stays out of the cached state.
    session.append(second);
    let (transcript, from, offset) = session.reopen();
    assert_eq!((from, offset), (complete, complete));
    assert_eq!(call(&transcript, "call").status, ToolStatus::Completed);

    session.append("\n");
    session.append_rows(&[
        user("two", Some("one-r"), "Second"),
        answer("two-a", "two", "Done"),
    ]);
    let (transcript, from, offset) = session.reopen();
    assert_eq!((from, offset), (complete, session.size()));
    assert_eq!(texts(&transcript), ["First", "Waiting", "Second", "Done"]);
}

#[test]
fn rewinds_appended_later_match_a_full_read() {
    let session = Session::new();
    session.append_rows(&[
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        json!({"type":"attachment","uuid":"between","parentUuid":"one-a"}),
        user("two", Some("between"), "Second"),
        answer("two-a", "two", "Second answer"),
        user("three", Some("two-a"), "Third"),
        answer("three-a", "three", "Third answer"),
    ]);
    assert_eq!(session.reopen().1, 0);

    // A rewind of a row this file does not hold leaves the parsed rows as they were.
    let end = session.size();
    session.append_rows(&[cut("not-in-this-file")]);
    assert_eq!(session.reopen().1, end);

    // A rewind of parsed rows parses the file again.
    session.append_rows(&[cut("two")]);
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, 0);
    assert_eq!(texts(&transcript), ["First", "First answer"]);

    // Rows that leave the removed set alone continue, with links for the new rows only.
    let end = session.size();
    session.append_rows(&[
        user("again", Some("between"), "Second, edited"),
        answer("again-a", "again", "Edited answer"),
    ]);
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, end);
    assert_eq!(
        texts(&transcript),
        ["First", "First answer", "Second, edited", "Edited answer"]
    );

    // A message built on a removed row brings it back, which changes rows already parsed.
    session.append_rows(&[user("elsewhere", Some("two-a"), "From another window")]);
    assert_eq!(session.reopen().1, 0);

    // A rewind in the unterminated last line counts too.
    session.append(&cut("again").to_string());
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, 0);
    assert!(!texts(&transcript).contains(&"Second, edited"));
}

#[test]
fn sub_agents_added_later_are_read_with_the_appended_rows() {
    let session = Session::new();
    session.append_rows(&[
        user("one", None, "Start"),
        agent_call("opened", "one", "outer"),
    ]);
    session.reopen();

    let sidechains = session.path.with_extension("").join("subagents");
    fs::create_dir_all(&sidechains).unwrap();
    let side = sidechains.join("agent-child.jsonl");
    fs::write(&side, lines(&[child("side-1", "Working")])).unwrap();
    let end = session.size();
    session.append_rows(&[agent_result("result", "opened", "outer", "child")]);
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, end);
    let items = &call(&transcript, "outer").output.as_ref().unwrap()["subagentItems"];
    assert_eq!(items.as_array().unwrap().len(), 1);

    // A sub-agent that grew while the main file did not is read again in full.
    OpenOptions::new()
        .append(true)
        .open(&side)
        .unwrap()
        .write_all(lines(&[child("side-2", "Finished")]).as_bytes())
        .unwrap();
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, session.size());
    let items = &call(&transcript, "outer").output.as_ref().unwrap()["subagentItems"];
    assert_eq!(items.as_array().unwrap().len(), 2);
}

#[test]
fn rewritten_or_truncated_files_are_parsed_again() {
    let session = Session::new();
    let rows = [
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        user("two", Some("one-a"), "Second"),
    ];
    session.append_rows(&rows);
    session.reopen();

    fs::write(&session.path, lines(&rows[..1])).unwrap();
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, 0);
    assert_eq!(texts(&transcript), ["First"]);

    // Same length, different bytes.
    fs::write(&session.path, lines(&[user("one", None, "Fresh")])).unwrap();
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, 0);
    assert_eq!(texts(&transcript), ["Fresh"]);

    // Longer, with the parsed part changed.
    let changed = [user("one", None, "Other"), answer("one-a", "one", "Reply")];
    fs::write(&session.path, lines(&changed)).unwrap();
    let (transcript, from, _) = session.reopen();
    assert_eq!(from, 0);
    assert_eq!(texts(&transcript), ["Other", "Reply"]);
}

#[test]
fn the_cache_drops_the_least_recently_read_file_over_its_limits() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let ids: Vec<_> = (1..=3)
        .map(|n| format!("00000000-0000-4000-8000-00000000000{n}"))
        .collect();
    for id in &ids {
        fs::write(
            project.join(format!("{id}.jsonl")),
            lines(&[user(id, None, "Same size")]),
        )
        .unwrap();
    }
    let size = fs::metadata(project.join(format!("{}.jsonl", ids[0])))
        .unwrap()
        .len();
    let cached = |cache: &Cache| -> Vec<String> {
        let files = cache.files.lock().unwrap();
        files
            .iter()
            .map(|(path, _)| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let read_all = |cache: &Cache, order: &[usize]| {
        for &index in order {
            read(root.path(), &ids[index], cache).unwrap();
        }
    };

    let by_count = Cache::with_limits(2, u64::MAX, 0);
    read_all(&by_count, &[0, 1, 2]);
    assert_eq!(cached(&by_count), [ids[1].as_str(), ids[2].as_str()]);
    read_all(&by_count, &[1, 0]);
    assert_eq!(cached(&by_count), [ids[1].as_str(), ids[0].as_str()]);

    let by_bytes = Cache::with_limits(8, size * 2, 0);
    read_all(&by_bytes, &[0, 1, 2]);
    assert_eq!(cached(&by_bytes), [ids[1].as_str(), ids[2].as_str()]);

    let too_small = Cache::with_limits(8, u64::MAX, size + 1);
    read_all(&too_small, &[0, 1, 2]);
    assert!(cached(&too_small).is_empty());
    let too_large = Cache::with_limits(8, size - 1, 0);
    read_all(&too_large, &[0, 1, 2]);
    assert!(cached(&too_large).is_empty());
}

#[tokio::test]
async fn index_reads_leave_the_cache_empty() {
    use arco_agent_api::Agent;

    let session = Session::new();
    let text = "x".repeat(1 << 20);
    session.append_rows(&[user("one", None, &text)]);
    let agent = crate::ClaudeAgent::from_spec(None, session.root.path());
    let cached = || agent.history.files.lock().unwrap().len();

    let indexed = agent.read_without_runtime(ID).await.unwrap().unwrap();
    assert_eq!(texts(&indexed), [text.as_str()]);
    assert_eq!(cached(), 0);
    agent.read(ID, None).await.unwrap();
    assert_eq!(cached(), 1, "opening the conversation still caches it");
}

/// The rewind walk as Claude Code's file order implies it: one pass over the rows seen so far
/// for every marker.
fn swept(rows: &[Value]) -> HashSet<String> {
    let mut rewound = HashSet::new();
    let mut order = Vec::new();
    let mut parents = HashMap::new();
    for row in rows {
        let Ok(row) = serde_json::from_value::<RowLink>(row.clone()) else {
            continue;
        };
        if let Some(cut) = row
            .cut_uuid
            .filter(|_| row.rewound && row.kind == "last-prompt")
        {
            let mut removed = HashSet::from([cut]);
            for id in &order {
                let parent: &Option<String> = &parents[id];
                if parent.as_ref().is_some_and(|id| removed.contains(id)) {
                    removed.insert(String::clone(id));
                }
            }
            rewound.extend(removed);
            continue;
        }
        let Some(id) = row.uuid else {
            continue;
        };
        let parent = row.parent_uuid.or(row.logical_parent_uuid);
        if matches!(row.kind.as_str(), "user" | "assistant") {
            let mut ancestor = parent.clone();
            while let Some(id) = ancestor.filter(|id| rewound.remove(id)) {
                ancestor = parents.get(&id).cloned().flatten();
            }
        }
        if parents.insert(id.clone(), parent).is_none() {
            order.push(id);
        }
    }
    rewound
}

#[test]
fn rewind_links_match_the_ordered_walk() {
    let attachment =
        |id: &str, parent: &str| json!({"type":"attachment","uuid":id,"parentUuid":parent});
    let cases = [
        rewound_branch(),
        // Children written before their parent.
        vec![
            user("b", Some("a"), "B"),
            user("a", None, "A"),
            user("c", Some("b"), "C"),
            cut("a"),
        ],
        vec![
            user("c", Some("b"), "C"),
            user("b", Some("a"), "B"),
            user("a", None, "A"),
            cut("a"),
        ],
        // A repeated row moves to another parent.
        vec![
            user("x", Some("p"), "X"),
            user("p", None, "P"),
            user("q", None, "Q"),
            attachment("x", "q"),
            cut("p"),
            cut("q"),
            attachment("x", "p"),
            cut("p"),
        ],
        // A message built on a removed row restores its ancestors.
        vec![
            user("one", None, "First"),
            answer("one-a", "one", "First answer"),
            user("two", Some("one-a"), "Second"),
            answer("two-a", "two", "Second answer"),
            user("three", Some("two-a"), "Third"),
            cut("two"),
            attachment("late", "three"),
            user("elsewhere", Some("two-a"), "Elsewhere"),
            cut("one-a"),
        ],
        // Compaction links through logicalParentUuid; self-parented and unknown rows.
        vec![
            user("one", None, "First"),
            json!({"type":"system","uuid":"compact","parentUuid":null,"logicalParentUuid":"one"}),
            user("two", Some("compact"), "Second"),
            user("self", Some("self"), "Self"),
            cut("self"),
            cut("missing"),
            cut("one"),
        ],
    ];
    for rows in cases {
        let mut links = Links::default();
        for row in &rows {
            links.add(row.to_string().as_bytes());
        }
        assert_eq!(links.rewound, swept(&rows), "{rows:?}");
    }
}

fn rewound_branch() -> Vec<Value> {
    let attachment =
        |id: &str, parent: &str| json!({"type":"attachment","uuid":id,"parentUuid":parent});
    vec![
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        attachment("between", "one-a"),
        user("two", Some("between"), "Second"),
        answer("two-a", "two", "Second answer"),
        user("three", Some("two-a"), "Third"),
        cut("three"),
        cut("two"),
        user("again", Some("between"), "Edited"),
        cut("one"),
    ]
}
