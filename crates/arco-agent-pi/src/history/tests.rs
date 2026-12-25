use super::*;
use arco_proto::ContentBlock;

mod follow;

const AT: i64 = 1_766_500_000_000;

/// Records as Pi writes them, each the child of the one before unless it names another parent.
struct Rows(Vec<Value>);

impl Rows {
    fn new() -> Self {
        Self(vec![json!({
            "type":"session","version":3,"id":"one","timestamp":iso(0),"cwd":"C:/work"
        })])
    }

    fn add(&mut self, kind: &str, rest: Value) -> String {
        let last = self.0.last().unwrap();
        let parent = last["id"].as_str().filter(|_| last["type"] != "session");
        let parent = parent.map(str::to_owned);
        self.under(parent.as_deref(), kind, rest)
    }

    fn under(&mut self, parent: Option<&str>, kind: &str, rest: Value) -> String {
        let id = format!("e{}", self.0.len());
        let at = iso(self.0.len() as i64 * 1000);
        // serde_json sorts keys. Pi writes the kind first, then the ids.
        let mut row = json!({"type":kind,"id":id,"parentId":parent,"timestamp":at});
        for (key, value) in rest.as_object().unwrap() {
            row[key] = value.clone();
        }
        self.0.push(row);
        id
    }

    fn said(&mut self, text: &str) -> String {
        let at = AT + self.0.len() as i64 * 1000;
        let content = json!([{"type":"text","text":text}]);
        let message = json!({"role":"user","content":content,"timestamp":at});
        self.add("message", json!({"message":message}))
    }

    fn reply(&mut self, content: Value, stop: &str) -> String {
        let at = AT + self.0.len() as i64 * 1000;
        let message = json!({
            "role":"assistant","content":content,"model":"m-1","stopReason":stop,"timestamp":at,
            "errorMessage": (stop == "error").then_some("529 overloaded"),
            "usage":{"input":10,"output":5,"cacheRead":100,"cacheWrite":1,"totalTokens":116},
        });
        self.add("message", json!({"message":message}))
    }

    fn result(&mut self, call: &str, name: &str, text: &str, failed: bool, details: Value) {
        let message = json!({
            "role":"toolResult","toolCallId":call,"toolName":name,"isError":failed,
            "content":[{"type":"text","text":text}],"details":details,"timestamp":AT,
        });
        self.add("message", json!({"message":message}));
    }

    fn text(&self) -> String {
        self.0
            .iter()
            .map(|row| {
                // Of these Pi writes the ids behind the text.
                let order: &[&str] = if row["type"] == "custom_message" {
                    &["type", "content", "display"]
                } else {
                    &["type", "id", "parentId", "timestamp", "message"]
                };
                let row = row.as_object().unwrap();
                let first = order.iter().filter_map(|key| row.get_key_value(*key));
                let rest = row.iter().filter(|(key, _)| !order.contains(&key.as_str()));
                // The role comes first in a message, as in Pi's own files.
                let fields: Vec<_> = first
                    .chain(rest)
                    .map(|(key, value)| match value.get("role") {
                        Some(role) => {
                            let mut inner = value.clone();
                            inner.as_object_mut().unwrap().remove("role");
                            let inner = inner.to_string();
                            format!("\"{key}\":{{\"role\":{role},{}", &inner[1..])
                        }
                        None => format!("\"{key}\":{value}"),
                    })
                    .collect();
                format!("{{{}}}\n", fields.join(","))
            })
            .collect()
    }

    fn read(&self) -> Transcript {
        transcript(self.text().as_bytes()).unwrap()
    }
}

fn iso(after: i64) -> String {
    // 1766500000 is 2025-12-23T14:26:40Z.
    let at = 40 + after / 1000;
    format!("2025-12-23T14:{:02}:{:02}.000Z", 26 + at / 60, at % 60)
}

fn text(text: &str) -> Value {
    json!({"type":"text","text":text})
}

fn call(id: &str, name: &str, arguments: Value) -> Value {
    json!({"type":"toolCall","id":id,"name":name,"arguments":arguments})
}

fn words(items: &[ItemDraft]) -> Vec<String> {
    let mut words = Vec::new();
    for item in items {
        words.push(match &item.kind {
            ItemKind::UserMessage { content, .. } => match &content[0] {
                ContentBlock::Text { text } => format!("user {text}"),
                other => format!("{other:?}"),
            },
            ItemKind::AgentMessage { text, .. } => format!("reply {text}"),
            ItemKind::Reasoning { text, .. } => format!("thought {text}"),
            ItemKind::ToolCall(tool) => format!("{:?} {} {:?}", tool.kind, tool.title, tool.status),
            ItemKind::Notice { text, .. } => format!("note {text}"),
            ItemKind::TurnEnd { stop_reason, .. } => format!("end {stop_reason:?}"),
            other => format!("{other:?}"),
        });
    }
    words
}

#[test]
fn times_are_read_as_javascript_writes_them() {
    assert_eq!(iso_millis("1970-01-01T00:00:00.000Z"), Some(0));
    assert_eq!(iso_millis("2025-12-23T14:26:40.000Z"), Some(AT));
    assert_eq!(
        iso_millis("2024-02-29T23:59:59.999Z"),
        Some(1_709_251_199_999)
    );
    assert_eq!(iso_millis("2024-13-01T00:00:00.000Z"), None);
    assert_eq!(iso_millis("2024-02-29T23:59:59.999+08:00"), None);
}

#[test]
fn a_session_reads_as_turns_with_their_steps() {
    let mut rows = Rows::new();
    rows.add("model_change", json!({"provider":"p","modelId":"m-1"}));
    rows.said("fix it");
    let thought = json!({"type":"thinking","thinking":"look first","thinkingSignature":"x"});
    let calls = [
        thought,
        text("  "),
        call("c1", "bash", json!({"command":"ls\nx"})),
        call(
            "c2",
            "edit",
            json!({"path":"a.rs","edits":[{"oldText":"a","newText":"b"}]}),
        ),
    ];
    rows.reply(json!(calls), "toolUse");
    rows.result(
        "c1",
        "bash",
        "oops\n\nCommand exited with code 2",
        true,
        Value::Null,
    );
    let patch = json!({"patch":"@@ -1 +1 @@\n-a\n+b","diff":"-1 a"});
    rows.result("c2", "edit", "Successfully replaced", false, patch);
    rows.said("and be quick");
    rows.reply(json!([text("done")]), "stop");
    rows.said("thanks");
    let read = rows.read();
    assert_eq!(
        words(&read.items),
        [
            "user fix it",
            "thought look first",
            "Execute ls Failed",
            "Edit a.rs Completed",
            "user and be quick",
            "reply done",
            "end EndTurn",
            "user thanks",
        ]
    );
    // A message between two steps stays in the turn that it steers.
    let turns: Vec<_> = read.items.iter().map(|item| item.turn_id.clone()).collect();
    assert!(turns[..7].iter().all(|turn| *turn == turns[0]));
    assert_ne!(turns[7], turns[0]);
    let tools: Vec<_> = read
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall(tool) => Some(&tool.content[0]),
            _ => None,
        })
        .collect();
    assert!(matches!(
        tools[0],
        ToolContent::Terminal { command: Some(command), exit_code: Some(2), .. }
            if command == "ls\nx"
    ));
    assert!(matches!(
        tools[1],
        ToolContent::Diff { path, unified: Some(patch), .. }
            if path == "a.rs" && patch.starts_with("@@")
    ));
    let total = read.usage.total.unwrap();
    assert_eq!((total.input, total.cached_input), (Some(222), Some(200)));
    let ItemKind::TurnEnd {
        duration_ms, usage, ..
    } = &read.items[6].kind
    else {
        panic!();
    };
    // From the message to the end of the reply, as the file's own times say.
    assert_eq!(*duration_ms, Some(5000));
    assert_eq!(usage.as_ref().unwrap().output, Some(10));
}

#[test]
fn a_branch_that_was_left_is_not_shown() {
    let mut rows = Rows::new();
    let first = rows.said("first");
    let answer = rows.reply(json!([text("one")]), "stop");
    rows.said("left");
    rows.reply(json!([text("gone")]), "stop");
    let message = json!({"role":"user","content":"instead","timestamp":AT});
    rows.under(Some(&answer), "message", json!({"message":message}));
    let shown = words(&rows.read().items);
    assert_eq!(
        shown,
        ["user first", "reply one", "end EndTurn", "user instead"]
    );
    // Half a line at the end is a record that is still being written.
    let mut cut = rows.text();
    cut.push_str("{\"type\":\"message\",\"id\":\"e9\",\"parentId\":\"");
    assert_eq!(transcript(cut.as_bytes()).unwrap().items.len(), 4);
    assert_eq!(first, "e1");
}

#[test]
fn only_the_last_attempt_decides_how_a_turn_ended() {
    let mut rows = Rows::new();
    rows.said("go");
    rows.reply(json!([]), "error");
    rows.reply(json!([text("worked")]), "stop");
    rows.said("again");
    rows.reply(json!([]), "error");
    rows.add("compaction", json!({"summary":"s","tokensBefore":9}));
    rows.said("stop");
    let parts = [text("so"), call("c", "read", json!({"path":"x"}))];
    rows.reply(json!(parts), "aborted");
    assert_eq!(
        words(&rows.read().items),
        [
            "user go",
            "reply worked",
            "end EndTurn",
            "user again",
            "note Pi compacted the conversation",
            "note 529 overloaded",
            "end Error",
            "user stop",
            "reply so",
            "Read x Cancelled",
            "end Cancelled",
        ]
    );
}

#[test]
fn calls_that_reuse_an_id_stay_apart() {
    let mut rows = Rows::new();
    rows.said("go");
    for file in ["a", "b"] {
        rows.reply(
            json!([call("call_0", "read", json!({"path":file}))]),
            "toolUse",
        );
        rows.result("call_0", "read", file, false, Value::Null);
    }
    let read = rows.read();
    let shown = words(&read.items);
    assert_eq!(shown, ["user go", "Read a Completed", "Read b Completed"]);
    assert_eq!(read.items[1].id, "tool:call_0");
}

#[test]
fn a_session_is_described_by_its_name_or_first_message() {
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().join("--C--work--");
    fs::create_dir(&project).unwrap();
    let path = project.join("2025-12-23T14-26-40-000Z_one.jsonl");
    let mut rows = Rows::new();
    fs::write(&path, rows.text()).unwrap();
    // Nobody has written in it yet.
    assert!(record(&path, "one").unwrap().is_none());
    // Another app that runs Pi can put its notes in front.
    rows.said("<app-guide>\nNotes\n</app-guide>\n\nfirst line\nsecond");
    rows.reply(json!([text("hi")]), "stop");
    fs::write(&path, rows.text()).unwrap();
    let found = record(&path, "one").unwrap().unwrap();
    assert_eq!(found.title, "first line");
    assert_eq!(found.preview.as_deref(), Some("first line\nsecond"));
    assert_eq!(found.cwd.as_deref(), Some(Path::new("C:/work")));
    assert_eq!(found.model.as_deref(), Some("m-1"));
    assert_eq!((found.created_at, found.updated_at), (Some(AT), AT + 2000));
    rows.add("session_info", json!({"name":"Better name"}));
    fs::write(&path, rows.text()).unwrap();
    assert_eq!(record(&path, "one").unwrap().unwrap().title, "Better name");

    fs::write(project.join("notes.jsonl"), "").unwrap();
    fs::write(
        folder.path().join("2025-12-23T14-26-40-000Z_flat.jsonl"),
        "",
    )
    .unwrap();
    let mut ids: Vec<_> = session_files(folder.path()).unwrap();
    ids.sort();
    let ids: Vec<_> = ids.iter().filter_map(|path| session_id(path)).collect();
    assert_eq!(ids, ["one", "flat"]);
    assert_eq!(locate(folder.path(), "one").unwrap(), Some(path));
    assert_eq!(locate(folder.path(), "two").unwrap(), None);
}

#[test]
fn records_in_another_order_are_read_whole() {
    let line = br#"{"id":"a","type":"message","parentId":"b","message":{"role":"user"}}"#;
    let head = Head::read(line).unwrap();
    assert_eq!(
        (head.kind, head.id, head.parent),
        (Kind::Message, "a", Some("b"))
    );
    let quoted =
        br#"{"type":"message","id":"a","parentId":null,"message":{"content":"\"id\":\"x\""}}"#;
    let head = Head::read(quoted).unwrap();
    assert_eq!((head.id, head.parent), ("a", None));
    assert!(Head::read(b"{\"type\":\"mess").is_none());
}

#[test]
fn the_folder_follows_pis_own_settings() {
    let agent = tempfile::tempdir().unwrap();
    let env = |key: &str| (key == "PI_CODING_AGENT_DIR").then(|| agent.path().to_owned());
    assert_eq!(sessions_folder(env), Some(agent.path().join("sessions")));
    let elsewhere = agent.path().join("elsewhere");
    let settings = json!({"sessionDir":elsewhere}).to_string();
    fs::write(agent.path().join("settings.json"), settings).unwrap();
    assert_eq!(sessions_folder(env), Some(elsewhere));
    let set = |key: &str| (key == "PI_CODING_AGENT_SESSION_DIR").then(|| "D:/kept".into());
    assert_eq!(sessions_folder(set), Some("D:/kept".into()));
}
