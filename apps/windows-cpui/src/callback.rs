//! A sign-in on another computer can end at a port of that computer: its page sends the browser to
//! `localhost`, where the agent's program waits. The browser runs here, so this window waits on the
//! same port and passes the request on.
use crate::{Conversation, application::Asked, assets};
use arco_proto::rpc::SignInCallbackResult;
use cpui::{Ui, Waker};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    time::{Duration, Instant},
};

/// No sign-in takes longer. The core gives up then as well.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
/// The browser can still ask for a last page once the agent is signed in.
const GRACE: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(40);
// Leave room for a redirect and the browser's speculative connections.
const MAX_REQUESTS: usize = 8;
const HEAD_BYTES: usize = 32 * 1024;

/// A request of the browser, and where its answer goes.
struct Call {
    path: String,
    expires: Instant,
    answer: Sender<SignInCallbackResult>,
}

pub(crate) struct Waiting {
    port: u16,
    calls: Receiver<Call>,
    asked: Vec<(Asked<SignInCallbackResult>, Sender<SignInCallbackResult>)>,
    /// The original deadline still applies if the sign-in event follows its RPC reply.
    limit: Instant,
    until: Instant,
    /// The listener wakes even a hidden window at expiry. Dropping this stops it.
    deadline: Sender<Instant>,
}

impl Waiting {
    fn start(port: u16, waker: Waker) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (send, calls) = mpsc::sync_channel(MAX_REQUESTS);
        let (deadline, changes) = mpsc::channel();
        let until = Instant::now() + PATIENCE;
        std::thread::Builder::new()
            .name("sign-in-callback".into())
            .spawn(move || {
                let mut wake = Some(until);
                let mut workers = Vec::<std::thread::JoinHandle<()>>::new();
                loop {
                    match changes.recv_timeout(Duration::from_millis(60)) {
                        Ok(at) => wake = Some(at),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if wake.take_if(|at| *at <= Instant::now()).is_some() {
                        waker.wake();
                    }
                    workers.retain(|worker| !worker.is_finished());
                    while workers.len() < MAX_REQUESTS
                        && let Ok((stream, _)) = listener.accept()
                    {
                        let (send, waker) = (send.clone(), waker.clone());
                        let Ok(worker) = std::thread::Builder::new()
                            .name("sign-in-request".into())
                            .spawn(move || drop(serve(stream, &send, &waker)))
                        else {
                            break;
                        };
                        workers.push(worker);
                    }
                }
            })?;
        Ok(Self {
            port,
            calls,
            asked: Vec::new(),
            limit: until,
            until,
            deadline,
        })
    }

    fn wait_until(&mut self, until: Instant) {
        if until != self.until {
            self.until = until;
            let _ = self.deadline.send(until);
        }
    }
}

/// The path of a GET request.
fn requested(head: &str) -> Option<&str> {
    let path = head.lines().next()?.strip_prefix("GET ")?;
    let (path, version) = path.rsplit_once(' ')?;
    (version.starts_with("HTTP/1.") && path.starts_with('/')).then_some(path)
}

fn read_path(mut stream: impl Read) -> std::io::Result<Option<String>> {
    let mut head = [0; HEAD_BYTES];
    let mut used = 0;
    let until = Instant::now() + Duration::from_secs(10);
    while used < head.len() && Instant::now() < until {
        let read = stream.read(&mut head[used..])?;
        if read == 0 {
            break;
        }
        // Only the last three old bytes can be part of a new terminator.
        let from = used.saturating_sub(3);
        used += read;
        if head[from..used].windows(4).any(|end| end == b"\r\n\r\n") {
            return Ok(requested(&String::from_utf8_lossy(&head[..used])).map(str::to_owned));
        }
    }
    Ok(None)
}

fn serve(mut stream: TcpStream, calls: &SyncSender<Call>, waker: &Waker) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let gone = || SignInCallbackResult {
        status: 502,
        body: "Arco could not reach the other computer.".into(),
        ..SignInCallbackResult::default()
    };
    let result = read_path(&mut stream)?.and_then(|path| {
        let (answer, answered) = mpsc::channel();
        let expires = Instant::now() + ANSWER_WAIT;
        let call = Call {
            path,
            expires,
            answer,
        };
        calls.try_send(call).ok()?;
        waker.wake();
        answered.recv_timeout(ANSWER_WAIT).ok()
    });
    stream.write_all(&response(&result.unwrap_or_else(gone)))
}

fn response(result: &SignInCallbackResult) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {} Arco\r\n", result.status);
    let kind = result.content_type.as_deref();
    let fields = [
        ("Content-Type", kind.or(Some("text/plain; charset=utf-8"))),
        ("Location", result.location.as_deref()),
        ("Cache-Control", Some("no-store")),
        ("Connection", Some("close")),
    ];
    for (name, value) in fields {
        // Nothing that the other computer said can start a line of its own.
        if let Some(value) = value.filter(|value| !value.contains(['\r', '\n'])) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", result.body.len()));
    head.push_str(&result.body);
    head.into_bytes()
}

impl Conversation {
    /// Opens the page of a sign-in that runs on the host.
    pub(crate) fn open_sign_in_page(&mut self, page: &str) {
        if self.remote_files() && self.full_access() {
            self.callback_port = arco_core::callback_port(page);
        }
        self.open_link(page);
    }

    pub(crate) fn poll_callback(&mut self, ui: &mut Ui<'_>) {
        if let Some(left) = self.pass_callbacks(ui.waker()) {
            ui.request_repaint_after(left);
        }
    }

    /// Keeps the sign-ins going while nothing is drawn here: the window is minimized or shows
    /// another computer until the user has finished in the browser.
    pub(crate) fn keep_sign_ins(&mut self, waker: Waker) {
        // An MCP reply can open a page. A hidden window may have no next frame to bind its port.
        self.release_mcp();
        self.pass_callbacks(waker);
    }

    /// Passes on what the browser asked for. Returns how long this goes on.
    fn pass_callbacks(&mut self, waker: Waker) -> Option<Duration> {
        if let Some(old) = &mut self.callback
            && self.callback_port == Some(old.port)
        {
            // Another sign-in, which began before the last one was forgotten.
            old.limit = Instant::now() + PATIENCE;
            old.wait_until(old.limit);
            self.callback_port = None;
        }
        if let Some(port) = self.callback_port.take() {
            match Waiting::start(port, waker) {
                Ok(waiting) => self.callback = Some(waiting),
                Err(_) => self.report(
                    if assets::language(&self.product.prefs).starts_with("zh") {
                        format!("登录结束后会回到端口 {port}，但它在这台电脑上正被占用。请关闭占用它的程序后重试。")
                    } else {
                        format!("The sign-in ends on port {port}, which another program uses on this PC. Close that program and try again.")
                    },
                ),
            }
        }
        let mut waiting = self.callback.take()?;
        if waiting.until <= Instant::now() {
            return None;
        }
        waiting.asked.retain_mut(|(asked, browser)| {
            let Some(result) = asked.poll() else {
                return true;
            };
            if let Ok(result) = result {
                let _ = browser.send(result);
            }
            false
        });
        // Wait for a reconnect only while the browser is still waiting for this answer.
        while self.product.connected
            && waiting.asked.len() < MAX_REQUESTS
            && let Ok(call) = waiting.calls.try_recv()
        {
            if call.expires <= Instant::now() {
                continue;
            }
            let params = json!({"port": waiting.port, "path": call.path});
            let asked = self.ask("agents.signInCallback", params);
            waiting.asked.push((asked, call.answer));
        }
        let now = Instant::now();
        let runs = self.product.accounts.signing_in()
            || self
                .product
                .mcp
                .as_ref()
                .is_some_and(|mcp| mcp.signing_in());
        if runs || !waiting.asked.is_empty() {
            waiting.wait_until(waiting.limit);
        } else {
            waiting.wait_until(waiting.until.min(now + GRACE));
        }
        let left = waiting.until.saturating_duration_since(now);
        if left.is_zero() {
            return None;
        }
        self.callback = Some(waiting);
        Some(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_of_the_browser_is_answered_by_the_other_computer() {
        let waiting = Waiting::start(0, Waker::new(|| {})).unwrap();
        let port = waiting.port;
        let browser = std::thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            let request = "GET /auth/callback?code=one HTTP/1.1\r\nHost: localhost\r\n\r\n";
            stream.write_all(request.as_bytes()).unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            reply
        });
        let call = waiting.calls.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(call.path, "/auth/callback?code=one");
        let result = SignInCallbackResult {
            status: 302,
            location: Some("http://localhost:1455/success".into()),
            content_type: Some("text/html\r\nX-Bad: 1".into()),
            body: "done".into(),
        };
        call.answer.send(result).unwrap();
        let reply = browser.join().unwrap();
        assert!(reply.starts_with("HTTP/1.1 302 "), "{reply}");
        assert!(reply.contains("\r\nLocation: http://localhost:1455/success\r\n"));
        assert!(!reply.contains("X-Bad") && reply.ends_with("\r\n\r\ndone"));
        // The port is free again once nobody waits.
        drop(waiting);
        let free = |_| {
            std::thread::sleep(Duration::from_millis(50));
            TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
        };
        assert!((0..40).any(free));
    }

    fn sign_in(app: &mut Conversation, runs: bool) {
        let sign_in = arco_proto::SignIn {
            agent_id: "codex".into(),
            ..Default::default()
        };
        let accounts = &mut app.product.accounts;
        accounts.sign_in_changed("codex".into(), runs.then_some(sign_in));
    }

    /// The user gives a sign-in up and starts it again at once. Codex always ends on the same port.
    #[test]
    fn a_sign_in_that_starts_again_is_waited_for() {
        let pass = |app: &mut Conversation| app.pass_callbacks(Waker::new(|| {}));
        let mut app = Conversation::default();
        app.callback_port = Some(0);
        // The page can arrive before the event that names the sign-in.
        assert!(pass(&mut app).is_some_and(|left| left <= GRACE));
        sign_in(&mut app, true);
        assert!(pass(&mut app) > Some(GRACE));
        let port = app.callback.as_ref().unwrap().port;
        sign_in(&mut app, false);
        assert!(pass(&mut app).is_some_and(|left| left <= GRACE));
        sign_in(&mut app, true);
        app.callback_port = Some(port);
        assert!(pass(&mut app) > Some(GRACE), "the port closes in seconds");
    }

    /// The browser comes back while the window shows this PC again.
    #[cfg(windows)]
    #[test]
    fn a_computer_in_the_background_passes_the_request_on() {
        let home = tempfile::tempdir().unwrap();
        let mut computer = Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        computer.backend = Some(backend);
        computer.product.connected = true;
        sign_in(&mut computer, true);
        let waiting = Waiting::start(0, Waker::new(|| {})).unwrap();
        let port = waiting.port;
        computer.callback = Some(waiting);
        let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
        let computer = Conversation::sample_computer(card, "Studio", home.path(), computer);
        let mut local = Conversation::sample_window(home.path());
        local.relay.sample_computer(computer);
        local.return_local();
        let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let request = b"GET /auth/callback?code=one HTTP/1.1\r\nHost: localhost\r\n\r\n";
        browser.write_all(request).unwrap();
        let passed = (0..200).any(|_| {
            use crate::backend::Command::Rpc;
            std::thread::sleep(Duration::from_millis(25));
            local.update_computers(Waker::new(|| {}));
            std::iter::from_fn(|| commands.try_recv().ok())
                .any(|command| matches!(command, Rpc(_, "agents.signInCallback", _)))
        });
        assert!(passed, "the browser waits for 40 s and gets an error");
    }

    /// The user finishes in the browser while the connection to the other computer is down.
    #[test]
    fn a_request_of_the_browser_waits_for_the_connection() {
        use crate::backend::Command::Rpc;
        let mut app = Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        sign_in(&mut app, true);
        let (sender, calls) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        let path = "/auth/callback?code=one".into();
        let expires = Instant::now() + ANSWER_WAIT;
        sender
            .send(Call {
                path,
                expires,
                answer,
            })
            .unwrap();
        let until = Instant::now() + PATIENCE;
        app.callback = Some(Waiting {
            port: 1455,
            calls,
            asked: Vec::new(),
            limit: until,
            until,
            deadline: mpsc::channel().0,
        });
        app.pass_callbacks(Waker::new(|| {}));
        assert!(commands.try_recv().is_err(), "it is lost on the way");
        // The browser still waits as well.
        let early = answered.try_recv().map(drop);
        assert_eq!(early, Err(mpsc::TryRecvError::Empty));
        sender
            .send(Call {
                path: "/expired".into(),
                expires: Instant::now(),
                answer: mpsc::channel().0,
            })
            .unwrap();
        app.product.connected = true;
        app.pass_callbacks(Waker::new(|| {}));
        let sent = commands.try_recv();
        assert!(
            matches!(sent, Ok(Rpc(_, "agents.signInCallback", p)) if p["path"] == "/auth/callback?code=one")
        );
        assert!(
            commands.try_recv().is_err(),
            "the second browser already timed out"
        );
    }

    #[test]
    fn a_hidden_callback_wakes_the_window_at_its_deadline() {
        let (wake, woke) = mpsc::channel();
        let mut waiting = Waiting::start(
            0,
            Waker::new(move || {
                let _ = wake.send(());
            }),
        )
        .unwrap();
        waiting.wait_until(Instant::now() + Duration::from_millis(20));
        woke.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(Instant::now() >= waiting.until);
    }

    #[test]
    fn callback_headers_stop_at_the_limit_even_across_reads() {
        let mut head = b"GET /done HTTP/1.1\r\nX-Test: ".to_vec();
        head.resize(HEAD_BYTES - 4, b'a');
        head.extend_from_slice(b"\r\n\r\n");
        for split in 1..=3 {
            let (left, right) = head.split_at(HEAD_BYTES - split);
            assert_eq!(
                read_path(left.chain(right)).unwrap().as_deref(),
                Some("/done")
            );
        }
        head.insert(HEAD_BYTES - 4, b'a');
        assert!(read_path(head.as_slice()).unwrap().is_none());
    }

    #[test]
    fn only_a_plain_request_for_a_page_is_passed_on() {
        assert_eq!(requested("GET /a?b=c d HTTP/1.1\r\n\r\n"), Some("/a?b=c d"));
        for other in ["POST / HTTP/1.1", "GET http://x/ HTTP/1.1", "GET /", ""] {
            assert_eq!(requested(other), None, "{other}");
        }
    }
}
