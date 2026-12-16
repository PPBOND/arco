use super::*;

pub(super) async fn exercise(path: &Path, cwd: &Path, fake_bin: &Path, marker_port: u16) {
    let fake = fixture_agent(path, cwd);
    let home = Home::discover().unwrap();
    assert_eq!(home.root(), path.join(".arco"));
    let local_token = home.local_token();
    let registry = || {
        Registry::new([fake.clone() as Arc<dyn Agent>])
            .unwrap()
            .watch_history("fake", vec![path.join(".claude")])
    };
    let core = exercise_recovery(home, &registry, path, &fake).await;
    let server = Server::bind(core, Some(0)).await.unwrap();
    let addr = server.address();
    assert_eq!(addr.ip().to_string(), "127.0.0.1");
    assert_eq!(
        server.local_url(),
        format!("http://{addr}/#token={local_token}")
    );
    let origin = format!("http://{addr}");
    let (stop, shutdown) = oneshot::channel();
    let serving = tokio::spawn(server.serve(async {
        let _ = shutdown.await;
    }));
    let (mut first, mut second, session) = connect_desktop(addr, &origin, &local_token).await;
    access::agent_catalogue(&mut first, cwd, &fake).await;
    let (replacement, marker) = pairing::exercise(
        addr,
        &mut first,
        &mut second,
        &session,
        path,
        cwd,
        marker_port,
    )
    .await;
    exercise_external_proxy(addr, &mut first, &session).await;
    exercise_lan(addr, &mut first, path, marker_port).await;
    let (id, recovery, _observer, _second) =
        exercise_thread_delivery(addr, &session, &mut first, second, &fake, cwd, fake_bin).await;
    let id = id.as_str();
    exercise_catalogue(&mut first, &fake, id, path, cwd, fake_bin).await;
    let retained = pair_before_restart(&mut first, addr).await;
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
    assert!(std::net::TcpStream::connect(&marker).is_err());
    let home = verify_persistence(id, &session, &fake, &local_token);
    exercise_restart(
        home,
        registry(),
        &session,
        &retained,
        &replacement,
        &fake,
        RestartCase { cwd, id, recovery },
    )
    .await;
}

#[path = "scenario/pairing.rs"]
mod pairing;
const PROXY_ORIGIN: &str = "https://restart.example.test";

fn fixture_agent(path: &Path, cwd: &Path) -> Arc<Fake> {
    fs::create_dir(path.join(".arco")).unwrap();
    fs::write(
        path.join(".arco/config.json"),
        json!({
            "agents": {"fake": {"enabled": true, "extraArgs": ["--fixture"], "env": {"CUSTOM": "local-value"}}},
            "customAcpAgents": [{"id": "example", "name": "Example", "command": "example", "env": {"CUSTOM": "custom-value"}}]
        }).to_string(),
    ).unwrap();
    Arc::new(Fake {
        starts: Default::default(),
        cwd: cwd.to_owned(),
        prompts: Default::default(),
        attaches: Default::default(),
        detaches: Default::default(),
        shutdowns: Default::default(),
        background: Default::default(),
        authenticated: Default::default(),
        history_path: path.join(".claude/fake-transcript"),
        reads: Default::default(),
        option_reads: Default::default(),
        items: Default::default(),
        rolled_back: Default::default(),
        steering: Default::default(),
        finish_steer: Default::default(),
    })
}

async fn exercise_recovery(
    home: Home,
    registry: &impl Fn() -> Registry,
    path: &Path,
    fake: &Fake,
) -> Arc<Core> {
    let core = Core::new(home, registry());
    for _ in 0..2 {
        arco_agent_api::drift::report("fake", "record", Some("unmapped_fixture"));
        core.refresh_history().await;
    }
    let log = fs::read_to_string(path.join(".arco/logs/core.log")).unwrap();
    assert_eq!(
        log.matches("Native format drift: fake record (unmapped_fixture)")
            .count(),
        1
    );
    core.refresh_history().await;
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
    core.refresh_history().await;
    assert_eq!(fake.reads.load(Ordering::Relaxed), 2);
    drop(core);
    let index = path.join(".arco/index-v7.db");
    fs::remove_file(&index).unwrap();
    let core = Core::new(Home::discover().unwrap(), registry());
    core.refresh_history().await;
    assert_eq!(fake.reads.load(Ordering::Relaxed), 4);
    drop(core);
    fs::write(&index, b"not a SQLite database").unwrap();
    let core = Core::new(Home::discover().unwrap(), registry());
    core.refresh_history().await;
    assert_eq!(fake.reads.load(Ordering::Relaxed), 6);
    drop(core);
    let core = Core::new(Home::discover().unwrap(), registry());
    assert_eq!(core.threads(Default::default()).unwrap().threads.len(), 2);
    core.refresh_history().await;
    assert_eq!(fake.reads.load(Ordering::Relaxed), 6);
    core
}

async fn connect_desktop(
    addr: SocketAddr,
    origin: &str,
    local_token: &str,
) -> (Client, Client, String) {
    access::reject_anonymous(addr, origin).await;
    let local = http(
        addr,
        "POST",
        "/api/auth/local",
        &[("Origin", origin)],
        Some(json!({"token": local_token})),
    )
    .await;
    assert_eq!(local.status, 200);
    let session = local.body["session"].as_str().unwrap().to_owned();
    assert_eq!(socket_error(addr, "http://untrusted.test").await, 403);
    assert_eq!(
        http(
            addr,
            "GET",
            "/api/auth/session",
            &[("Authorization", &format!("Bearer {session}"))],
            None
        )
        .await
        .body["remoteClient"],
        false
    );

    let mut first = Client::connect(addr, &session, origin).await;
    let mut second = Client::connect(addr, &session, origin).await;
    assert_eq!(first.call("app.hello", hello()).await["protocolVersion"], 1);
    second.call("app.hello", hello()).await;
    first.call("app.presence", json!({"visible": true})).await;
    assert_eq!(first.call("app.ping", json!({})).await, json!({}));
    (first, second, session)
}

async fn exercise_thread_delivery(
    addr: SocketAddr,
    session: &str,
    first: &mut Client,
    mut second: Client,
    fake: &Fake,
    cwd: &Path,
    fake_bin: &Path,
) -> (String, Value, Client, Client) {
    let (content, start) = threads::authenticate(cwd, first, fake, &mut second, fake_bin).await;
    let mut start = start;
    start["clientMessageId"] = json!("initial-message");
    let origin = format!("http://{addr}");
    let (thread, recovery, mut observer) =
        start_once(addr, session, &origin, first, &mut second, fake, start).await;
    let id = thread.as_str();
    let seq = threads::first_turn(first, id, &mut observer, fake, &content).await;
    threads::pending_attention(&mut second, id, seq, &content, first, fake).await;
    threads::resolve_queue(id, first, &mut second, &content, fake, seq).await;
    await_interrupt(&mut observer, first, &mut second, id).await;
    let second = reconnect_thread(first, second, &mut observer, fake, id, addr, session).await;
    (thread, recovery, observer, second)
}
async fn start_once(
    addr: SocketAddr,
    session: &str,
    origin: &str,
    first: &mut Client,
    second: &mut Client,
    fake: &Fake,
    start: Value,
) -> (String, Value, Client) {
    let mut recovery = start.clone();
    recovery["recoverOnly"] = json!(true);
    assert_eq!(
        second.request("threads.start", recovery.clone()).await["error"]["code"],
        "delivery_unknown"
    );
    assert_eq!(fake.starts.load(Ordering::Relaxed), 0);
    let mut observer = Client::connect(addr, session, origin).await;
    observer.call("app.hello", hello()).await;
    let (started, duplicate) = tokio::join!(
        first.call("threads.start", start.clone()),
        second.call("threads.start", start),
    );
    let id = started["thread"]["id"].as_str().unwrap();
    assert_eq!(id, "fake:live");
    assert_eq!(duplicate["thread"]["id"], id);
    assert_eq!(
        second.call("threads.start", recovery.clone()).await["thread"]["id"],
        id
    );
    assert_eq!(fake.starts.load(Ordering::Relaxed), 1);
    (id.to_owned(), recovery, observer)
}

async fn await_interrupt(observer: &mut Client, first: &mut Client, second: &mut Client, id: &str) {
    loop {
        let frame = observer.recv().await;
        if frame["event"] == "thread.completed" {
            assert_eq!(frame["data"]["thread"]["id"], id);
            break;
        }
    }
    second
        .call("threads.interrupt", json!({"threadId": id}))
        .await;
    loop {
        let (_, event) = first.thread_event(id).await;
        if event["item"]["stopReason"] == "cancelled" {
            break;
        }
    }
}

async fn reconnect_thread(
    first: &mut Client,
    mut second: Client,
    observer: &mut Client,
    fake: &Fake,
    id: &str,
    addr: SocketAddr,
    session: &str,
) -> Client {
    let origin = format!("http://{addr}");
    first
        .call(
            "threads.setOption",
            json!({"threadId": id, "optionId": "model", "value": "updated"}),
        )
        .await;
    let original = second.call("threads.open", json!({"threadId": id})).await;
    drop(second);
    let mut second = Client::connect(addr, session, &origin).await;
    second.call("app.hello", hello()).await;
    let reopened = second.call("threads.open", json!({"threadId": id})).await;
    assert_eq!(original, reopened);
    assert_eq!(reopened["thread"]["model"], "updated");
    first.call("threads.close", json!({"threadId": id})).await;
    first.events.clear();
    assert_eq!(
        first
            .request("threads.detach", json!({"threadId": id}))
            .await["error"]["code"],
        "background_work"
    );
    assert_eq!(fake.detaches.load(Ordering::Relaxed), 0);
    first
        .call("threads.detach", json!({"threadId": id, "force": true}))
        .await;
    fake.background.store(false, Ordering::Relaxed);
    threads::detach(&mut second, id, observer, &reopened, fake, first).await;
    threads::resume(&mut second, id, fake).await;
    threads::retry_after_login(first, &mut second, id).await;
    exercise_send_modes(fake, first, &mut second, id).await;
    second
}

async fn exercise_catalogue(
    first: &mut Client,
    fake: &Fake,
    id: &str,
    path: &Path,
    cwd: &Path,
    fake_bin: &Path,
) {
    let history = catalogue::older_pages(first).await;
    catalogue::refresh_history(fake, first, &history).await;
    catalogue::search_index(first).await;
    catalogue::archive_project(first, path, cwd).await;
    catalogue::hide_project(first, cwd, fake_bin).await;
    catalogue::child_threads(first, id, fake, cwd).await;
    let settings = first
        .call(
            "settings.update",
            json!({"patch": {"idleReleaseMinutes": 0, "remoteResume": true}}),
        )
        .await;
    assert_eq!(settings["idleReleaseMinutes"], 0);
    assert_eq!(settings["remoteResume"], true);
}

async fn pair_before_restart(first: &mut Client, addr: SocketAddr) -> String {
    first
        .call(
            "remote.set",
            json!({"enabled": true, "externalUrl": PROXY_ORIGIN}),
        )
        .await;
    let pairing = first.call("remote.createPairing", json!({})).await;
    let pairing_headers = [("Host", "restart.example.test"), ("Origin", PROXY_ORIGIN)];
    let paired_before_restart = http(
        addr,
        "POST",
        "/api/auth/pair",
        &pairing_headers,
        Some(json!({"code": pairing["code"], "deviceName": "Before restart"})),
    )
    .await;
    assert_eq!(paired_before_restart.status, 200);
    let retained_session = paired_before_restart.body["session"].as_str().unwrap();
    let mut paired = Client::connect(addr, retained_session, PROXY_ORIGIN).await;
    paired.call("app.hello", hello()).await;
    drop(paired);
    retained_session.to_owned()
}

fn verify_persistence(id: &str, session: &str, fake: &Fake, local_token: &str) -> Home {
    let home = Home::discover().unwrap();
    assert_eq!(home.settings().idle_release_minutes, 0);
    assert_eq!(home.local_token(), local_token);
    assert_eq!(fake.option_reads.load(Ordering::Relaxed), 1);
    let state = fs::read_to_string(home.root().join("state.json")).unwrap();
    assert!(!state.contains(session));
    assert_eq!(
        serde_json::from_str::<Value>(&state).unwrap()["threads"][id]["options"]["model"],
        "updated"
    );
    home
}

struct RestartCase<'a> {
    cwd: &'a Path,
    id: &'a str,
    recovery: Value,
}
async fn exercise_restart(
    home: Home,
    registry: Registry,
    session: &str,
    retained_session: &str,
    replacement_session: &str,
    fake: &Fake,
    case: RestartCase<'_>,
) {
    let restarted = Server::bind(Core::new(home, registry), Some(0))
        .await
        .unwrap();
    let restarted_addr = restarted.address();
    let (stop, shutdown) = oneshot::channel();
    let serving = tokio::spawn(restarted.serve(async {
        let _ = shutdown.await;
    }));
    let mut resumed =
        Client::connect(restarted_addr, session, &format!("http://{restarted_addr}")).await;
    resumed.call("app.hello", hello()).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while resumed.call("remote.status", json!({})).await["externalUrl"] != PROXY_ORIGIN {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Remote access did not resume at launch");
    let mut retained = Client::connect(restarted_addr, retained_session, PROXY_ORIGIN).await;
    assert_eq!(
        retained.call("app.hello", hello()).await["remoteClient"],
        true
    );
    let mut revoked_before_restart =
        Client::connect(restarted_addr, replacement_session, PROXY_ORIGIN).await;
    assert_eq!(
        revoked_before_restart.request("app.hello", hello()).await["error"]["code"],
        "unauthorized"
    );
    assert_no_replay(&mut resumed, fake, case).await;
    stop.send(()).unwrap();
    serving.await.unwrap().unwrap();
}

async fn assert_no_replay(resumed: &mut Client, fake: &Fake, case: RestartCase<'_>) {
    let RestartCase { cwd, id, recovery } = case;
    let prompt_count = fake.prompts.lock().unwrap().len();
    assert_eq!(
        resumed.request("threads.start", recovery).await["error"]["code"],
        "delivery_unknown"
    );
    assert_eq!(
        resumed
            .request(
                "threads.send",
                json!({"threadId": id, "content": [], "clientMessageId": "queued-message", "recoverOnly": true}),
            )
            .await["error"]["code"],
        "delivery_unknown"
    );
    assert_eq!(fake.starts.load(Ordering::Relaxed), 1);
    assert_eq!(fake.prompts.lock().unwrap().len(), prompt_count);
    assert_eq!(
        resumed.call("prefs.get", json!({})).await["prefs"]["theme"],
        "dark"
    );
    resumed
        .call("agents.options", json!({"agentId": "fake", "cwd": cwd}))
        .await;
    assert_eq!(fake.option_reads.load(Ordering::Relaxed), 1);
}
#[path = "scenario/access.rs"]
mod access;
#[path = "scenario/catalogue.rs"]
mod catalogue;
#[path = "scenario/threads.rs"]
mod threads;
#[path = "scenario/workspace.rs"]
mod workspace;
