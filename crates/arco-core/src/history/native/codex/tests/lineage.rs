use super::*;
use crate::transcript::page::INLINE_OUTPUT_BYTES;

const ONE: &str = "01a20000-0000-7000-8000-000000000001";
const TWO: &str = "01a20000-0000-7000-8000-000000000002";
/// Files of the first conversation from after the user went back, in the order of time.
const BACK: &str = "01a20000-0000-7000-8000-0000000000b1";
const AGAIN: &str = "01a20000-0000-7000-8000-0000000000b2";

/// A folder of Codex 0.179: files with one record on each line, and a store with the items that
/// Codex prepares from them.
struct Codex {
    root: tempfile::TempDir,
    store: Connection,
}

/// One file, with its lines as Codex wrote them.
struct Rollout {
    /// The id of the file itself.
    id: String,
    path: PathBuf,
    first: i64,
    lines: Vec<Value>,
}

fn event(payload: Value) -> Value {
    json!({"type":"event_msg","payload":payload})
}

fn starts(turn: &str) -> Value {
    event(json!({"type":"task_started","turn_id":turn}))
}

fn ends(turn: &str) -> Value {
    event(
        json!({"type":"task_complete","turn_id":turn,"completed_at":100,"duration_ms":2000,
        "error":null}),
    )
}

fn fails(turn: &str, why: &str) -> Value {
    event(
        json!({"type":"task_complete","turn_id":turn,"completed_at":100,"duration_ms":2000,
        "error":{"message":why,"codex_error_info":"other"}}),
    )
}

fn item(turn: &str, item: Value) -> Value {
    event(json!({"type":"item_completed","turn_id":turn,"completed_at_ms":1000,"item":item}))
}

/// Every question comes with two pictures.
fn asks(turn: &str, text: &str) -> Value {
    let content = json!([{"type":"text","text":text},
        {"type":"image","image_url":"data:image/png;base64,AAAA"},
        {"type":"local_image","path":folder().join("a.png")}]);
    item(
        turn,
        json!({"type":"UserMessage","id":format!("u-{text}"),"content":content}),
    )
}

fn says(turn: &str, text: &str) -> Value {
    let content = json!([{"type":"Text","text":text}]);
    item(
        turn,
        json!({"type":"AgentMessage","id":format!("a-{text}"),"content":content}),
    )
}

fn thinks(turn: &str, id: &str, text: &str) -> Value {
    item(
        turn,
        json!({"type":"Reasoning","id":id,"summary_text":[text],"raw_content":[]}),
    )
}

fn calls(turn: &str, id: &str, answer: &str) -> Value {
    item(
        turn,
        json!({"type":"McpToolCall","id":id,"server":"files","tool":"read","status":"completed",
            "arguments":{"path":"a.txt"},"result":{"content":[{"type":"text","text":answer}]}}),
    )
}

fn folder() -> PathBuf {
    std::env::temp_dir().join("work")
}

fn runs(turn: &str, id: &str, command: &[&str]) -> Value {
    let folder = reqwest::Url::from_file_path(folder()).unwrap().to_string();
    item(
        turn,
        json!({"type":"CommandExecution","id":id,"command":command,"cwd":folder,
            "status":"completed","exit_code":0,"aggregated_output":"done"}),
    )
}

/// An edit that did not fit the file.
fn fails_to_edit(turn: &str, id: &str) -> Value {
    item(
        turn,
        json!({"type":"FileChange","id":id,"status":"failed",
            "changes":{"a.txt":{"type":"add","content":"text"}}}),
    )
}

/// What the model sees, and other lines that say nothing to a reader.
fn other() -> Value {
    json!({"type":"response_item","payload":{"type":"message","content":[]}})
}

impl Codex {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = Connection::open(root.path().join("thread_history_1.sqlite")).unwrap();
        store
            .execute_batch(
                "CREATE TABLE thread_items(thread_id TEXT, turn_id TEXT, item_id TEXT,
                    rollout_ordinal INTEGER, created_at_ms INTEGER, item_json TEXT, item_type TEXT,
                    updated_at_ordinal INTEGER, started_at_ms INTEGER, completed_at_ms INTEGER,
                    PRIMARY KEY(thread_id, turn_id, item_id));
                 CREATE UNIQUE INDEX item_pages ON thread_items(thread_id, rollout_ordinal);
                 CREATE TABLE thread_turns(thread_id TEXT, turn_id TEXT, rollout_ordinal INTEGER,
                    status TEXT, error_json TEXT, started_at INTEGER, completed_at INTEGER,
                    duration_ms INTEGER, rollout_end_ordinal INTEGER,
                    PRIMARY KEY(thread_id, turn_id));
                 CREATE TABLE thread_history_projection_state(thread_id TEXT PRIMARY KEY,
                    next_rollout_byte_offset INTEGER, next_rollout_ordinal INTEGER,
                    items_revision TEXT, items_revision_byte_offset INTEGER);",
            )
            .unwrap();
        Self { root, store }
    }

    /// Writes a file of a conversation. `meta` says what it goes on from.
    fn write(
        &self,
        conversation: &str,
        own: Option<&str>,
        meta: Value,
        lines: &[Value],
    ) -> Rollout {
        let base = &meta["history_base"]["end_ordinal_exclusive"];
        let first = base.as_i64().unwrap_or_default();
        let mut head = json!({"id":conversation,"source":"cli","history_mode":"paginated"});
        for (name, value) in meta.as_object().into_iter().flatten() {
            head[name] = value.clone();
        }
        let head = json!({"type":"session_meta","payload":head});
        let lines: Vec<_> = [head].iter().chain(lines).cloned().collect();
        let folder = self.root.path().join("sessions/2026/12/24");
        fs::create_dir_all(&folder).unwrap();
        // The clock on the wall went back between two of them.
        let hour = if own == Some(AGAIN) { 8 } else { 9 };
        let name = own.map_or(conversation.to_owned(), |own| {
            format!("{conversation}_{own}")
        });
        let path = folder.join(format!("rollout-2026-12-24T0{hour}-00-00-{name}.jsonl"));
        let rollout = Rollout {
            id: own.unwrap_or(conversation).to_owned(),
            path,
            first,
            lines,
        };
        fs::write(&rollout.path, rollout.bytes().concat()).unwrap();
        rollout
    }

    /// Prepares the items of the first `count` lines, as Codex does.
    fn prepare(&self, file: &Rollout, count: usize) {
        for table in [
            "thread_items",
            "thread_turns",
            "thread_history_projection_state",
        ] {
            let clear = format!("DELETE FROM {table} WHERE thread_id=?1");
            self.store.execute(&clear, [&file.id]).unwrap();
        }
        if count == 0 {
            return;
        }
        for (line, row) in (file.first..).zip(&file.lines[..count]) {
            self.prepare_line(&file.id, line, &row["payload"]);
        }
        let offset: usize = file.bytes()[..count].iter().map(Vec::len).sum();
        self.store
            .execute(
                "INSERT INTO thread_history_projection_state VALUES (?1,?2,?3,hex(randomblob(16)),?2)",
                rusqlite::params![file.id, offset, file.first + count as i64],
            )
            .unwrap();
    }

    fn prepare_line(&self, file: &str, line: i64, event: &Value) {
        let turn = event["turn_id"].as_str();
        match event["type"].as_str() {
            Some("task_started") => {
                self.store
                    .execute(
                        "INSERT INTO thread_turns(thread_id,turn_id,rollout_ordinal,status)
                         VALUES (?1,?2,?3,'inProgress')",
                        rusqlite::params![file, turn, line],
                    )
                    .unwrap();
            }
            Some("task_complete") => {
                let error = event["error"].as_object();
                let status = if error.is_some() {
                    "failed"
                } else {
                    "completed"
                };
                self.store
                    .execute(
                        "UPDATE thread_turns SET status=?3, error_json=?4, completed_at=100,
                            duration_ms=2000, rollout_end_ordinal=?5
                         WHERE thread_id=?1 AND turn_id=?2",
                        rusqlite::params![
                            file,
                            turn,
                            status,
                            error.map(|_| event["error"].to_string()),
                            line
                        ],
                    )
                    .unwrap();
            }
            Some("item_completed") => {
                let item = prepared(&event["item"]);
                self.store
                    .execute(
                        "INSERT INTO thread_items VALUES (?1,?2,?3,?4,1000,?5,?6,?4,NULL,1000)
                         ON CONFLICT DO UPDATE SET item_json=excluded.item_json,
                            updated_at_ordinal=excluded.updated_at_ordinal",
                        rusqlite::params![
                            file,
                            turn,
                            item["id"].as_str(),
                            line,
                            item.to_string(),
                            item["type"].as_str()
                        ],
                    )
                    .unwrap();
            }
            _ => {}
        }
    }

    fn files(&self, conversation: &str) -> Vec<PathBuf> {
        rollout_parts(self.root.path(), conversation, None).unwrap()
    }

    /// Reads all of a conversation at once.
    fn whole(&self, conversation: &str) -> Vec<String> {
        let read = fallback(self.root.path(), conversation, None, false);
        let items = read.unwrap().unwrap().items;
        items.iter().map(|item| words(&item.kind)).collect()
    }

    fn page(
        &self,
        conversation: &str,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> ThreadItemsResult {
        let files = self.files(conversation);
        let read = |plain| {
            let (cache, store) = (ProjectionCache::default(), StoreCache::default());
            let who = (conversation, plain);
            let page = cache.page(
                self.root.path(),
                who,
                &files,
                &store,
                (before, limit),
                defer,
            );
            page.unwrap().unwrap()
        };
        let page = read(false);
        // The way without a look into the file gives the same.
        let other = read(true);
        assert_eq!(
            (other.items, other.has_more),
            (page.items.clone(), page.has_more)
        );
        page
    }

    /// Reads a conversation from its end, as a client does.
    fn pages(&self, conversation: &str, limit: usize) -> Vec<String> {
        let mut items: Vec<Item> = Vec::new();
        loop {
            let before = items.first().map_or(u64::MAX, |item| item.ordinal);
            let mut page = self.page(conversation, before, limit, true);
            assert!(page.items.len() <= limit && !page.items.is_empty());
            page.items.append(&mut items);
            items = page.items;
            if !page.has_more {
                break;
            }
        }
        // A client finds an item by its place.
        assert!(items.is_sorted_by(|a, b| a.ordinal < b.ordinal));
        items.iter().map(|item| words(&item.kind)).collect()
    }

    /// A conversation looks the same however it is read and however far Codex is.
    fn shows(&self, conversation: &str, newest: &Rollout, expected: &[&str]) {
        let store = StoreCache::default();
        let paged = outline::Paged::default();
        let mut indexed: Option<Vec<String>> = None;
        for count in 0..=newest.lines.len() {
            self.prepare(newest, count);
            assert_eq!(self.whole(conversation), expected, "{count} lines prepared");
            // The index takes less, and goes on from the last read.
            let root = self.root.path();
            let read = super::super::fallback(root, conversation, None, false, &store, true);
            let read = read.unwrap().unwrap();
            assert!(read.brief);
            let read: Vec<_> = read.items.into_iter().map(|item| item.id).collect();
            let first = indexed.get_or_insert_with(|| read.clone());
            assert_eq!(&read, first, "{count} lines prepared");
            // Without a single prepared item the core reads the files alone.
            for limit in [1, 2, 3, 50] {
                let pages = self.pages(conversation, limit);
                assert_eq!(pages, expected, "{count} lines prepared, pages of {limit}");
            }
            assert!(paged.is_like_whole(root, conversation, 3));
        }
    }
}

impl Rollout {
    fn bytes(&self) -> Vec<Vec<u8>> {
        let lines = (self.first..).zip(&self.lines);
        let lines = lines.map(|(line, row)| {
            // Codex writes the number and the kind of a line before its contents.
            let time = "2026-12-24T00:00:00.000Z";
            let (kind, payload) = (&row["type"], &row["payload"]);
            let row = format!(
                r#"{{"timestamp":"{time}","ordinal":{line},"type":{kind},"payload":{payload}}}"#
            ) + "\n";
            row.into_bytes()
        });
        lines.collect()
    }

    /// Codex compresses a file that it is done with.
    fn compress(&mut self) {
        let packed = self.path.with_extension("jsonl.zst");
        // Codex writes the length of the contents at the start.
        let bytes = zstd::bulk::compress(&self.bytes().concat(), 1).unwrap();
        fs::write(&packed, bytes).unwrap();
        fs::remove_file(&self.path).unwrap();
        self.path = packed;
    }
}

/// An item of a file in the style of the store.
fn prepared(item: &Value) -> Value {
    let id = &item["id"];
    match item["type"].as_str().unwrap() {
        "UserMessage" => json!({"type":"userMessage","id":id,"content":[item["content"][0],
            {"type":"image","url":item["content"][1]["image_url"]},
            {"type":"localImage","path":item["content"][2]["path"]}]}),
        "AgentMessage" => {
            json!({"type":"agentMessage","id":id,"text":item["content"][0]["text"]})
        }
        "Reasoning" => {
            json!({"type":"reasoning","id":id,"summary":item["summary_text"],"content":[]})
        }
        "CommandExecution" => {
            let words = item["command"].as_array().unwrap().iter();
            let words: Vec<_> = words.map(|word| word.as_str().unwrap()).collect();
            let line = match words.as_slice() {
                [shell, flag, script] => format!("{shell} {flag} '{script}'"),
                words => words.join(" "),
            };
            json!({"type":"commandExecution","id":id,"command":line,"cwd":folder(),
                "status":item["status"],"exitCode":item["exit_code"],
                "aggregatedOutput":item["aggregated_output"]})
        }
        "FileChange" => json!({"type":"fileChange","id":id,"status":item["status"],
            "changes":[{"path":"a.txt","kind":{"type":"add"},
                "diff":item["changes"]["a.txt"]["content"]}]}),
        "McpToolCall" => json!({"type":"mcpToolCall","id":id,"server":item["server"],
            "tool":item["tool"],"status":item["status"],"arguments":item["arguments"],
            "result":item["result"]}),
        kind => panic!("{kind}"),
    }
}

fn words_of(item: &ItemDraft) -> String {
    words(&item.kind)
}

/// An item as a reader sees it.
fn words(kind: &ItemKind) -> String {
    match kind {
        ItemKind::UserMessage { content, .. } => match content.as_slice() {
            [
                ContentBlock::Text { text },
                ContentBlock::Image {
                    data: Some(data), ..
                },
                ContentBlock::Image { uri: Some(uri), .. },
            ] if data == "AAAA" && *uri == folder().join("a.png").to_string_lossy() => {
                format!("user {text}")
            }
            [ContentBlock::Text { text }] => format!("mail {text}"),
            other => panic!("{other:?}"),
        },
        ItemKind::AgentMessage { text, .. } => text.clone(),
        ItemKind::Reasoning { text, .. } => format!("thought {text}"),
        ItemKind::ToolCall(tool) => {
            if let Some(ToolContent::Terminal { cwd: Some(cwd), .. }) = tool.content.first() {
                assert_eq!(*cwd, folder().to_string_lossy());
            }
            format!("{} {:?}", tool.title, tool.status)
        }
        ItemKind::Notice { text, level, .. } => format!("{level:?} {text}"),
        ItemKind::TurnEnd {
            stop_reason,
            duration_ms: Some(2000),
            ..
        } => format!("{stop_reason:?}"),
        other => panic!("{other:?}"),
    }
}

fn after(file: &str, end: i64) -> Value {
    json!({"history_base":{"thread_id":file,"end_ordinal_exclusive":end,"end_byte_offset":0}})
}

/// Three turns of a conversation. Below are the first lines of the second and the third.
fn first_file(codex: &Codex) -> Rollout {
    let lines = [
        starts("1"),
        asks("1", "one"),
        says("1", "First"),
        ends("1"),
        starts("2"),
        asks("2", "two"),
        calls("2", "call", "text"),
        runs("2", "command", &["bash", "-c", "echo a b"]),
        fails_to_edit("2", "edit"),
        says("2", "Second"),
        ends("2"),
        starts("3"),
        asks("3", "three"),
        says("3", "Third"),
        ends("3"),
    ];
    codex.write(ONE, None, json!({}), &lines)
}

const SECOND: i64 = 5;
const THIRD: i64 = 12;
const TWO_TURNS: [&str; 9] = [
    "user one",
    "First",
    "EndTurn",
    "user two",
    "files: read Completed",
    "bash -c 'echo a b' Completed",
    "Edit files Failed",
    "Second",
    "EndTurn",
];

#[test]
fn a_conversation_goes_on_in_another_file_after_the_user_went_back() {
    let codex = Codex::new();
    let mut first = first_file(&codex);
    let third = [&TWO_TURNS[..], &["user three", "Third", "EndTurn"]].concat();
    codex.shows(ONE, &first, &third);

    // The third turn is taken back, and what follows is in the new file.
    let mut back = codex.write(
        ONE,
        Some(BACK),
        after(ONE, THIRD),
        &[
            starts("4"),
            asks("4", "four"),
            thinks("4", "thought", "a"),
            other(),
            thinks("4", "thought", "b"),
            says("4", "Fourth"),
            ends("4"),
            starts("5"),
            asks("5", "five"),
            says("5", "Fifth"),
            ends("5"),
        ],
    );
    let fourth = [
        &TWO_TURNS[..],
        &["user four", "thought b", "Fourth", "EndTurn"],
        &["user five", "Fifth", "EndTurn"],
    ]
    .concat();
    codex.shows(ONE, &back, &fourth);
    first.compress();
    back.compress();
    codex.shows(ONE, &back, &fourth);

    // Then to a place in the first file. The second one is no part of it any more.
    let again = codex.write(
        ONE,
        Some(AGAIN),
        after(ONE, SECOND),
        &[starts("6"), asks("6", "six"), says("6", "Sixth"), ends("6")],
    );
    let sixth = [&TWO_TURNS[..3], &["user six", "Sixth", "EndTurn"]].concat();
    codex.shows(ONE, &again, &sixth);
    // Or to one in the second.
    let again = codex.write(
        ONE,
        Some(AGAIN),
        after(BACK, THIRD + 8),
        &[starts("6"), asks("6", "six"), says("6", "Sixth"), ends("6")],
    );
    let sixth = [
        &TWO_TURNS[..],
        &["user four", "thought b", "Fourth", "EndTurn"],
        &["user six", "Sixth", "EndTurn"],
    ]
    .concat();
    codex.shows(ONE, &again, &sixth);
}

/// A plain fork shows what it began with. A side conversation keeps that to itself, and a child
/// never shows what its parent knew.
#[test]
fn a_fork_shows_what_it_was_made_from() {
    let codex = Codex::new();
    first_file(&codex);
    let lines = [starts("6"), asks("6", "six"), says("6", "Sixth"), ends("6")];
    let own = ["user six", "Sixth", "EndTurn"];
    let mut meta = after(ONE, THIRD);
    meta["forked_from_id"] = json!(ONE);
    let fork = codex.write(TWO, None, meta.clone(), &lines);
    codex.shows(TWO, &fork, &[&TWO_TURNS[..], &own].concat());
    meta["attached_thread"] = json!(true);
    let side = codex.write(TWO, None, meta, &lines);
    codex.shows(TWO, &side, &own);
    // The user went back in the side conversation.
    let mut meta = after(TWO, THIRD + 1);
    meta["forked_from_id"] = json!(ONE);
    meta["forked_from_ordinal_exclusive"] = json!(THIRD);
    meta["attached_thread"] = json!(true);
    let lines = [starts("7"), asks("7", "seven"), ends("7")];
    codex.prepare(&side, side.lines.len());
    let back = codex.write(TWO, Some(BACK), meta, &lines);
    codex.shows(TWO, &back, &["user seven", "EndTurn"]);
}

#[test]
fn a_child_shows_nothing_of_what_its_parent_knew() {
    let codex = Codex::new();
    let lines = [
        starts("1"),
        asks("1", "for the parent"),
        ends("1"),
        starts("2"),
        asks("2", "for the child"),
        says("2", "Done"),
        ends("2"),
    ];
    let meta = json!({"subagent_history_start_ordinal":4,
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":ONE}}}});
    let child = codex.write(TWO, None, meta, &lines);
    let files = codex.files(TWO);
    let spans = Lineage::default().spans(codex.root.path(), TWO, &files);
    let spans = spans.unwrap();
    assert_eq!(
        (spans.len(), spans[0].first, spans[0].of_child),
        (1, 4, true)
    );
    // Codex prepares none of the parent's.
    let shown = ["user for the child", "Done", "EndTurn"];
    assert_eq!(codex.whole(TWO), shown);
    codex.prepare(&child, child.lines.len());
    codex
        .store
        .execute_batch(
            "DELETE FROM thread_items WHERE rollout_ordinal<4;
             DELETE FROM thread_turns WHERE rollout_ordinal<4;",
        )
        .unwrap();
    assert_eq!(codex.whole(TWO), shown);
    assert_eq!(codex.pages(TWO, 2), shown);
}

/// Such a file begins with all that its parent went through, and for a moment holds nothing else.
#[test]
fn a_child_that_has_only_begun_is_empty() {
    let codex = Codex::new();
    let count = |output: u64| {
        event(json!({"type":"token_count","info":{"total_token_usage":{"output_tokens":output}}}))
    };
    let meta = json!({"subagent_history_start_ordinal":9,
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":ONE}}}});
    let mut lines = vec![
        starts("1"),
        asks("1", "for the parent"),
        count(700),
        ends("1"),
        starts("2"),
        fails("2", "Stopped"),
        starts("3"),
        other(),
    ];
    let own = [starts("4"), says("4", "Working"), count(5), ends("4")];
    let mut shown: Vec<&str> = Vec::new();
    let store = StoreCache::default();
    for (added, words) in [("", &[][..]), ("4", &["Working", "EndTurn"])] {
        if !added.is_empty() {
            lines.extend(own.iter().cloned());
        }
        shown.extend(words);
        let child = codex.write(TWO, None, meta.clone(), &lines);
        for known in [false, true] {
            // Codex goes through the lines of the parent and prepares nothing from them.
            codex.prepare(&child, 0);
            if known {
                codex.prepare(&child, 9);
                codex
                    .store
                    .execute_batch("DELETE FROM thread_items; DELETE FROM thread_turns;")
                    .unwrap();
            }
            let files = codex.files(TWO);
            // Nothing is an answer too. Without one the core would ask the agent.
            let whole = super::super::fallback(
                codex.root.path(),
                TWO,
                Some(files.clone()),
                false,
                &store,
                false,
            );
            let whole = whole.unwrap().unwrap();
            let read: Vec<_> = whole.items.iter().map(words_of).collect();
            assert_eq!(read, shown);
            let output = whole.usage.total.and_then(|total| total.output);
            assert_eq!(output, (!shown.is_empty()).then_some(5));
            let page = codex.page(TWO, u64::MAX, 50, true).items;
            assert_eq!(page.len(), shown.len());
        }
    }
    // The next read begins where the lines of the parent end.
    assert!(store.lineage.start(&codex.files(TWO)[0]) > 0);
}

#[test]
fn copies_in_different_homes_have_their_own_history_start() {
    let store = StoreCache::default();
    for (first, inherited, own) in [(3, "long".repeat(1000), "one"), (2, "short".into(), "two")] {
        let codex = Codex::new();
        let meta = json!({"subagent_history_start_ordinal":first});
        let mut lines = vec![asks("1", &inherited)];
        if first == 3 {
            lines.push(other());
        }
        lines.push(says("2", own));
        codex.write(TWO, None, meta, &lines);
        let read = super::super::fallback(codex.root.path(), TWO, None, false, &store, false);
        let items = read.unwrap().unwrap().items;
        assert_eq!(items.iter().map(words_of).collect::<Vec<_>>(), [own]);
    }
}

/// Codex creates a file a moment before its first line is there, and Arco can look then.
#[test]
fn a_file_is_understood_as_soon_as_its_first_line_is_there() {
    let codex = Codex::new();
    let first = first_file(&codex);
    codex.prepare(&first, first.lines.len());
    let lines = [
        starts("4"),
        asks("4", "four"),
        says("4", "Fourth"),
        ends("4"),
    ];
    let back = codex.write(ONE, Some(BACK), after(ONE, THIRD), &lines);
    let went_back = [&TWO_TURNS[..], &["user four", "Fourth", "EndTurn"]].concat();
    let lines = [
        starts("1"),
        asks("1", "for the parent"),
        ends("1"),
        starts("2"),
        says("2", "Done"),
        ends("2"),
    ];
    let meta = json!({"subagent_history_start_ordinal":4,
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":ONE}}}});
    let child = codex.write(TWO, None, meta, &lines);
    for (id, file, shown) in [
        (ONE, &back, &went_back[..]),
        (TWO, &child, &["Done", "EndTurn"]),
    ] {
        let written = file.bytes();
        for early in [0, written[0].len() / 2] {
            let store = StoreCache::default();
            let read = || -> Vec<String> {
                let root = codex.root.path();
                let read = super::super::fallback(root, id, None, false, &store, false);
                let read = read.unwrap().map(|read| read.items).unwrap_or_default();
                read.iter().map(words_of).collect()
            };
            codex.prepare(file, 0);
            fs::write(&file.path, &written[0][..early]).unwrap();
            read();
            fs::write(&file.path, written.concat()).unwrap();
            assert_eq!(read(), shown, "{early} bytes of {id} at first");
            if id == TWO {
                // Nothing begins with the lines of the parent any more.
                assert!(store.lineage.start(&file.path) > 0);
            }
            codex.prepare(file, file.lines.len());
            assert_eq!(read(), shown, "{early} bytes of {id} at first");
        }
    }
}

#[test]
fn a_whole_first_line_is_read_once_whatever_it_says() {
    let codex = Codex::new();
    let file = codex.write(ONE, None, json!({}), &[]);
    let files = codex.files(ONE);
    for line in [
        file.lines[0].to_string(),
        // Older versions of Codex began with these.
        json!({"id":ONE,"timestamp":"2025-06-01T00:00:00.000Z","instructions":null}).to_string(),
        json!({"type":"message","role":"user","content":[]}).to_string(),
        String::new(),
    ] {
        fs::write(&file.path, format!("{line}\n")).unwrap();
        let lineage = Lineage::default();
        let spans = || lineage.spans(codex.root.path(), ONE, &files);
        let first = spans().unwrap();
        fs::remove_file(&file.path).unwrap();
        assert!(spans().unwrap()[0].is(&first[0]), "{line}");
    }
}

/// The reason why a turn failed has a line of its own, wherever a page begins.
#[test]
fn a_failed_turn_says_why() {
    let codex = Codex::new();
    let lines = [
        starts("1"),
        asks("1", "one"),
        fails("1", "Usage limit reached"),
        starts("2"),
        asks("2", "two"),
        other(),
        fails("2", "Overloaded"),
        starts("3"),
        asks("3", "three"),
        says("3", "Third"),
        ends("3"),
    ];
    let file = codex.write(ONE, None, json!({}), &lines);
    let count = file.lines.len();
    // An item stands right before the end of the first turn, so the reason stands before that.
    let expected = [
        "Error Usage limit reached",
        "user one",
        "Error",
        "user two",
        "Error Overloaded",
        "Error",
        "user three",
        "Third",
        "EndTurn",
    ];
    codex.prepare(&file, count);
    assert_eq!(codex.whole(ONE), expected);
    for limit in 1..=10 {
        assert_eq!(codex.pages(ONE, limit), expected, "pages of {limit}");
    }
    for prepared in 0..count {
        codex.prepare(&file, prepared);
        for limit in [1, 2, 3, 50] {
            let pages = codex.pages(ONE, limit);
            assert_eq!(
                pages, expected,
                "{prepared} lines prepared, pages of {limit}"
            );
        }
    }
    // A fork from before the failure ends there.
    let mut meta = after(ONE, 6);
    meta["forked_from_id"] = json!(ONE);
    codex.prepare(&file, count);
    codex.write(TWO, None, meta, &[]);
    assert_eq!(
        codex.pages(TWO, 50),
        [&expected[..3], &["user two"]].concat()
    );
}

/// A step shows at once, and what a tool returned when the reader opens it.
#[test]
fn a_page_leaves_out_the_long_result_of_a_tool() {
    let codex = Codex::new();
    let long = "word ".repeat(INLINE_OUTPUT_BYTES);
    let lines = [
        starts("1"),
        asks("1", "one"),
        calls("1", "short", "a few words"),
        calls("1", "long", "earlier result"),
        calls("1", "long", &long),
        ends("1"),
    ];
    let file = codex.write(ONE, None, json!({}), &lines);
    // The longer result can also replace a row that Codex has already prepared.
    for prepared in [0, file.lines.len() - 2, file.lines.len()] {
        codex.prepare(&file, prepared);
        let page = codex.page(ONE, u64::MAX, 50, true);
        let tools: Vec<_> = page
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::ToolCall(tool) => Some((item.ordinal, tool)),
                _ => None,
            })
            .collect();
        let [(_, short), (at, brief)] = tools.as_slice() else {
            panic!("{tools:?}")
        };
        assert!(
            matches!(&short.content[..], [ToolContent::Text { text }] if text == "a few words")
        );
        assert_eq!(brief.title, "files: read");
        assert_eq!(brief.input, Some(json!({"path":"a.txt"})));
        assert_eq!(brief.output, None);
        assert!(matches!(
            &brief.content[..],
            [ToolContent::Terminal { command: None, output, output_deferred: Some(true), .. }]
                if output.is_empty()
        ));
        // The client asks for the item at this place.
        let full = codex.page(ONE, at + 1, 1, false);
        assert_eq!(full.items[0].ordinal, *at);
        let ItemKind::ToolCall(tool) = &full.items[0].kind else {
            panic!("{full:?}")
        };
        assert!(matches!(&tool.content[..], [ToolContent::Text { text }] if *text == long));
        let kept = crate::transcript::page::page_item(&full.items[0]);
        assert_eq!(kept.kind, ItemKind::ToolCall((*brief).clone()));
    }
}

/// What a tool returns after the user stopped a turn still belongs to that turn.
#[test]
fn an_item_that_comes_late_adds_no_second_end() {
    let codex = Codex::new();
    let lines = [
        starts("1"),
        asks("1", "one"),
        ends("1"),
        calls("1", "late", "text"),
    ];
    let file = codex.write(ONE, None, json!({}), &lines);
    let expected = ["user one", "EndTurn", "files: read Completed"];
    codex.shows(ONE, &file, &expected);
}

/// The text of a picture holds all of it. Codex saves it as a file too, and that is what shows.
#[test]
fn a_generated_picture_shows_from_its_file() {
    let codex = Codex::new();
    let saved = |folder: &str, id: &str| {
        let folder = codex.root.path().join("generated_images").join(folder);
        folder.join(format!("{id}.png"))
    };
    let store = |file: &str, line: i64, id: &str, status: &str, path: Option<PathBuf>| {
        let item = format!(
            r#"{{"type":"imageGeneration","id":"{id}","status":"{status}","revisedPrompt":"a cat","result":"{}","failure":null,"savedPath":{}}}"#,
            // One that Codex could not make has none.
            "A".repeat(if path.is_some() { 20_000 } else { 0 }),
            json!(path)
        );
        codex
            .store
            .execute(
                "INSERT INTO thread_items VALUES (?1,'1',?2,?3,1000,?4,'imageGeneration',?3,NULL,1)",
                rusqlite::params![file, id, line, item],
            )
            .unwrap();
    };
    let file = codex.write(ONE, None, json!({}), &[starts("1"), asks("1", "one")]);
    codex.prepare(&file, file.lines.len());
    let back = codex.write(ONE, Some(BACK), after(ONE, 9), &[starts("2")]);
    codex.prepare(&back, back.lines.len());
    // One is where Codex puts it, one was moved, one belongs to a later file of the conversation.
    let elsewhere = codex.root.path().join("elsewhere.png");
    store(
        ONE,
        3,
        "there",
        "completed",
        Some("nobody reads this".into()),
    );
    store(ONE, 4, "moved", "completed", Some(elsewhere.clone()));
    store(ONE, 5, "refused", "failed", None);
    store(ONE, 6, "../there", "completed", Some(elsewhere.clone()));
    store(
        BACK,
        12,
        "later",
        "completed",
        Some("nobody reads this".into()),
    );
    for id in ["there", "later"] {
        fs::create_dir_all(saved(ONE, id).parent().unwrap()).unwrap();
        fs::write(saved(ONE, id), "picture").unwrap();
    }
    let expected = [
        ("there", Some(saved(ONE, "there"))),
        ("moved", Some(elsewhere.clone())),
        ("refused", None),
        ("../there", Some(elsewhere)),
        ("later", Some(saved(ONE, "later"))),
    ];
    let page = codex.page(ONE, u64::MAX, 50, true).items;
    let whole = fallback(codex.root.path(), ONE, None, false);
    let whole = whole.unwrap().unwrap().items;
    let page = page.iter().map(|item| (&item.id, &item.kind));
    let whole = whole.iter().map(|item| (&item.id, &item.kind));
    for items in [page.collect::<Vec<_>>(), whole.collect()] {
        let shown = items.iter().filter_map(|(id, kind)| match kind {
            ItemKind::ToolCall(tool) => {
                assert!(format!("{tool:?}").len() < 1000, "no picture in the text");
                let place = tool
                    .locations
                    .first()
                    .map(|place| place.path.clone().into());
                Some((id.as_str(), place))
            }
            _ => None,
        });
        assert_eq!(shown.collect::<Vec<_>>(), expected);
    }
}

#[test]
fn a_search_finds_what_a_conversation_shows() {
    let codex = Codex::new();
    let first = first_file(&codex);
    codex.prepare(&first, first.lines.len());
    let lines = [
        starts("4"),
        asks("4", "four"),
        says("4", "Fourth"),
        ends("4"),
    ];
    let back = codex.write(ONE, Some(BACK), after(ONE, THIRD), &lines);
    let cache = ProjectionCache::default();
    let store = StoreCache::default();
    for prepared in 0..=back.lines.len() {
        codex.prepare(&back, prepared);
        let files = codex.files(ONE);
        let find = |text: &str| -> Vec<String> {
            let found = cache.find(codex.root.path(), ONE, &files, &store, text);
            let found = found.unwrap().unwrap().matches;
            found.into_iter().map(|found| found.item_id).collect()
        };
        for _ in 0..2 {
            assert_eq!(find("second"), ["a-Second"]);
            assert_eq!(find("third"), [""; 0], "taken back");
            assert_eq!(find("four"), ["u-four", "a-Fourth"], "{prepared} prepared");
        }
    }
    // The file grows, and Codex has not prepared the new line yet.
    let more = [&lines[..], &[asks("5", "fourteen")]].concat();
    codex.write(ONE, Some(BACK), after(ONE, THIRD), &more);
    let files = codex.files(ONE);
    let found = cache.find(codex.root.path(), ONE, &files, &store, "fourteen");
    assert_eq!(found.unwrap().unwrap().matches.len(), 1);
}

/// Codex keeps the items of a later file under another id. That is no other conversation.
#[test]
fn a_later_file_is_no_conversation_of_its_own() {
    let codex = Codex::new();
    let first = first_file(&codex);
    codex.prepare(&first, first.lines.len());
    let list = || -> Vec<(String, String)> {
        let found = inventory(codex.root.path(), false).unwrap();
        assert!(found.errors.is_empty(), "{:?}", found.errors);
        let mut found: Vec<_> = found.files.into_iter().collect();
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        found
            .into_iter()
            .map(|(id, file)| (id, file.mark))
            .collect()
    };
    let before = list();
    assert_eq!(before.len(), 1);
    let lines = [
        starts("4"),
        asks("4", "four"),
        says("4", "Fourth"),
        ends("4"),
    ];
    let back = codex.write(ONE, Some(BACK), after(ONE, THIRD), &lines);
    let mut marks = vec![before[0].1.clone()];
    for prepared in 0..=back.lines.len() {
        codex.prepare(&back, prepared);
        let found = list();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, ONE);
        // The index reads it again whenever Codex got further.
        assert!(!marks.contains(&found[0].1), "{prepared} prepared");
        marks.push(found[0].1.clone());
    }
    // Without its file nobody knows whose it is.
    fs::remove_file(&back.path).unwrap();
    assert_eq!(list().len(), 2);
}

#[test]
fn usage_goes_on_from_the_file_before() {
    let codex = Codex::new();
    let count = |output: u64| {
        event(json!({"type":"token_count","info":{"total_token_usage":{"output_tokens":output}}}))
    };
    let lines = [
        starts("1"),
        asks("1", "one"),
        count(100),
        ends("1"),
        starts("2"),
        asks("2", "two"),
        count(200),
        ends("2"),
    ];
    let first = codex.write(ONE, None, json!({}), &lines);
    let used = || {
        let store = StoreCache::default();
        let used = super::super::usage(codex.root.path(), ONE, None, false, &store).unwrap();
        let whole = fallback(codex.root.path(), ONE, None, false);
        assert_eq!(whole.unwrap().unwrap().usage, used);
        used.total.unwrap().output
    };
    // The last token count can precede the first line not yet in the store.
    for prepared in [first.lines.len() - 1, first.lines.len()] {
        codex.prepare(&first, prepared);
        assert_eq!(used(), Some(200));
    }
    // Going back takes the count along, and it is what it was at that place.
    codex.write(ONE, Some(BACK), after(ONE, 5), &[]);
    assert_eq!(used(), Some(100));
    let lines = [starts("3"), asks("3", "three"), count(130), ends("3")];
    codex.write(ONE, Some(BACK), after(ONE, 5), &lines);
    assert_eq!(used(), Some(130));
}

#[test]
fn a_prepared_turn_does_not_hide_an_earlier_parent_message() {
    let codex = Codex::new();
    codex
        .store
        .execute_batch("ALTER TABLE thread_turns ADD COLUMN rollout_byte_offset INTEGER")
        .unwrap();
    let meta = json!({"source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}},
        "subagent_history_start_ordinal":2});
    let letter = json!({"type":"response_item","payload":{"type":"agent_message","id":"note",
        "author":"/root","recipient":"/root/a","content":[{"type":"input_text","text":"Check this"}]}});
    let lines = [other(), letter, starts("1"), says("1", "Done"), ends("1")];
    let file = codex.write(ONE, None, meta, &lines);
    codex.prepare(&file, file.lines.len());
    let offset: usize = file.bytes()[..3].iter().map(Vec::len).sum();
    codex
        .store
        .execute("UPDATE thread_turns SET rollout_byte_offset=?1", [offset])
        .unwrap();
    assert_eq!(codex.whole(ONE), ["mail Check this", "Done", "EndTurn"]);
}

/// What the user wrote to a child stays in a copy of it.
#[test]
fn a_copy_of_a_child_keeps_the_messages_from_its_mailbox() {
    let codex = Codex::new();
    let letter = |text: &str| {
        json!({"type":"response_item","payload":{"type":"agent_message","id":text,
            "author":"/root","recipient":"/root/a","content":[{"type":"input_text","text":text}]}})
    };
    let lines = [
        starts("1"),
        says("1", "Working"),
        letter("Look here"),
        says("1", "Done"),
        ends("1"),
        letter("Too late"),
    ];
    let meta = json!({"source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}});
    let child = codex.write(ONE, None, meta, &lines);
    let own = ["Working", "mail Look here", "Done", "EndTurn"];
    codex.prepare(&child, child.lines.len());
    assert_eq!(codex.whole(ONE), [&own[..], &["mail Too late"]].concat());
    let mut meta = after(ONE, 6);
    meta["forked_from_id"] = json!(ONE);
    let lines = [starts("2"), asks("2", "go on"), ends("2")];
    let copy = codex.write(TWO, None, meta, &lines);
    codex.prepare(&copy, copy.lines.len());
    let expected = [&own[..], &["user go on", "EndTurn"]].concat();
    assert_eq!(codex.whole(TWO), expected);
    // They come on top of what a page may hold.
    let page = codex.page(TWO, u64::MAX, 50, true);
    let page: Vec<_> = page.items.iter().map(|item| words(&item.kind)).collect();
    assert_eq!(page, expected);
}

/// What opening a child costs whose file begins with a long history of its parent: the first time,
/// and again after it has grown. It prints sizes and times.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn large_children_timing() {
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let conn = open_readonly(&databases(&root).unwrap().history.unwrap()).unwrap();
    let found = super::super::inventory(&root, false, &StoreCache::default()).unwrap();
    let mut files: Vec<_> = found
        .files
        .into_iter()
        .filter_map(|(id, file)| Some((file.paths.last()?.metadata().ok()?.len(), id, file.paths)))
        .collect();
    files.sort_by_key(|(length, ..)| std::cmp::Reverse(*length));
    let mut shown = 0;
    for (length, id, files) in files {
        let store = StoreCache::default();
        let time = |run: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1000.
        };
        let mut spans = Vec::new();
        let head = time(&mut || spans = store.lineage.spans(&root, &id, &files).unwrap());
        let span = spans.last().unwrap();
        if span.first < 2
            || !span.of_child
            || files.last().unwrap().extension() != Some("jsonl".as_ref())
        {
            continue;
        }
        let path = span.path.clone().unwrap();
        // As if Codex had prepared nothing of it yet.
        let mut from = 0;
        let mut read = || {
            let (_, start) = Rest::read(&conn, &path, from, span, None).unwrap();
            from = start.unwrap_or_default();
        };
        let (rest, again) = (time(&mut read), time(&mut read));
        let mut log = || {
            store.log(std::slice::from_ref(span)).unwrap();
        };
        let (usage, usage_again) = (time(&mut log), time(&mut log));
        println!(
            "{:.1} MB, first line {}: head {head:.2}, rest {rest:.1} then {again:.2}, usage {usage:.1} then {usage_again:.2} ms",
            length as f64 / 1e6,
            span.first
        );
        shown += 1;
        if shown == 6 {
            break;
        }
    }
}

/// What a reader sees of an item, by names of its parts.
fn facts(item: &ItemDraft) -> Vec<(&'static str, String)> {
    let text = |value: &dyn std::fmt::Debug| format!("{value:?}");
    let mut facts = vec![("turn", text(&item.turn_id))];
    match &item.kind {
        ItemKind::UserMessage { content, .. } => facts.push(("message", text(content))),
        ItemKind::AgentMessage { text, .. } => facts.push(("answer", text.clone())),
        ItemKind::Reasoning { text, .. } => facts.push(("thought", text.clone())),
        ItemKind::ToolCall(tool) => {
            let mut input = tool.input.clone();
            // A store and a file round it in another way.
            if let Some(input) = input.as_mut().and_then(Value::as_object_mut) {
                input.remove("completedAtMs");
            }
            facts.extend([
                ("title", tool.title.clone()),
                ("name", text(&tool.name)),
                ("status", text(&tool.status)),
                ("content", text(&tool.content)),
                ("locations", text(&tool.locations)),
                ("input", text(&input)),
                ("output", text(&tool.output)),
            ]);
        }
        other => facts.push(("other", text(other))),
    }
    facts
}

/// Compares every conversation of a real folder in three ways: read at once, page by page, and
/// from its files alone. It only reads, and prints no words of them.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn real_conversations_read_alike() {
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let most: usize = std::env::var("ARCO_PERF_COUNT").map_or(200, |n| n.parse().unwrap());
    let store = StoreCache::default();
    let found = super::super::inventory(&root, false, &store).unwrap();
    let mut files: Vec<_> = found.files.into_iter().collect();
    files.sort_by_key(|(id, file)| (std::cmp::Reverse(file.paths.len()), id.clone()));
    let later = files
        .iter()
        .filter(|(_, file)| file.paths.len() > 1)
        .count();
    // All that have several files, and some of the others.
    let step = (files.len() - later).div_ceil(most.max(1));
    let (chains, others) = files.split_at(later);
    let sample = chains.iter().chain(others.iter().step_by(step));
    let (mut read, mut items, mut printed) = (0, 0, 0);
    let mut unlike: std::collections::BTreeMap<String, usize> = Default::default();
    for (id, file) in sample {
        let paths = Some(file.paths.clone());
        let whole = super::super::fallback(&root, id, paths, false, &store, false).unwrap();
        let Some(whole) = whole.map(|whole| whole.items) else {
            continue;
        };
        let cache = ProjectionCache::default();
        let mut paged: Vec<ItemDraft> = Vec::new();
        let mut before = u64::MAX;
        loop {
            let place = (before, 200);
            let page = cache.page(&root, (id, true), &file.paths, &store, place, false);
            let page = page.unwrap().unwrap();
            let Some(first) = page.items.first() else {
                break;
            };
            assert!(first.ordinal < before);
            before = first.ordinal;
            let items = page.items.into_iter().map(|item| ItemDraft {
                id: item.id,
                ts: item.ts,
                turn_id: item.turn_id,
                kind: item.kind,
            });
            paged.splice(0..0, items);
            if !page.has_more {
                break;
            }
        }
        let spans = store.lineage.spans(&root, id, &file.paths).unwrap();
        let alone = super::super::read_rollouts(&spans, id).unwrap().items;
        read += 1;
        items += whole.len();
        let mut note = |what: String| *unlike.entry(what).or_default() += 1;
        let ids = |items: &[ItemDraft]| -> Vec<String> {
            items.iter().map(|item| item.id.clone()).collect()
        };
        let (one, two) = (ids(&whole), ids(&paged));
        if one != two {
            note("pages: other items or another order".into());
            let at = one.iter().zip(&two).take_while(|(a, b)| a == b).count();
            let kind = |items: &[ItemDraft]| {
                let item = items.get(at);
                item.map(|item| {
                    format!("{:?}", item.kind)
                        .chars()
                        .take(12)
                        .collect::<String>()
                })
            };
            println!(
                "{}: {} and {} items, unlike from {at}: {:?} and {:?}, the first is {} there",
                &id[..13],
                one.len(),
                two.len(),
                kind(&whole),
                kind(&paged),
                one.get(at)
                    .map_or(0, |id| two.iter().filter(|other| *other == id).count())
            );
        }
        let by_id = |items: &[ItemDraft]| -> HashMap<String, ItemDraft> {
            let items = items.iter().cloned();
            items.map(|item| (item.id.clone(), item)).collect()
        };
        for (way, items) in [("pages", by_id(&paged)), ("files alone", by_id(&alone))] {
            for item in &whole {
                let kind = match &item.kind {
                    ItemKind::ToolCall(tool) => format!("{:?} step", tool.kind),
                    kind => format!("{kind:?}")
                        .split([' ', '{', '('])
                        .next()
                        .unwrap()
                        .into(),
                };
                let Some(other) = items.get(&item.id) else {
                    note(format!("{way}: no {kind}"));
                    continue;
                };
                for ((name, one), (_, two)) in facts(item).iter().zip(&facts(other)) {
                    // Codex and Arco hide secrets in different words.
                    let hidden = [one, two].iter().any(|text| {
                        text.contains("[REDACTED_SECRET]") || text.contains("<redacted>")
                    });
                    if one != two && hidden {
                        note(format!("{way}: {kind}, {name}, with something hidden"));
                    } else if one != two {
                        if *name == "content" && kind.starts_with("Edit") && printed < 6 {
                            printed += 1;
                            println!("an edit: {} and {} characters", one.len(), two.len());
                        }
                        note(format!("{way}: {kind}, {name}"));
                    }
                }
            }
            let known: HashSet<_> = whole.iter().map(|item| &item.id).collect();
            for _ in items.keys().filter(|id| !known.contains(id)) {
                note(format!("{way}: one more"));
            }
        }
    }
    println!("{read} conversations, {later} of several files, {items} items");
    for (what, count) in &unlike {
        println!("{count:7} {what}");
    }
    assert!(!unlike.keys().any(|what| what.starts_with("pages")));
}

/// One core sees everything that happens to a conversation, and each time its pages are what a
/// whole read gives.
#[test]
fn numbered_pages_follow_a_conversation() {
    let codex = Codex::new();
    let paged = outline::Paged::default();
    let check = |id: &str, when: &str| {
        assert!(paged.is_like_whole(codex.root.path(), id, 3), "{when}");
    };
    let lines = [
        starts("1"),
        asks("1", "one"),
        thinks("1", "same", "a"),
        calls("1", "call", &"word ".repeat(INLINE_OUTPUT_BYTES)),
        fails("1", "Overloaded"),
        starts("2"),
        asks("2", "two"),
        // It takes the place of the one before.
        thinks("2", "same", "b"),
        runs("2", "command", &["bash", "-c", "echo a b"]),
        says("2", "Second"),
        ends("2"),
    ];
    // The file grows, and Codex prepares its items sooner or later.
    for count in 2..=lines.len() {
        let file = codex.write(ONE, None, json!({}), &lines[..count]);
        for prepared in [0, count - 1, count + 1] {
            codex.prepare(&file, prepared);
            check(ONE, &format!("{prepared} of {count} lines prepared"));
        }
    }
    // Codex has prepared an item again, with other words of the same length.
    codex
        .store
        .execute_batch(
            "UPDATE thread_items SET item_json=replace(item_json,'Second','sEcond');
             UPDATE thread_history_projection_state SET items_revision=hex(randomblob(16));",
        )
        .unwrap();
    check(ONE, "another form");
    // An older one did not note where turns ended.
    codex
        .store
        .execute_batch("UPDATE thread_turns SET rollout_end_ordinal=NULL")
        .unwrap();
    check(ONE, "no ends");
    let back = codex.write(
        ONE,
        Some(BACK),
        after(ONE, 6),
        &[starts("3"), asks("3", "three"), says("3", "Third")],
    );
    for prepared in 0..=back.lines.len() {
        codex.prepare(&back, prepared);
        check(ONE, &format!("went back, {prepared} lines prepared"));
    }
    // The history is written anew under the same names.
    let file = codex.write(ONE, None, json!({}), &lines[5..]);
    codex.prepare(&file, file.lines.len());
    check(ONE, "written anew");
    fs::remove_file(&back.path).unwrap();
    check(ONE, "one file less");
}

/// Going back page by page looks at all rows of a conversation once, until somebody writes.
#[test]
fn pages_of_an_unchanged_store_count_its_rows_once() {
    const TURNS: usize = 300;
    for wal in [false, true] {
        let codex = Codex::new();
        if wal {
            let mode = "PRAGMA journal_mode=WAL";
            let mode = codex
                .store
                .query_row(mode, [], |row| row.get::<_, String>(0));
            assert_eq!(mode.unwrap(), "wal");
        }
        let lines = (0..TURNS).flat_map(|turn| {
            let id = turn.to_string();
            let (question, answer) = (format!("question {turn:03}"), format!("answer {turn:03}"));
            [
                starts(&id),
                asks(&id, &question),
                says(&id, &answer),
                ends(&id),
            ]
        });
        let file = codex.write(ONE, None, json!({}), &lines.collect::<Vec<_>>());
        codex.store.execute_batch("BEGIN").unwrap();
        codex.prepare(&file, file.lines.len());
        codex.store.execute_batch("COMMIT").unwrap();

        let root = codex.root.path();
        // Without a creation time a closed store has no version to rely on.
        let info = fs::metadata(root.join("thread_history_1.sqlite")).unwrap();
        let known = wal || info.created().is_ok();
        let files = codex.files(ONE);
        let (cache, store) = (ProjectionCache::default(), StoreCache::default());
        let shown = |id: &str, kind: &ItemKind| match kind {
            ItemKind::AgentMessage { text, .. } => text.clone(),
            _ => id.to_owned(),
        };
        // The items, and the steps that SQLite took for each page to look at the state.
        let go_back = || {
            let (mut items, mut steps) = (Vec::new(), Vec::new());
            let mut before = u64::MAX;
            loop {
                super::super::outline::STEPS.set(0);
                let at = PageAt {
                    before,
                    limit: 50,
                    defer: true,
                    open: true,
                };
                let page = cache.numbered_page(root, (ONE, true), &files, &store, at);
                let page = page.unwrap().unwrap();
                steps.push(super::super::outline::STEPS.get());
                before = page.items[0].ordinal;
                let earlier = page.items.iter().map(|item| shown(&item.id, &item.kind));
                items.splice(0..0, earlier);
                if !page.has_more {
                    break;
                }
            }
            let whole = fallback(root, ONE, None, false).unwrap().unwrap().items;
            let whole: Vec<_> = whole.iter().map(|i| shown(&i.id, &i.kind)).collect();
            assert_eq!(items, whole, "wal: {wal}");
            (items, steps)
        };

        let (first, steps) = go_back();
        assert_eq!((first.len(), steps.len()), (3 * TURNS, 18));
        println!("wal: {wal}, steps of each page: {steps:?}");
        assert!(steps[0] > 3 * TURNS as i32);
        assert!(!known || steps[1..].iter().all(|steps| *steps == 0));

        // Other words of the same length.
        codex
            .store
            .execute_batch(
                "UPDATE thread_items SET item_json=replace(item_json,'answer 007','aNswer 007');
                 UPDATE thread_history_projection_state SET items_revision=hex(randomblob(16));",
            )
            .unwrap();
        let (changed, steps) = go_back();
        assert!(changed.contains(&"aNswer 007".to_owned()));
        assert!(steps[0] > 0, "a commit is looked at");
        assert!(!known || steps[1..].iter().all(|steps| *steps == 0));

        // A change that Codex takes back was never there.
        codex
            .store
            .execute_batch("BEGIN; DELETE FROM thread_items; DELETE FROM thread_turns; ROLLBACK;")
            .unwrap();
        let (same, steps) = go_back();
        assert_eq!(same, changed);
        assert!(!wal || steps.iter().all(|steps| *steps == 0));

        // Fewer items, although the revision stays.
        codex
            .store
            .execute_batch("UPDATE thread_turns SET rollout_end_ordinal=NULL")
            .unwrap();
        let (fewer, steps) = go_back();
        assert!(fewer.len() < changed.len() && steps[0] > 0);
    }
}

/// The ledger can have the line of an item instead of its number. Only what came later tells.
#[test]
fn a_noted_line_is_told_from_a_number_by_the_time_of_what_follows() {
    let codex = Codex::new();
    let lines = [
        starts("1"),
        asks("1", "one"),
        says("1", "First"),
        ends("1"),
        starts("2"),
        asks("2", "two"),
        says("2", "Second"),
        says("2", "More"),
        ends("2"),
    ];
    let file = codex.write(ONE, None, json!({}), &lines);
    codex.prepare(&file, file.lines.len());
    let files = codex.files(ONE);
    let number = |place: u64, noted: i64| {
        let (cache, store) = (ProjectionCache::default(), StoreCache::default());
        let who = (ONE, true);
        let number = cache.number_of_line(codex.root.path(), who, &files, &store, (place, noted));
        number.unwrap()
    };
    // The first turn ends on line 4 with the third item, and the next item is from second 1.
    assert_eq!(number(6, 500), Some(4));
    assert_eq!(number(6, 1500), None, "the next one was there already");
    assert_eq!(number(7, 500), None, "no item stands on line 5");
    // Everything belongs to it either way.
    assert_eq!(number(11, 500), None);
    codex
        .store
        .execute_batch("UPDATE thread_items SET created_at_ms=NULL")
        .unwrap();
    assert_eq!(number(6, 500), None, "without a time nothing tells");
}
