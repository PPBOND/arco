use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use arco_agent_api::{Agent, process::SpawnSpec};
use arco_agent_codex::CodexAgent;
use arco_core::{
    Core,
    home::Home,
    registry::Registry,
    server::{DesktopConnection, DesktopFrame, DesktopReply, Server},
};
use arco_proto::rpc::ErrorCode;
use serde_json::{Value, json};

const PARENT: &str = "01989c93-f791-7ad0-8dc6-6a5235ade0ef";
const TURN: &str = "fixture-main-turn";
const LOG_VAR: &str = "ARCO_FAKE_CODEX_SIDE_LOG";

struct Client {
    conn: DesktopConnection,
    events: Vec<Value>,
}

impl Client {
    async fn send(&mut self, id: u64, method: &str, params: Value) {
        self.conn
            .send(json!({"id": id, "method": method, "params": params}).to_string())
            .await
            .unwrap();
    }

    async fn receive(&mut self, id: u64) -> Result<Value, ErrorCode> {
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                match self.conn.recv().await.expect("desktop connection") {
                    DesktopFrame::Event(event) => {
                        self.events.push(serde_json::to_value(&*event).unwrap())
                    }
                    DesktopFrame::Reply(reply) if reply.id() == id => {
                        return match reply {
                            DesktopReply::Json(reply) => match reply.error() {
                                Some(error) => Err(error.code),
                                None => Ok(serde_json::from_str(reply.result().unwrap()).unwrap()),
                            },
                            DesktopReply::Opened(_, snapshot) => {
                                Ok(serde_json::to_value(snapshot).unwrap())
                            }
                            DesktopReply::Items(_, _) => panic!("unexpected page"),
                        };
                    }
                    DesktopFrame::Reply(_) => {}
                }
            }
        })
        .await
        .expect("desktop request completed")
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) -> Result<Value, ErrorCode> {
        self.send(id, method, params).await;
        self.receive(id).await
    }

    async fn open_until(&mut self, id: u64, thread: &Value, text: &str, status: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = self.call(id, "threads.open", thread.clone()).await.unwrap();
                if snapshot["thread"]["status"] == status
                    && snapshot["items"].to_string().contains(text)
                {
                    return snapshot;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the parent timeline caught up")
    }
}

fn wire(log: &Path) -> Vec<Value> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

async fn observed(log: &Path, predicate: impl Fn(&Value) -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !wire(log).iter().any(&predicate) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("native request observed");
}

pub async fn exercise() {
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("wire.jsonl");
    let native_home = temp.path().join("codex");
    fs::create_dir(&native_home).unwrap();
    let mut spec = SpawnSpec::new(std::env::current_exe().unwrap());
    spec.env
        .insert(LOG_VAR.into(), log.clone().into_os_string());
    spec.env
        .insert("CODEX_HOME".into(), native_home.into_os_string());
    let agent: Arc<dyn Agent> = Arc::new(CodexAgent::from_spec(Some(spec)));
    let core = Core::new(
        Home::open(temp.path().join("arco"), temp.path().to_owned()).unwrap(),
        Registry::new([agent]).unwrap(),
    );
    let server = Server::bind(core.clone(), Some(0)).await.unwrap();
    let conn = server.desktop_connector().unwrap().connect();
    let mut hello = crate::hello();
    hello["session"] = json!(conn.session());
    let mut client = Client {
        conn,
        events: Vec::new(),
    };
    client.call(1, "app.hello", hello).await.unwrap();
    let (parent, thread, advanced) = advance_main(&mut client, temp.path()).await;
    exercise_inference(&mut client, &parent).await;
    assert_wire(&log);
    assert_isolation(&mut client, &thread, &advanced).await;
    assert_rejection(&mut client, &parent, &log).await;
    refuse_dynamic_tool(&mut client, &parent, &log).await;
    // The same chat still asks after the refused tool, so the refusal kept its handle.
    control_running_chat(&mut client, &parent, &log).await;
    close_running_chat(&mut client, &parent, &log).await;
    reject_late_forks(&mut client, &parent, &log).await;
    disconnect_while_asking(client, &parent, thread, &log).await;
    core.shutdown().await;
    println!("Codex side chat fixture passed");
}

fn side(parent: &str, chat: u64, question: &str, follow: bool) -> Value {
    json!({"threadId":parent,"chatId":chat,"question":question,"follow":follow})
}
async fn advance_main(client: &mut Client, root: &std::path::Path) -> (String, Value, Value) {
    let parent = client
        .call(
            2,
            "threads.start",
            json!({
                "agentId": "codex", "cwd": root,
                "content": [{"type":"text","text":"main first question"}],
            }),
        )
        .await
        .unwrap()["thread"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let thread = json!({"threadId": parent});
    let initial = client
        .open_until(3, &thread, "live parent prefix", "running")
        .await;
    assert_eq!(initial["thread"]["status"], "running");
    assert!(initial["items"].to_string().contains("live parent prefix"));
    assert_eq!(
        client.call(4, "threads.fork", thread.clone()).await,
        Err(ErrorCode::Busy)
    );
    assert_eq!(
        client
            .call(5, "threads.sideChat", side(&parent, 1, "side first", true))
            .await
            .unwrap(),
        json!({"answer":"Private answer for side first"}),
    );
    client.call(6, "threads.send", json!({
        "threadId": parent, "mode": "steer", "content": [{"type":"text","text":"advance parent"}],
    })).await.unwrap();
    let advanced = client
        .open_until(7, &thread, "parent final suffix", "idle")
        .await;
    assert!(
        advanced["items"]
            .to_string()
            .contains("parent final suffix")
    );
    (parent, thread, advanced)
}

async fn exercise_inference(client: &mut Client, parent: &str) {
    for (id, options) in [
        (81, json!({"effort":"bogus"})),
        (82, json!({"serviceTier":"ultrafast"})),
        (83, json!({"model":"other"})),
    ] {
        let mut invalid = side(parent, 1, "must never send", true);
        invalid["inference"] = options;
        assert_eq!(
            client.call(id, "threads.sideChat", invalid).await,
            Err(ErrorCode::BadRequest)
        );
    }
    for (id, question, follow, effort, tier) in [
        (8, "side live follow-up", true, "low", "default"),
        (9, "side fixed follow-up", false, "max", "priority"),
    ] {
        let mut input = side(parent, 1, question, follow);
        input["inference"] = json!({"effort":effort,"serviceTier":tier});
        client.call(id, "threads.sideChat", input).await.unwrap();
    }
    client
        .call(
            10,
            "threads.sideChat",
            side(parent, 1, "side unchanged follow-up", true),
        )
        .await
        .unwrap();
}

fn assert_wire(log: &std::path::Path) {
    let rows = wire(log);
    let forks: Vec<_> = rows
        .iter()
        .filter(|row| row["method"] == "thread/fork")
        .collect();
    assert_eq!(forks.len(), 1);
    let fork = &forks[0]["params"];
    assert_eq!(fork["threadId"], PARENT);
    assert_eq!(fork["serviceTier"], "priority");
    assert!(
        fork.get("lastTurnId").is_none(),
        "no completed main turn exists yet"
    );
    assert_eq!(
        fork["config"]["mcp_servers"]["fixture-service"]["enabled"],
        false
    );
    let turns = rows
        .iter()
        .filter(|row| row["method"] == "turn/start")
        .collect::<Vec<_>>();
    assert_eq!(turns.len(), 5);
    assert_eq!(turns[0]["params"]["threadId"], PARENT);
    assert_eq!(turns[1]["params"]["threadId"], "side-1");
    for (turn, (effort, tier)) in turns[1..].iter().zip([
        ("high", "priority"),
        ("low", "default"),
        ("max", "priority"),
        ("high", "priority"),
    ]) {
        assert_eq!(turn["params"]["threadId"], "side-1");
        assert_eq!(turn["params"]["effort"], effort);
        assert_eq!(turn["params"]["serviceTier"], tier);
    }
    assert_delta(&turns);
    assert!(
        rows.iter()
            .any(|row| row["id"] == "side-request" && row["result"]["decision"] == "decline")
    );
}
fn assert_delta(turns: &[&Value]) {
    assert!(
        turns[1]["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("live parent prefix")
    );
    let delta = turns[2]["params"]["input"][0]["text"].as_str().unwrap();
    assert!(delta.contains("parent final suffix"));
    assert!(!delta.contains("live parent prefix"));
    assert!(!delta.contains("main first question"));
    for (turn, question) in turns[3..]
        .iter()
        .zip(["side fixed follow-up", "side unchanged follow-up"])
    {
        assert_eq!(
            turn["params"]["input"],
            json!([{"type":"text","text":question,"text_elements":[]}])
        );
    }
}
async fn assert_isolation(client: &mut Client, thread: &Value, advanced: &Value) {
    let parent_after = client
        .call(11, "threads.open", thread.clone())
        .await
        .unwrap();
    assert_eq!(parent_after["items"], advanced["items"]);
    assert_eq!(parent_after["queue"], advanced["queue"]);
    assert_eq!(parent_after["usage"], advanced["usage"]);
    assert!(
        !client
            .events
            .iter()
            .any(|event| event.to_string().contains("Private answer"))
    );
    let raw = client
        .call(12, "threads.raw", thread.clone())
        .await
        .unwrap()
        .to_string();
    assert!(!raw.contains("side-1"));
    assert!(!raw.contains("side first"));
}
async fn assert_rejection(client: &mut Client, parent: &str, log: &std::path::Path) {
    assert_eq!(
        client
            .call(
                30,
                "threads.sideChat",
                side(parent, 1, "reject safely", false)
            )
            .await,
        Err(ErrorCode::BadRequest),
    );
    assert_eq!(
        wire(log)
            .iter()
            .filter(|row| row["method"] == "thread/fork")
            .count(),
        1
    );
}
async fn refuse_dynamic_tool(client: &mut Client, parent: &str, log: &std::path::Path) {
    assert_eq!(
        client
            .call(
                31,
                "threads.sideChat",
                side(parent, 1, "use a host tool", true)
            )
            .await
            .unwrap(),
        json!({"answer":"Private answer for use a host tool"}),
    );
    let rows = wire(log);
    let reply = rows
        .iter()
        .find(|row| row["id"] == "side-tool")
        .expect("Arco answered the dynamic tool call");
    assert_eq!(
        reply["result"],
        json!({"contentItems": [{"type": "inputText", "text": concat!(
            "Tools are disabled in this side chat. Nothing ran. ",
            "Answer from the conversation without tools."
        )}], "success": false})
    );
}
async fn control_running_chat(client: &mut Client, parent: &str, log: &Path) {
    let mut ask = side(parent, 1, "control side", true);
    ask["questionId"] = json!(8);
    client.send(60, "threads.sideChat", ask).await;
    observed(log, |row| {
        row["params"]["input"].to_string().contains("control side")
    })
    .await;
    let control = |id| json!({"threadId":parent,"chatId":1,"questionId":id,"action":"interrupt"});
    assert_eq!(
        client.call(61, "threads.controlSideChat", control(7)).await,
        Err(ErrorCode::BadRequest)
    );
    let steer = json!({"threadId":parent,"chatId":1,"questionId":8,"action":"steer","text":"only this side"});
    client
        .call(62, "threads.controlSideChat", steer)
        .await
        .unwrap();
    client
        .call(63, "threads.controlSideChat", control(8))
        .await
        .unwrap();
    observed(log, |row| {
        row["method"] == "turn/interrupt" && row["params"]["turnId"] == "side-turn-6"
    })
    .await;
    assert!(
        wire(log)
            .iter()
            .any(|row| row["method"] == "turn/steer" && row["params"]["threadId"] == "side-1")
    );
}
async fn close_running_chat(client: &mut Client, parent: &str, log: &std::path::Path) {
    client
        .send(
            20,
            "threads.sideChat",
            side(parent, 1, "keep side active", true),
        )
        .await;
    observed(log, |row| {
        row["params"]["input"]
            .to_string()
            .contains("keep side active")
    })
    .await;
    client
        .call(
            21,
            "threads.closeSideChat",
            json!({"threadId":parent,"chatId":1}),
        )
        .await
        .unwrap();
    observed(log, |row| {
        row["method"] == "thread/unsubscribe" && row["params"]["threadId"] == "side-1"
    })
    .await;
    let rows = wire(log);
    let cut = rows
        .iter()
        .position(|row| {
            row["method"] == "thread/unsubscribe" && row["params"]["threadId"] == "side-1"
        })
        .unwrap();
    assert!(
        rows[..cut]
            .iter()
            .any(|row| row["method"] == "turn/interrupt" && row["params"]["threadId"] == "side-1")
    );
    assert!(
        !rows
            .iter()
            .any(|row| row["method"] == "turn/interrupt" && row["params"]["threadId"] == PARENT)
    );
}
async fn reject_late_forks(client: &mut Client, parent: &str, log: &std::path::Path) {
    client
        .call(
            29,
            "threads.setOption",
            json!({
                "threadId": parent, "optionId": "serviceTier", "value": "default",
            }),
        )
        .await
        .unwrap();
    client
        .send(
            22,
            "threads.sideChat",
            side(parent, 2, "late fork must never send", true),
        )
        .await;
    observed(log, |row| row["event"] == "holdFork").await;
    client
        .call(
            23,
            "threads.closeSideChat",
            json!({"threadId":parent,"chatId":2}),
        )
        .await
        .unwrap();
    // The next read releases the child's delayed native fork reply after close was processed.
    assert_eq!(
        client
            .call(
                24,
                "threads.sideChat",
                side(parent, 3, "unsafe fork must never send", true)
            )
            .await,
        Err(ErrorCode::BadRequest)
    );
    for id in ["side-2", "side-3"] {
        observed(log, |row| {
            row["method"] == "thread/unsubscribe" && row["params"]["threadId"] == id
        })
        .await;
    }
}
async fn disconnect_while_asking(
    mut client: Client,
    parent: &str,
    thread: Value,
    log: &std::path::Path,
) {
    let list = client.call(25, "threads.list", json!({})).await.unwrap();
    assert!(
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] == parent)
    );
    assert!(!wire(log).iter().any(|row| {
        let input = row["params"]["input"].to_string();
        input.contains("must never send")
    }));
    assert_eq!(
        client
            .call(
                26,
                "threads.sideQuestion",
                json!({"threadId":parent,"question":"legacy unsupported"})
            )
            .await,
        Err(ErrorCode::BadRequest)
    );
    assert_eq!(
        client.call(27, "threads.open", thread).await.unwrap()["thread"]["status"],
        "idle"
    );
    client
        .send(
            28,
            "threads.sideChat",
            side(parent, 4, "disconnect while asking", true),
        )
        .await;
    observed(log, |row| {
        row["params"]["threadId"] == "side-4" && row["method"] == "turn/start"
    })
    .await;
    assert!(wire(log).iter().any(|row| row["method"] == "turn/start"
        && row["params"]["threadId"] == "side-4"
        && row["params"]["serviceTier"] == "default"));
    drop(client);
    observed(log, |row| {
        row["params"]["threadId"] == "side-4" && row["method"] == "thread/unsubscribe"
    })
    .await;
}

fn emit(value: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}

fn notify(method: &str, params: Value) {
    emit(json!({"method":method,"params":params}));
}

#[path = "codex_side_chat/runtime.rs"]
mod runtime;
pub use runtime::fake;
