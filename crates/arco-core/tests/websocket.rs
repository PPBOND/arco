#[cfg(feature = "claude")]
#[path = "fixtures/claude.rs"]
mod claude;
#[cfg(feature = "codex")]
#[path = "fixtures/codex.rs"]
mod codex;
#[cfg(feature = "codex")]
#[path = "fixtures/codex_side_chat.rs"]
mod codex_side_chat;
mod fixtures;

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::{BufRead, Write},
    net::SocketAddr,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use arco_agent_api::Agent;
use arco_core::{Core, home::Home, registry::Registry, server::Server};
use fixtures::Fake;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

const REMOTE_HOST: &str = "arco.example.test:8443";
const REMOTE_ORIGIN: &str = "https://arco.example.test:8443";

fn main() {
    if run_fixture_process() {
        return;
    }
    let mode = std::env::args().nth(1);
    let review_browser = mode.as_deref() == Some("--workspace-review-fixture");
    let reopen = mode.as_deref() == Some("--workspace-review-reopen");
    let fixture_root = if review_browser || reopen {
        std::env::args_os().nth(2).map(std::path::PathBuf::from)
    } else {
        None
    };
    assert!(!reopen || fixture_root.is_some());
    let temp = fixture_root.is_none().then(|| tempfile::tempdir().unwrap());
    let resolved = configure_home(
        fixture_root
            .as_deref()
            .or_else(|| temp.as_ref().map(tempfile::TempDir::path))
            .unwrap(),
    );
    let path = resolved.as_path();
    let cwd = path.join("workspace");
    if reopen {
        assert!(cwd.join(".git").exists());
        assert!(path.join(".claude/fake-transcript").is_file());
        assert!(path.join(".arco/config.json").is_file());
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(browser_fixture(path, &cwd));
        return;
    }
    if fixture_root.is_some() {
        assert!(fs::read_dir(path).unwrap().next().is_none());
    }
    let browser = review_browser || mode.as_deref() == Some("--browser-fixture");
    seed_workspace(path, &cwd, browser, review_browser);
    let (fake_bin, marker_port) = configure_serve(path, browser);
    let before = tree(path);
    run_suite(path, &cwd, &fake_bin, marker_port, browser);
    assert_eq!(before, tree(path));
    assert!(path.join(".arco/config.json").exists());
    assert!(path.join(".arco/state.json").exists());
    assert!(path.join(".arco/raw").is_dir());
    assert!(path.join(".arco/index-v7.db").is_file());
}

fn run_fixture_process() -> bool {
    #[cfg(feature = "codex")]
    if std::env::args().nth(1).as_deref() == Some("app-server") {
        if let Some(log) = std::env::var_os("ARCO_FAKE_CODEX_SIDE_LOG") {
            codex_side_chat::fake(std::path::PathBuf::from(log));
        } else {
            codex::fake();
        }
        return true;
    }
    #[cfg(feature = "claude")]
    if std::env::args().nth(1).as_deref() == Some("-p") {
        claude::fake();
        return true;
    }
    #[cfg(feature = "claude")]
    if std::env::args().nth(1).as_deref() == Some("--claude-steer-fixture") {
        let root = tempfile::tempdir().unwrap();
        configure_home(root.path());
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(claude::managed_steer());
        return true;
    }
    if let Some(port) = std::env::var_os("ARCO_TEST_TAILSCALE_PORT") {
        fake_tailscale(port.to_str().unwrap());
        return true;
    }
    #[cfg(feature = "codex")]
    let mode = std::env::args().nth(1);
    #[cfg(feature = "codex")]
    if mode.as_deref() == Some("--codex-questions-fixture") {
        let root = tempfile::tempdir().unwrap();
        configure_home(root.path());
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(30), codex::questions())
                    .await
                    .unwrap();
            });
        return true;
    }
    #[cfg(feature = "codex")]
    if mode.as_deref() == Some("--codex-manager-fixture") {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(codex::manager());
        return true;
    }
    #[cfg(feature = "codex")]
    if mode.as_deref() == Some("--codex-side-chat-fixture") {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(codex_side_chat::exercise());
        return true;
    }
    false
}

fn configure_home(root: &Path) -> std::path::PathBuf {
    // Temp paths can be spelled through a symlink (macOS) or an 8.3 short name (Windows).
    let canonical = root.canonicalize().unwrap();
    let resolved = match canonical
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
    {
        Some(plain) => std::path::PathBuf::from(plain),
        None => canonical,
    };
    let path = resolved.as_path();
    // SAFETY: this harness-free test is still single-threaded, before Tokio starts.
    unsafe {
        std::env::set_var("HOME", path);
        std::env::set_var("USERPROFILE", path);
        std::env::remove_var("ARCO_HOME");
        std::env::remove_var("ARCO_WEB_DIR");
        std::env::set_var("ARCO_TEST_LAN_ADDRESS", "127.0.0.1");
    }
    resolved
}

fn seed_workspace(path: &Path, cwd: &Path, browser: bool, review_browser: bool) {
    fs::create_dir_all(cwd).unwrap();
    fs::write(cwd.join(".gitignore"), "ignored.rs\n").unwrap();
    fs::write(cwd.join("file.rs"), "sentinel").unwrap();
    fs::write(cwd.join("ignored.rs"), "sentinel").unwrap();
    for agent_dir in [".claude", ".codex", ".gemini", ".agents", ".devin"] {
        fs::create_dir(path.join(agent_dir)).unwrap();
        fs::write(path.join(agent_dir).join("sentinel"), agent_dir).unwrap();
    }

    if review_browser {
        workspace_review_fixture(cwd);
    }
    // The browser smoke scrolls a history longer than one page back to its first item.
    let transcript = if browser {
        let mut transcript = (1..=450)
            .map(|line| format!("History line {line}\n"))
            .collect::<String>();
        if review_browser {
            transcript.push_str("[Open review source](nested/notes.txt#L3)\n");
            let absolute = cwd
                .join("sub/café.md")
                .to_string_lossy()
                .replace('\\', "/")
                .replace(' ', "%20")
                .replace('é', "%C3%A9");
            let slash = if absolute.starts_with('/') { "" } else { "/" };
            transcript.push_str(&format!(
                "[Open absolute Markdown](file://{slash}{absolute}#L1)\n"
            ));
        }
        transcript
    } else {
        "\n\n".to_owned()
    };
    fs::write(path.join(".claude/fake-transcript"), transcript).unwrap();
}

fn configure_serve(path: &Path, browser: bool) -> (std::path::PathBuf, u16) {
    let fake_bin = path.join("bin");
    fs::create_dir(&fake_bin).unwrap();
    let exe = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    fs::copy(std::env::current_exe().unwrap(), fake_bin.join(exe)).unwrap();
    let marker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let marker_port = marker.local_addr().unwrap().port();
    drop(marker);
    if !browser {
        let paths = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(fake_bin.clone()).chain(std::env::split_paths(&paths)),
        )
        .unwrap();
        // SAFETY: configure the isolated fixture before starting any worker threads.
        unsafe {
            std::env::set_var("PATH", path);
            std::env::set_var("ARCO_TEST_TAILSCALE_PORT", marker_port.to_string());
        }
    }
    (fake_bin, marker_port)
}

fn run_suite(path: &Path, cwd: &Path, fake_bin: &Path, marker_port: u16, browser: bool) {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            if browser {
                browser_fixture(path, cwd).await;
                return;
            }
            // This suite runs hundreds of RPCs and repeatedly starts a local
            // Serve fixture. Negative loopback probes take longer on Windows.
            // Keep the per-operation deadlines inside exercise unchanged.
            let suite_seconds = if cfg!(windows) { 90 } else { 30 };
            tokio::time::timeout(
                Duration::from_secs(suite_seconds),
                exercise(path, cwd, fake_bin, marker_port),
            )
            .await
            .unwrap();
            #[cfg(feature = "claude")]
            tokio::time::timeout(Duration::from_secs(30), claude::exercise())
                .await
                .unwrap();
            #[cfg(feature = "codex")]
            tokio::time::timeout(Duration::from_secs(30), codex::exercise())
                .await
                .unwrap();
            #[cfg(feature = "codex")]
            tokio::time::timeout(Duration::from_secs(30), codex_side_chat::exercise())
                .await
                .unwrap();
        });
}

async fn browser_fixture(path: &Path, cwd: &Path) {
    let fake = Arc::new(Fake {
        starts: Default::default(),
        cwd: cwd.to_owned(),
        prompts: Default::default(),
        attaches: Default::default(),
        detaches: Default::default(),
        shutdowns: Default::default(),
        background: Arc::new(true.into()),
        authenticated: Default::default(),
        history_path: path.join(".claude/fake-transcript"),
        reads: Default::default(),
        option_reads: Default::default(),
        items: Default::default(),
        rolled_back: Default::default(),
        steering: Default::default(),
        finish_steer: Default::default(),
    });
    let authenticated = fake.authenticated.clone();
    let home = Home::open(path.join(".arco"), path.to_owned()).unwrap();
    let registry = Registry::new([fake as Arc<dyn Agent>]).unwrap();
    let server = Server::bind(Core::new(home, registry), Some(0))
        .await
        .unwrap();
    println!("{}", server.local_url());
    std::io::stdout().flush().unwrap();
    server
        .serve(async move {
            let _ = tokio::task::spawn_blocking(move || {
                for line in std::io::stdin()
                    .lock()
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    assert_eq!(line, "complete-sign-in");
                    authenticated.store(true, Ordering::Relaxed);
                    println!("sign-in completed");
                }
            })
            .await;
        })
        .await
        .unwrap();
}

fn fake_tailscale(port: &str) {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let marker = format!("127.0.0.1:{port}");
    match args.as_slice() {
        ["status", "--json"] => println!(
            "{}",
            json!({"BackendState": "Running", "Self": {"DNSName": "arco.example.test."}, "CurrentTailnet": {"MagicDNSEnabled": true}, "CertDomains": ["arco.example.test"]})
        ),
        ["serve", "status", "--json"] => {
            let existing = json!({"TCP":{"443":{"HTTPS":true}}});
            // The fixture polls a normally absent local marker. Windows may
            // spend seconds retrying each refused connection.
            let address: SocketAddr = marker.parse().unwrap();
            if let Ok(mut connection) =
                std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200))
            {
                use std::io::Read;
                let mut target = String::new();
                connection.read_to_string(&mut target).unwrap();
                let mut status = existing;
                status["Foreground"] = json!({"arco":{
                    "TCP":{"8443":{"HTTPS":true}},
                    "Web":{(REMOTE_HOST):{"Handlers":{"/":{"Proxy":target}}}}
                }});
                println!("{status}");
            } else {
                println!("{existing}");
            }
        }
        ["serve", "--https=8443", target] => {
            let stop = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
                .join(".arco/stop-serve-fixture");
            let signal = std::net::TcpListener::bind(marker).unwrap();
            for mut connection in signal.incoming().flatten() {
                if fs::remove_file(&stop).is_ok() {
                    return;
                }
                connection.write_all(target.as_bytes()).unwrap();
            }
        }
        _ => panic!("Unexpected fake Tailscale invocation: {args:?}"),
    }
}

struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: VecDeque<Value>,
    session: String,
}

impl Client {
    async fn connect(addr: SocketAddr, session: &str, origin: &str) -> Self {
        let (socket, _) = connect_async(ws_request(addr, origin)).await.unwrap();
        Self {
            socket,
            next_id: 0,
            events: VecDeque::new(),
            session: session.into(),
        }
    }

    async fn recv(&mut self) -> Value {
        let frame = self.socket.next().await.unwrap().unwrap();
        serde_json::from_str(frame.to_text().unwrap()).unwrap()
    }

    async fn wait_closed(&mut self) {
        self.wait_closed_within(Duration::from_secs(2)).await;
    }

    async fn wait_closed_within(&mut self, timeout: Duration) {
        tokio::time::timeout(timeout, async {
            while let Some(Ok(message)) = self.socket.next().await {
                if matches!(message, Message::Close(_)) {
                    break;
                }
            }
        })
        .await
        .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send_request(method, params).await;
        self.recv_response(id).await
    }

    async fn send_request(&mut self, method: &str, mut params: Value) -> u64 {
        if method == "app.hello" {
            params["session"] = json!(self.session);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.socket
            .send(Message::Text(
                json!({"id": id, "method": method, "params": params})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        id
    }

    async fn recv_response(&mut self, id: u64) -> Value {
        loop {
            let frame = self.recv().await;
            if frame["id"] == id {
                return frame;
            }
            assert!(frame["event"].is_string(), "{frame}");
            self.events.push_back(frame);
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params).await;
        assert!(response["error"].is_null(), "{method}: {response}");
        response["result"].clone()
    }

    async fn thread_event(&mut self, id: &str) -> (u64, Value) {
        self.until_event(id, |_| true).await
    }

    async fn until_agent_auth(&mut self, state: &str) {
        loop {
            let frame = match self.events.pop_front() {
                Some(frame) => frame,
                None => self.recv().await,
            };
            if frame["event"] == "agents.updated"
                && frame["data"]["agents"][0]["auth"]["state"] == state
            {
                return;
            }
        }
    }

    async fn until_event(&mut self, id: &str, predicate: impl Fn(&Value) -> bool) -> (u64, Value) {
        loop {
            let frame = match self.events.pop_front() {
                Some(frame) => frame,
                None => self.recv().await,
            };
            if frame["event"] == "thread.event"
                && frame["data"]["threadId"] == id
                && predicate(&frame["data"]["event"])
            {
                return (
                    frame["data"]["seq"].as_u64().unwrap(),
                    frame["data"]["event"].clone(),
                );
            }
        }
    }
}

fn ws_request(
    addr: SocketAddr,
    origin: &str,
) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    let mut request = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("origin", HeaderValue::from_str(origin).unwrap());
    if let Some(host) = origin.strip_prefix("https://") {
        request
            .headers_mut()
            .insert("host", HeaderValue::from_str(host).unwrap());
    }
    request
}

struct HttpReply {
    status: u16,
    body: Value,
}

async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> HttpReply {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let body = body.map(|value| value.to_string()).unwrap_or_default();
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("host"))
    {
        request.push_str(&format!("Host: {addr}\r\n"));
    }
    for (key, value) in headers {
        request.push_str(&format!("{key}: {value}\r\n"));
    }
    request.push_str(&format!(
        "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut data = Vec::new();
    socket.read_to_end(&mut data).await.unwrap();
    let data = String::from_utf8(data).unwrap();
    let (headers, body) = data.split_once("\r\n\r\n").unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(!headers.to_ascii_lowercase().contains("\r\nset-cookie:"));
    HttpReply {
        status,
        body: serde_json::from_str(body).unwrap_or(Value::Null),
    }
}

fn tree(path: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, output: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap();
            if relative.starts_with(".arco") {
                continue;
            }
            let directory = path.is_dir();
            output.insert(
                relative.to_string_lossy().into_owned(),
                (!directory).then(|| fs::read(&path).unwrap()),
            );
            if directory {
                walk(root, &path, output);
            }
        }
    }
    let mut output = BTreeMap::new();
    walk(path, path, &mut output);
    output
}

#[path = "websocket/review.rs"]
mod review;
use review::*;
#[path = "websocket/scenario.rs"]
mod scenario;
use scenario::*;
#[path = "websocket/delivery.rs"]
mod delivery;
use delivery::*;
#[path = "websocket/proxy.rs"]
mod proxy;
use proxy::*;
#[path = "websocket/lan.rs"]
mod lan;
use lan::*;
