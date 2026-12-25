use super::*;

fn started(rows: &Rows) -> Follower {
    let (transcript, follower) = Follower::start(rows.text().as_bytes()).unwrap();
    assert_eq!(transcript.items, rows.read().items);
    assert_eq!(transcript.usage, rows.read().usage);
    follower.expect("later records can be told apart")
}

/// What the index would take from an item: nothing of one that only stands for its time.
fn whole(item: &ItemDraft) -> bool {
    match &item.kind {
        ItemKind::Reasoning { text, .. } => !text.is_empty(),
        ItemKind::ToolCall(tool) => tool.input.is_some(),
        _ => true,
    }
}

#[test]
fn new_records_give_what_a_full_read_changes() {
    let mut rows = Rows::new();
    rows.said("first");
    let mut follower = started(&rows);
    let mut seed = 7_u32;
    let mut random = move |below: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % below
    };
    let mut open: Vec<(String, &str)> = Vec::new();
    let mut ended = false;
    let (mut length, mut before) = (rows.text().len(), rows.read());
    for step in 0..250 {
        for _ in 0..=random(2) {
            match random(12) {
                0..=3 if !open.is_empty() => {
                    let (id, name) = open.remove(random(open.len() as u32) as usize);
                    let failed = random(4) == 0;
                    rows.result(&id, name, "done", failed, Value::Null);
                }
                0..=5 => {
                    let mut blocks = vec![text("next")];
                    for part in 0..random(4) {
                        let id = format!("job-{step}-{part}-{}", rows.0.len());
                        let name = ["bash", "read", "mcp__kettu__browser"][random(3) as usize];
                        blocks.push(call(&id, name, json!({"command":"test","path":"a.png"})));
                        open.push((id, name));
                    }
                    let stop = ["toolUse", "toolUse", "stop", "aborted", "error"];
                    let stop = stop[random(5) as usize];
                    rows.reply(Value::Array(blocks), stop);
                    ended = stop != "toolUse";
                }
                // While a turn runs this steers it. Otherwise nothing waits for a result any more.
                6 | 7 => {
                    rows.said("more");
                    if std::mem::take(&mut ended) {
                        open.clear();
                    }
                }
                8 => {
                    rows.add("compaction", json!({"tokensBefore":9,"usage":{"input":4}}));
                }
                9 => {
                    let shown = random(2) == 0;
                    rows.add(
                        "custom_message",
                        json!({"display":shown,"content":"a note"}),
                    );
                }
                10 => {
                    let message =
                        json!({"role":"bashExecution","command":"ls","output":"a","exitCode":0});
                    rows.add("message", json!({"message":message}));
                }
                _ => {
                    rows.add("model_change", json!({"modelId":"m-2"}));
                }
            }
        }
        let text = rows.text();
        let (added, next) = follower
            .read(&text.as_bytes()[length..])
            .unwrap()
            .expect("the records follow each other");
        follower = next.expect("little is open");
        let full = transcript(text.as_bytes()).unwrap();
        assert_eq!(added.usage, full.usage, "step {step}");
        for item in added.items.iter().filter(|item| whole(item)) {
            assert!(full.items.contains(item), "step {step}: {item:?}");
        }
        for item in full
            .items
            .iter()
            .filter(|item| !before.items.contains(item))
        {
            let given = added.items.iter().find(|given| given.id == item.id);
            let given = given.unwrap_or_else(|| panic!("step {step} left out {item:?}"));
            // The place of a running tool is enough. Its result comes later.
            let place = matches!(&given.kind, ItemKind::ToolCall(_)) && !whole(given);
            assert!(given == item || place, "step {step}: {item:?}");
        }
        let order = |id: &str| full.items.iter().position(|item| item.id == id);
        let places: Vec<_> = added.items.iter().map(|item| order(&item.id)).collect();
        assert!(places.is_sorted(), "step {step}: {places:?}");
        (length, before) = (text.len(), full);
    }
}

#[test]
fn a_command_is_given_again_until_its_end_is_known() {
    let mut rows = Rows::new();
    rows.said("run it");
    rows.reply(
        json!([call("job", "bash", json!({"command":"codex exec go"}))]),
        "toolUse",
    );
    let follower = started(&rows);
    let mut length = rows.text().len();
    let mut read = |rows: &Rows, follower: Follower| {
        let text = rows.text();
        let (transcript, next) = follower.read(&text.as_bytes()[length..]).unwrap().unwrap();
        length = text.len();
        let commands = transcript.items.iter();
        let commands = commands.filter(|item| item.id == "tool:job").count();
        (commands, next.unwrap())
    };
    rows.result("job", "bash", "ok", false, Value::Null);
    let (commands, follower) = read(&rows, follower);
    assert_eq!(commands, 1, "the result");
    rows.add("model_change", json!({"modelId":"m-2"}));
    let (commands, follower) = read(&rows, follower);
    assert_eq!(commands, 1, "it lasts until the session's newest record");
    rows.reply(json!([text("done")]), "stop");
    let (commands, follower) = read(&rows, follower);
    assert_eq!(commands, 1, "the reply ends it");
    rows.said("thanks");
    let (commands, _) = read(&rows, follower);
    assert_eq!(commands, 0);
}

#[test]
fn a_result_with_a_picture_is_not_kept() {
    let mut rows = Rows::new();
    rows.said("look");
    rows.reply(
        json!([call("see", "read", json!({"path":"a.png"}))]),
        "toolUse",
    );
    let follower = started(&rows);
    let length = rows.text().len();
    let data = "A".repeat(2 * 1024 * 1024);
    let content = json!([{"type":"image","mimeType":"image/png","data":data}]);
    let message =
        json!({"role":"toolResult","toolCallId":"see","toolName":"read","content":content});
    rows.add("message", json!({"message":message}));
    let text = rows.text();
    let (transcript, follower) = follower.read(&text.as_bytes()[length..]).unwrap().unwrap();
    assert!(transcript.items.iter().any(whole));
    let follower = follower.expect("a picture does not count as open");
    let (transcript, _) = follower.read(b"").unwrap().unwrap();
    assert!(!transcript.items.iter().any(whole));

    let text = "x".repeat(9 * 1024 * 1024);
    let write = call("write", "write", json!({"path":"a.txt","content":text}));
    rows.reply(json!([write]), "toolUse");
    let (_, follower) = Follower::start(rows.text().as_bytes()).unwrap();
    assert!(follower.is_none(), "a running call keeps all of its input");
    let mut rows = Rows::new();
    rows.said("go");
    rows.reply(json!([]), "error");
    rows.0[2]["message"]["errorMessage"] = json!("x".repeat(9 * 1024 * 1024));
    let (_, follower) = Follower::start(rows.text().as_bytes()).unwrap();
    assert!(follower.is_none(), "so does an error that ended the turn");
}

#[test]
fn a_branch_and_a_file_that_was_left_there_are_read_from_the_start() {
    let mut rows = Rows::new();
    let first = rows.said("first");
    rows.reply(json!([text("one")]), "stop");
    let length = rows.text().len();
    let follower = started(&rows);
    let message = json!({"role":"user","content":"instead","timestamp":AT + 9});
    rows.under(Some(&first), "message", json!({"message":message}));
    let text = rows.text();
    assert!(follower.read(&text.as_bytes()[length..]).unwrap().is_none());
    // A read of the whole file follows the new branch.
    let follower = started(&rows);
    rows.reply(json!([super::text("two")]), "stop");
    let more = rows.text();
    let (transcript, _) = follower
        .read(&more.as_bytes()[text.len()..])
        .unwrap()
        .unwrap();
    assert_eq!(transcript.usage, rows.read().usage);
}

#[test]
fn whatever_belongs_to_an_older_item_is_refused() {
    let mut rows = Rows::new();
    rows.said("first");
    rows.reply(
        json!([call("job", "bash", json!({"command":"test"}))]),
        "toolUse",
    );
    rows.result("job", "bash", "ok", false, Value::Null);
    let said = rows.0[1]["message"].clone();
    let result = rows.0[3]["message"].clone();
    let again = json!({"role":"assistant","content":[call("job","bash",json!({}))]});
    let row = |id: &str, message: &Value| {
        let row = json!({"id":id,"parentId":"e3","message":message}).to_string();
        format!("{{\"type\":\"message\",{}\n", &row[1..])
    };
    for (added, why) in [
        (
            row("e1", &json!({"role":"user","content":"x"})),
            "the id of an older record",
        ),
        (row("e4", &said), "the time of an older message"),
        (row("e4", &result), "a second result"),
        (row("e4", &again), "the id of an older call"),
        (
            row("e4", &again).trim_end().into(),
            "a line without its end",
        ),
        ("nothing\n".into(), "a line that is no record"),
    ] {
        let read = started(&rows).read(added.as_bytes()).unwrap();
        assert!(read.is_none(), "{why}");
    }
    // The same call id and the same time as something that is still open, or beside it.
    let mut rows = Rows::new();
    rows.said("first");
    rows.reply(
        json!([call("one", "bash", json!({"command":"codex exec a"}))]),
        "toolUse",
    );
    rows.result("one", "bash", "ok", false, Value::Null);
    rows.reply(json!([text("between")]), "toolUse");
    rows.reply(json!([call("one", "read", json!({"path":"a"}))]), "toolUse");
    let (_, follower) = Follower::start(rows.text().as_bytes()).unwrap();
    assert!(follower.is_none(), "two calls with one id");
    let mut rows = Rows::new();
    rows.said("first");
    rows.reply(
        json!([call("one", "bash", json!({"command":"codex exec a"}))]),
        "toolUse",
    );
    rows.reply(json!([text("an answer")]), "toolUse");
    let mut thought = rows.0[3]["message"].clone();
    thought["content"] = json!([{"type":"thinking","thinking":"a thought"}]);
    let length = rows.text().len();
    let follower = started(&rows);
    rows.add("message", json!({"message":thought}));
    let read = follower.read(&rows.text().as_bytes()[length..]).unwrap();
    assert!(read.is_none(), "it takes the place of an answer");
    let cancelled = arco_agent_api::blocking::Cancellation::default();
    cancelled.cancel();
    let follower = started(&rows);
    assert!(cancelled.scope(|| follower.read(b"{}\n")).is_err());
}

#[test]
fn the_entry_in_the_list_grows_with_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("time_one.jsonl");
    let mut rows = Rows::new();
    rows.said("first");
    rows.reply(json!([text("one")]), "stop");
    fs::write(&path, rows.text()).unwrap();
    let before = record(&path, "one").unwrap().unwrap();
    let bytes = rows.text();
    let same = Follower::record(&path, "one", bytes.as_bytes()).unwrap();
    assert_eq!(json!(same.as_ref().map(entry)), json!(entry(&before)));
    for step in 0..3 {
        let length = rows.text().len();
        match step {
            0 => rows.said("second"),
            // Its id and time stand behind the text.
            1 => rows.add(
                "custom_message",
                json!({"display":true,"content":"x".repeat(999)}),
            ),
            _ => rows.add("session_info", json!({"name":"Another name"})),
        };
        fs::write(&path, rows.text()).unwrap();
        assert!(Follower::grown_record(&path, &before, b"\n").is_none());
        let grown = Follower::grown_record(&path, &before, &rows.text().as_bytes()[length..]);
        let full = record(&path, "one").unwrap().unwrap();
        if step == 2 {
            assert!(grown.is_none());
            assert_eq!(full.title, "Another name");
        } else {
            assert_eq!(entry(&grown.unwrap()), entry(&full), "step {step}");
        }
    }
}

fn entry(record: &SessionRecord) -> Value {
    json!([
        record.native_id,
        record.title,
        record.preview,
        record.cwd,
        record.created_at,
        record.updated_at,
        record.model,
        record.internal
    ])
}
