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
    let thread = json!({"threadId": THREAD_ID});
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

    let send = |text: &str, mode: &str| json!({"threadId": THREAD_ID, "mode": mode, "content": [{"type":"text","text":text}]});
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
    client
        .call("threads.send", send("Finish native queue turn", "steer"))
        .await;
    loop {
        let frame = match client.events.pop_front() {
            Some(frame) => frame,
            None => client.recv().await,
        };
        if frame["event"] == "thread.completed" {
            break;
        }
    }

    client
        .call(
            "threads.send",
            json!({"threadId": THREAD_ID, "content": [{"type":"text","text":"Message 3"}]}),
        )
        .await;
    loop {
        let frame = match client.events.pop_front() {
            Some(frame) => frame,
            None => client.recv().await,
        };
        if frame["event"] == "thread.completed" {
            break;
        }
    }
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
    drop((client, observer));
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();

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
    println!("Codex rollback WebSocket fixture passed");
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
        Registry::from_settings(&serde_json::from_value(config.clone()).unwrap()).unwrap(),
    );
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
            "thread/turns/list" => {
                assert_eq!(params["threadId"], NATIVE_ID);
                let turns = (1..=remaining)
                    .map(|index| json!({"id": format!("turn-{index}"), "status": "completed"}))
                    .collect::<Vec<_>>();
                json!({"data": turns})
            }
            "thread/items/list" => {
                assert_eq!(params["threadId"], NATIVE_ID);
                let turn_id = params["turnId"].as_str().unwrap();
                let index: usize = turn_id.strip_prefix("turn-").unwrap().parse().unwrap();
                assert!(index <= remaining);
                json!({"data": [{"item": {"type":"userMessage", "id": format!("user-{index}"),
                    "content": [{"type":"text", "text": format!("Message {index}")}]}}]})
            }
            "thread/resume" => {
                assert_eq!(
                    params,
                    &json!({"threadId": NATIVE_ID, "excludeTurns": true,
                    "initialTurnsPage": {"limit": 1, "itemsView": "notLoaded"}})
                );
                loaded = true;
                json!({"thread": {"id": NATIVE_ID, "status": {"type": "idle"}}})
            }
            "turn/start" => {
                assert!(loaded);
                assert_eq!(params["threadId"], NATIVE_ID);
                remaining += 1;
                let turn = format!("turn-{remaining}");
                fs::write(&saved, remaining.to_string()).unwrap();
                send(
                    json!({"method":"turn/started","params":{"threadId":NATIVE_ID,"turn":{"id":turn}}}),
                );
                send(
                    json!({"method":"item/completed","params":{"threadId":NATIVE_ID,"turnId":turn,"item":{
                        "type":"userMessage","id":format!("user-{remaining}"),"content":params["input"]
                    }}}),
                );
                if params["input"][0]["text"] == "Hold queue fixture turn" {
                    active = Some(turn.clone());
                    json!({"turn":{"id":turn,"status":"inProgress"}})
                } else {
                    send(
                        json!({"method":"turn/completed","params":{"threadId":NATIVE_ID,"turn":{"id":turn,"status":"completed"}}}),
                    );
                    json!({"turn":{"id":turn,"status":"completed"}})
                }
            }
            "turn/steer" => {
                let turn = active.clone().unwrap();
                assert_eq!(params["expectedTurnId"], turn);
                if params["input"][0]["text"] == "Reject queued steering" {
                    send(
                        json!({"id": message["id"], "error": {"code": -32602, "message": "Steer rejected"}}),
                    );
                    continue;
                }
                send(
                    json!({"method":"item/completed","params":{"threadId":NATIVE_ID,"turnId":turn,
                    "item":{"type":"userMessage","id":"steered-in-fixture","content":params["input"]}}}),
                );
                send(
                    json!({"method":"turn/completed","params":{"threadId":NATIVE_ID,"turn":{"id":turn,"status":"completed"}}}),
                );
                active = None;
                json!({"turnId":turn})
            }
            "thread/revert" => {
                assert!(loaded);
                let target = params["beforeTurnId"].as_str().unwrap();
                assert_eq!(
                    params,
                    &json!({"threadId": NATIVE_ID, "beforeTurnId": target})
                );
                remaining = match target {
                    "turn-2" => 1,
                    "turn-1" => 0,
                    "missing-turn" => {
                        send(
                            json!({"id": message["id"], "error": {"code": -32602, "message": "Unknown turn"}}),
                        );
                        continue;
                    }
                    _ => panic!("Unexpected rollback target {target}"),
                };
                fs::write(&saved, remaining.to_string()).unwrap();
                send(json!({"method": "thread/reverted", "params": {"threadId": NATIVE_ID}}));
                json!({"thread": {"id": NATIVE_ID, "turns": []}, "turnsBackwardsCursor": null,
                    "itemsBackwardsCursor": null})
            }
            "thread/unsubscribe" => {
                assert_eq!(params, &json!({"threadId": NATIVE_ID}));
                assert!(loaded);
                loaded = false;
                json!({"status": "unsubscribed"})
            }
            method => panic!("Unexpected Codex method {method}"),
        };
        send(json!({"id": message["id"], "result": response}));
    }
}
