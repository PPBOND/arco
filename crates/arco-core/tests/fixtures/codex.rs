use std::{
    env, fs,
    io::{self, BufRead, Write},
    sync::Arc,
};

use arco_agent_api::{Agent, process::SpawnSpec};
use arco_agent_codex::CodexAgent;
use arco_core::{Core, home::Home, registry::Registry, server::Server};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::{Client, hello, http};

const NATIVE_ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";
const THREAD_ID: &str = "codex:01a07c95-7d45-7983-a759-ad414c92947e";

pub async fn exercise() {
    manager().await;
    exercise_thread(false, false).await;
    exercise_thread(true, false).await;
    questions().await;
}

pub async fn questions() {
    for managed in [false, true] {
        exercise_thread(managed, true).await;
    }
}

async fn exercise_thread(managed: bool, questions: bool) {
    let temp = tempfile::tempdir().unwrap();
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.env.insert(
        "ARCO_FAKE_CODEX_REMAINING".into(),
        temp.path().join("remaining-turns").into_os_string(),
    );
    let registry = || {
        Registry::new([Arc::new(CodexAgent::from_spec(Some(spec.clone()))) as Arc<dyn Agent>])
            .unwrap()
    };
    let home = Home::open(temp.path().join(".arco"), temp.path().to_owned()).unwrap();
    let token = home.local_token();
    let server = Server::bind(Core::new(home, registry()), Some(0))
        .await
        .unwrap();
    let addr = server.address();
    let origin = format!("http://{addr}");
    let (stop, shutdown) = oneshot::channel();
    let serving = tokio::spawn(server.serve(async {
        let _ = shutdown.await;
    }));
    let auth = http(
        addr,
        "POST",
        "/api/auth/local",
        &[("Origin", &origin)],
        Some(json!({"token": token})),
    )
    .await;
    assert_eq!(auth.status, 200);
    let session = auth.body["session"].as_str().unwrap();
    let mut client = Client::connect(addr, session, &origin).await;
    let mut observer = Client::connect(addr, session, &origin).await;
    client.call("app.hello", hello()).await;
    observer.call("app.hello", hello()).await;
    if questions {
        client.call("agents.list", json!({})).await;
    }
    let thread = json!({"threadId": THREAD_ID});
    let opened = verify_rollback_errors(&mut client, &mut observer, &thread).await;

    if managed {
        client
            .call(
                "conversations.setBudget",
                json!({"threadId":THREAD_ID,"limit":10000000,"reset":false}),
            )
            .await;
    }
    if questions {
        exercise_questions(&mut client, &mut observer, &thread).await;
        drop((client, observer));
        stop.send(()).unwrap();
        serving.await.unwrap().unwrap();
        println!("Codex async questions passed (managed={managed})");
        return;
    }
    exercise_steering(&mut client, &mut observer, &thread, managed).await;

    if managed {
        exercise_lost_steer_reply(&mut client, &thread).await;
        drop((client, observer));
        stop.send(()).unwrap();
        serving.await.unwrap().unwrap();
        let db =
            rusqlite::Connection::open(temp.path().join(".arco/conversations.sqlite3")).unwrap();
        let count = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(
            count(
                "SELECT count(*) FROM operation WHERE phase='settled' AND estimate=0 AND reserved=0"
            ),
            2
        );
        assert_eq!(
            count("SELECT count(*) FROM awaiting JOIN turn_binding USING(seq) WHERE turn='turn-3'"),
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM custody JOIN operation USING(seq) WHERE phase='unknown'"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM custody JOIN operation USING(seq) WHERE phase='settled'"),
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM attribution WHERE turn='turn-3'"),
            1
        );
        println!("Managed Codex steering and single turn attribution passed");
        return;
    }

    let rolled_back = rollback_live_turn(&mut client, &thread, &opened).await;
    verify_rollback_resync(&mut client, &mut observer, thread, &opened, &rolled_back).await;
    drop((client, observer));
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();

    check_stale_rollout(&temp, registry).await;
    println!("Codex rollback WebSocket fixture passed");
}

async fn exercise_questions(client: &mut Client, observer: &mut Client, thread: &Value) {
    client
        .call(
            "threads.send",
            json!({"threadId":THREAD_ID,"clientMessageId":"ask",
        "content":[{"type":"text","text":"Show async choices"}]}),
        )
        .await;
    for (id, status) in [("call_first", "awaiting_input"), ("call_second", "idle")] {
        let snapshot = loop {
            let page = observer.call("threads.open", thread.clone()).await;
            if page["thread"]["status"] == status
                && page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["id"] == id)
            {
                break page;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        let pending: Vec<_> = snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "request" && i["resolution"].is_null())
            .collect();
        assert_eq!(pending.len(), 1);
        let q = &pending[0]["body"]["questions"][0];
        assert_eq!(q["text"], "Which build?");
        assert_eq!(q["choices"][1]["label"], "Restart");
        assert_eq!(q["allowFreeText"], true);
        let mut reply = json!({"threadId":THREAD_ID,"requestId":pending[0]["requestId"],
            "resolution":{"type":"answered","answers":{"0":[""]}}});
        assert!(client.request("threads.respond", reply.clone()).await["error"].is_object());
        reply["resolution"]["answers"]["0"][0] = json!("Restart");
        client.call("threads.respond", reply.clone()).await;
        assert!(observer.request("threads.respond", reply).await["error"].is_object());
        wait_for_completion(client).await;
    }
    let snapshot = client.call("threads.open", thread.clone()).await;
    assert_eq!(snapshot["queue"], json!([]));
    assert_eq!(
        snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["resolution"]["type"] == "answered")
            .count(),
        2
    );
}

async fn exercise_lost_steer_reply(client: &mut Client, thread: &Value) {
    for (id, text) in [
        ("hold-again", "Hold queue fixture turn"),
        ("lost", "Lose steer reply"),
    ] {
        client
            .call(
                "threads.send",
                json!({
                    "threadId": THREAD_ID, "clientMessageId": id, "mode":"queue",
                    "content":[{"type":"text","text":text}]
                }),
            )
            .await;
    }
    let pending = client.call("threads.open", thread.clone()).await;
    let request = json!({"threadId":THREAD_ID, "queueId":pending["queue"][0]["id"]});
    let lost = client.request("threads.steerQueued", request).await;
    assert_eq!(lost["error"]["code"], "delivery_unknown", "{lost}");
    let snapshot = client.call("threads.open", thread.clone()).await;
    assert_eq!(snapshot["queue"], json!([]));
}

async fn verify_rollback_errors(
    client: &mut Client,
    observer: &mut Client,
    thread: &Value,
) -> Value {
    let opened = observer.call("threads.open", thread.clone()).await;
    let items = opened["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    for (item, turn_id) in items.iter().zip(["turn-1", "turn-1", "turn-2", "turn-2"]) {
        assert_eq!(item["turnId"], turn_id);
    }
    assert_eq!(items[2]["type"], "user_message");
    assert_eq!(items[3]["type"], "turn_end");
    let stale = client
        .request(
            "threads.rollback",
            json!({
                "threadId": THREAD_ID,
                "beforeTurnId": "turn-1",
                "lastSeenUserMessageId": items[0]["id"],
            }),
        )
        .await;
    assert_eq!(stale["error"]["code"], "bad_request");
    assert_eq!(
        observer.call("threads.open", thread.clone()).await["items"],
        json!(items)
    );
    let error = client
        .request(
            "threads.rollback",
            json!({
                "threadId": THREAD_ID,
                "beforeTurnId": "missing-turn",
                "lastSeenUserMessageId": items[2]["id"],
            }),
        )
        .await;
    assert_eq!(error["error"]["code"], "bad_request");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Codex thread/revert")
    );
    opened
}

async fn exercise_steering(
    client: &mut Client,
    observer: &mut Client,
    thread: &Value,
    managed: bool,
) {
    let send = |text: &str, mode: &str| json!({"threadId": THREAD_ID, "clientMessageId":text.replace(' ', "-"), "mode": mode, "content": [{"type":"text","text":text}]});
    client
        .call("threads.send", send("Hold queue fixture turn", "queue"))
        .await;
    client
        .call("threads.send", send("Reject queued steering", "queue"))
        .await;
    let pending = observer.call("threads.open", thread.clone()).await;
    let queued = &pending["queue"][0];
    let request = json!({"threadId": THREAD_ID, "queueId": queued["id"]});
    let failed = client.request("threads.steerQueued", request.clone()).await;
    assert!(
        failed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Steer rejected")
    );
    let snapshot = observer.call("threads.open", thread.clone()).await;
    assert_eq!(snapshot["queue"], pending["queue"]);
    assert!(
        snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["content"][0]["text"] != "Reject queued steering")
    );
    client.call("threads.cancelQueued", request).await;
    if managed {
        client
            .call("threads.send", send("Update current turn", "queue"))
            .await;
        let queued = client.call("threads.open", thread.clone()).await;
        let request = json!({"threadId": THREAD_ID, "queueId": queued["queue"][0]["id"]});
        client.call("threads.steerQueued", request.clone()).await;
        client.call("threads.steerQueued", request).await;
        let updated = observer.call("threads.open", thread.clone()).await;
        assert_eq!(updated["queue"], json!([]));
        assert_eq!(
            updated["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["content"][0]["text"] == "Update current turn")
                .count(),
            1
        );
    }
    client
        .call("threads.send", send("Finish native queue turn", "steer"))
        .await;
    wait_for_completion(client).await;
}

async fn wait_for_completion(client: &mut Client) {
    loop {
        let frame = match client.events.pop_front() {
            Some(frame) => frame,
            None => client.recv().await,
        };
        if frame["event"] == "thread.completed" {
            break;
        }
    }
}

async fn rollback_live_turn(client: &mut Client, thread: &Value, opened: &Value) -> Value {
    client
        .call(
            "threads.send",
            json!({"threadId": THREAD_ID, "content": [{"type":"text","text":"Message 3"}]}),
        )
        .await;
    wait_for_completion(client).await;
    let items = opened["items"].as_array().unwrap();
    let live = client.call("threads.open", thread.clone()).await;
    let live_user_id = live["items"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|item| item["type"] == "user_message")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    assert!(live_user_id.starts_with("local-user:"));
    client.call("threads.detach", thread.clone()).await;
    let rolled_back = client
        .call(
            "threads.rollback",
            json!({
                "threadId": THREAD_ID,
                "beforeTurnId": "turn-2",
                "lastSeenUserMessageId": live_user_id,
            }),
        )
        .await;
    assert!(rolled_back["seq"].as_u64().unwrap() > opened["seq"].as_u64().unwrap());
    assert_eq!(rolled_back["items"], json!(items[..2]));
    rolled_back
}

async fn verify_rollback_resync(
    client: &mut Client,
    observer: &mut Client,
    thread: Value,
    opened: &Value,
    rolled_back: &Value,
) {
    let items = opened["items"].as_array().unwrap();
    loop {
        let frame = match observer.events.pop_front() {
            Some(frame) => frame,
            None => observer.recv().await,
        };
        if frame["event"] == "app.resync" {
            assert_eq!(frame["data"], json!({}));
            break;
        }
    }
    assert_eq!(
        observer.call("threads.open", thread.clone()).await["items"],
        rolled_back["items"]
    );
    let empty = client
        .call(
            "threads.rollback",
            json!({
                "threadId": THREAD_ID,
                "beforeTurnId": "turn-1",
                "lastSeenUserMessageId": items[0]["id"],
            }),
        )
        .await;
    assert_eq!(empty["items"], json!([]));
    assert_eq!(
        observer.call("threads.open", thread).await["items"],
        json!([])
    );
}

async fn check_stale_rollout(temp: &tempfile::TempDir, registry: impl Fn() -> Registry) {
    let native_home = temp.path().join("fake-codex");
    fs::create_dir_all(native_home.join("sessions")).unwrap();
    fs::write(
        native_home
            .join("sessions")
            .join(format!("rollout-2026-09-07T00-00-00-{NATIVE_ID}.jsonl")),
        r#"{"type":"event_msg","payload":{"type":"user_message","message":"Stale rollout"}}
"#,
    )
    .unwrap();
    let with_store = || registry().watch_history("codex", vec![native_home.clone()]);
    let clean_home = Home::open(temp.path().join(".arco-clean"), temp.path().to_owned()).unwrap();
    assert_eq!(
        Core::new(clean_home, with_store())
            .open_thread(THREAD_ID, None)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    let reopened = Home::open(temp.path().join(".arco"), temp.path().to_owned()).unwrap();
    assert!(
        Core::new(reopened, with_store())
            .open_thread(THREAD_ID, None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

pub async fn manager() {
    use arco_core::service::codex_cli::Change;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("arco");
    fs::create_dir(&root).unwrap();
    let setup = |v: &str| {
        let dir = temp.path().join("versions").join(v).join("bin");
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        if v == "2.0.0" {
            fs::write(&exe, b"not executable").unwrap();
        } else {
            fs::copy(env::current_exe().unwrap(), &exe).unwrap();
        }
        exe
    };
    let first = setup("1.0.0");
    let second = setup("1.1.0");
    let bad = setup("2.0.0");
    let profile = temp.path().join("profile");
    fs::create_dir(&profile).unwrap();
    let config = json!({"agents":{"codex":{"enabled":true,"binaryPath":first,
        "env":{"CODEX_HOME":profile,"ARCO_FAKE_CODEX_REMAINING":temp.path().join("count"),"ARCO_MANAGER_FIXTURE":"1"}}}});
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    let home = Home::open(root, temp.path().to_owned()).unwrap();
    let core = Core::new(
        home,
        Registry::from_settings(
            &serde_json::from_value(config.clone()).unwrap(),
            std::path::Path::new(""),
        )
        .unwrap(),
    );
    let view = verify_initial_catalogue(&core, second, bad).await;
    let restored = core
        .switch_codex_cli("codex".into(), view.configured, Change::Rollback)
        .await
        .unwrap();
    assert_eq!(
        restored.current.unwrap().canonicalize().unwrap(),
        first.canonicalize().unwrap()
    );
    assert_eq!(
        core.home.settings().agents["codex"].env["CODEX_HOME"],
        profile.to_string_lossy()
    );
    core.shutdown().await;
    println!("CLI discovery, switch, failed candidate, manual model and rollback passed");
}

async fn verify_initial_catalogue(
    core: &Arc<Core>,
    second: std::path::PathBuf,
    bad: std::path::PathBuf,
) -> arco_core::service::codex_cli::Snapshot {
    use arco_core::service::codex_cli::Change;
    let mut view = core.codex_cli_snapshot("codex".into()).await.unwrap();
    let lookup = |exe: &std::path::Path| {
        view.installed
            .iter()
            .find(|i| i.path.canonicalize().unwrap() == exe.canonicalize().unwrap())
            .unwrap()
            .path
            .clone()
    };
    let second = lookup(&second);
    let bad = lookup(&bad);
    view = core
        .switch_codex_cli("codex".into(), view.configured, Change::Pin(second.clone()))
        .await
        .unwrap();
    assert_eq!(view.current.as_ref(), Some(&second));
    assert!(
        core.switch_codex_cli("codex".into(), view.configured.clone(), Change::Pin(bad))
            .await
            .is_err()
    );
    assert_eq!(
        core.codex_cli_snapshot("codex".into())
            .await
            .unwrap()
            .current
            .as_ref(),
        Some(&second)
    );
    view = core
        .switch_codex_cli(
            "codex".into(),
            view.configured,
            Change::Models("local/model".into()),
        )
        .await
        .unwrap();
    assert_eq!(view.manual, "local/model");
    let result = core
        .registry()
        .get("codex")
        .unwrap()
        .options(None, &Default::default())
        .await
        .unwrap();
    assert!(
        result
            .options
            .iter()
            .any(|o| o.id == "model" && o.choices.iter().any(|m| m.value == "local/model"))
    );
    view
}

pub fn fake() {
    let saved = env::var_os("ARCO_FAKE_CODEX_REMAINING").unwrap();
    let mut remaining = fs::read_to_string(&saved).map_or(2, |value| value.parse().unwrap());
    let mut loaded = false;
    let mut active = None;
    let mut stdout = io::stdout().lock();
    let mut send = |response: Value| {
        writeln!(stdout, "{response}").unwrap();
        stdout.flush().unwrap();
    };
    for line in io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &message["params"];
        let response = match message["method"].as_str().unwrap() {
            "initialize" => json!({"userAgent": "arco/0.169.0"}),
            "initialized" => continue,
            "account/read" => json!({"account": {"type": "chatgpt"}}),
            "account/rateLimits/read" | "configRequirements/read" | "config/read" => json!({}),
            "model/list" if env::var_os("ARCO_MANAGER_FIXTURE").is_some() => {
                assert!(env::var_os("ARCO_CODEX_MODELS").is_none());
                json!({"data":[{"id":"fixture","model":"fixture","isDefault":true}]})
            }
            "thread/list" | "model/list" | "collaborationMode/list" | "permissionProfile/list" => {
                json!({"data": []})
            }
            "thread/turns/list" => turns(params, remaining),
            "thread/items/list" => items(params, remaining),
            "thread/resume" => resume_thread(params, &mut loaded),
            "turn/start" => start_turn(
                params,
                loaded,
                &mut remaining,
                &mut active,
                &saved,
                &mut send,
            ),
            "turn/steer" if params["input"][0]["text"] == "Lose steer reply" => return,
            "turn/steer" => {
                let Some(reply) = steer_turn(&message, &mut active, &mut send) else {
                    continue;
                };
                reply
            }
            "thread/revert" => {
                let Some(reply) = revert_turn(&message, loaded, &mut remaining, &saved, &mut send)
                else {
                    continue;
                };
                reply
            }
            "thread/unsubscribe" => unsubscribe(params, &mut loaded),
            method => panic!("Unexpected Codex method {method}"),
        };
        send(json!({"id": message["id"], "result": response}));
    }
}

fn resume_thread(params: &Value, loaded: &mut bool) -> Value {
    let mut params = params.clone();
    // Created without Arco's child tools, the thread gets them from a server.
    let config = params.as_object_mut().unwrap().remove("config").unwrap();
    let url = config["mcp_servers.arco"]["url"].as_str().unwrap();
    assert!(url.ends_with("/api/child-tools"), "{url}");
    assert_eq!(
        params,
        json!({"threadId": NATIVE_ID, "excludeTurns": true,
                    "initialTurnsPage": {"limit": 1, "itemsView": "notLoaded"}})
    );
    *loaded = true;
    json!({"thread": {"id": NATIVE_ID, "status": {"type": "idle"}}})
}

fn unsubscribe(params: &Value, loaded: &mut bool) -> Value {
    assert_eq!(params, &json!({"threadId": NATIVE_ID}));
    assert!(*loaded);
    *loaded = false;
    json!({"status": "unsubscribed"})
}

fn turns(params: &Value, remaining: usize) -> Value {
    assert_eq!(params["threadId"], NATIVE_ID);
    let turns = (1..=remaining)
        .map(|index| json!({"id": format!("turn-{index}"), "status": "completed"}))
        .collect::<Vec<_>>();
    json!({"data": turns})
}
fn items(params: &Value, remaining: usize) -> Value {
    assert_eq!(params["threadId"], NATIVE_ID);
    let entry = |index: usize| {
        json!({"turnId": format!("turn-{index}"), "item": {
            "type":"userMessage", "id": format!("user-{index}"),
            "content": [{"type":"text", "text": format!("Message {index}")}]
        }})
    };
    let mut data = match params["turnId"].as_str() {
        Some(turn_id) => {
            let index: usize = turn_id.strip_prefix("turn-").unwrap().parse().unwrap();
            assert!(index <= remaining);
            vec![entry(index)]
        }
        // Without a turn, Codex pages across the conversation.
        None => (1..=remaining).map(entry).collect::<Vec<_>>(),
    };
    if params["sortDirection"] == "desc" {
        data.reverse();
    }
    json!({"data": data})
}

fn ask(send: &mut impl FnMut(Value), turn: &str, id: &str) {
    for method in ["item/started", "item/completed"] {
        send(
            json!({"method":method,"params":{"threadId":NATIVE_ID,"turnId":turn,"item":{
                "type":"agentMessage","id":id,"delivery":"async","phase":"final_answer",
                "text":"Which build?\n- Prepare\n- Restart",
                "questions":[{"title":"Which build?","options":["Prepare","Restart"]}]
            }}}),
        );
    }
}

fn check_answer(input: &str, id: &str) {
    let body = input
        .strip_prefix("<send_user_message_question_reply>\n")
        .unwrap()
        .strip_suffix("\n</send_user_message_question_reply>")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!([{"questionItemId":json!(["request_user_input_async",id,0]).to_string(),
            "question":"Which build?","answer":"Restart"}])
    );
}

fn start_turn(
    params: &Value,
    loaded: bool,
    remaining: &mut usize,
    active: &mut Option<String>,
    saved: &std::ffi::OsStr,
    send: &mut impl FnMut(Value),
) -> Value {
    assert!(loaded);
    assert_eq!(params["threadId"], NATIVE_ID);
    *remaining += 1;
    let turn = format!("turn-{remaining}");
    fs::write(saved, remaining.to_string()).unwrap();
    send(json!({"method":"turn/started","params":{"threadId":NATIVE_ID,"turn":{"id":turn}}}));
    send(
        json!({"method":"item/completed","params":{"threadId":NATIVE_ID,"turnId":turn,"item":{
            "type":"userMessage","id":format!("user-{remaining}"),"content":params["input"]
        }}}),
    );
    let input = params["input"][0]["text"].as_str().unwrap_or_default();
    if input.starts_with("<send_user_message_question_reply>") {
        check_answer(input, "call_second");
    }
    if input == "Show async choices" {
        ask(send, &turn, "call_first");
    }
    if matches!(input, "Hold queue fixture turn" | "Show async choices") {
        *active = Some(turn.clone());
        json!({"turn":{"id":turn,"status":"inProgress"}})
    } else {
        send(
            json!({"method":"turn/completed","params":{"threadId":NATIVE_ID,"turn":{"id":turn,"status":"completed"}}}),
        );
        json!({"turn":{"id":turn,"status":"completed"}})
    }
}
fn steer_turn(
    message: &Value,
    active: &mut Option<String>,
    send: &mut impl FnMut(Value),
) -> Option<Value> {
    let params = &message["params"];
    let turn = active.clone().unwrap();
    assert_eq!(params["expectedTurnId"], turn);
    if let Some(text) = params["input"][0]["text"]
        .as_str()
        .filter(|s| s.starts_with("<send_user_message_question_reply>"))
    {
        check_answer(text, "call_first");
        ask(send, &turn, "call_second");
    }
    if params["input"][0]["text"] == "Reject queued steering" {
        send(json!({"id": message["id"], "error": {"code": -32602, "message": "Steer rejected"}}));
        return None;
    }
    let update = params["input"][0]["text"] == "Update current turn";
    let item_id = if update {
        "update-in-fixture"
    } else {
        "steered-in-fixture"
    };
    send(
        json!({"method":"item/completed","params":{"threadId":NATIVE_ID,"turnId":turn,
                    "item":{"type":"userMessage","id":item_id,"content":params["input"]}}}),
    );
    if update {
        return Some(json!({"turnId":turn}));
    }
    send(
        json!({"method":"turn/completed","params":{"threadId":NATIVE_ID,"turn":{"id":turn,"status":"completed"}}}),
    );
    *active = None;
    Some(json!({"turnId":turn}))
}
fn revert_turn(
    message: &Value,
    loaded: bool,
    remaining: &mut usize,
    saved: &std::ffi::OsStr,
    send: &mut impl FnMut(Value),
) -> Option<Value> {
    let params = &message["params"];
    assert!(loaded);
    let target = params["beforeTurnId"].as_str().unwrap();
    assert_eq!(
        params,
        &json!({"threadId": NATIVE_ID, "beforeTurnId": target})
    );
    *remaining = match target {
        "turn-2" => 1,
        "turn-1" => 0,
        "missing-turn" => {
            send(
                json!({"id": message["id"], "error": {"code": -32602, "message": "Unknown turn"}}),
            );
            return None;
        }
        _ => panic!("Unexpected rollback target {target}"),
    };
    fs::write(saved, remaining.to_string()).unwrap();
    send(json!({"method": "thread/reverted", "params": {"threadId": NATIVE_ID}}));
    Some(
        json!({"thread": {"id": NATIVE_ID, "turns": []}, "turnsBackwardsCursor": null,
                    "itemsBackwardsCursor": null}),
    )
}
