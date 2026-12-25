//! A sign-in on another computer can end at a port of that computer: its page sends the browser to
//! `localhost`, where the agent's program waits. The browser runs here, so this window waits on the
//! same port and passes the request on.
use crate::{
    Conversation,
    application::{Asked, answer},
    assets,
};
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
const HEAD_BYTES: usize = 32 * 1024;

/// A request of the browser, and where its answer goes.
struct Call {
    path: String,
    answer: Sender<SignInCallbackResult>,
}

pub(crate) struct Waiting {
    port: u16,
    calls: Receiver<Call>,
    asked: Vec<(
        Option<Asked<SignInCallbackResult>>,
        Sender<SignInCallbackResult>,
    )>,
    until: Instant,
    /// Dropping it ends the thread that listens.
    _open: SyncSender<()>,
}

impl Waiting {
    fn start(port: u16, waker: Waker) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (send, calls) = mpsc::channel();
        let (open, closed) = mpsc::sync_channel::<()>(1);
        std::thread::Builder::new()
            .name("sign-in-callback".into())
            .spawn(move || {
                // Looks for a browser a few times a second until the window drops its end.
                while closed.recv_timeout(Duration::from_millis(60))
                    == Err(mpsc::RecvTimeoutError::Timeout)
                {
                    while let Ok((stream, _)) = listener.accept() {
                        let (send, waker) = (send.clone(), waker.clone());
                        let _ = std::thread::Builder::new()
                            .name("sign-in-request".into())
                            .spawn(move || drop(serve(stream, &send, &waker)));
                    }
                }
            })?;
        Ok(Self {
            port,
            calls,
            asked: Vec::new(),
            until: Instant::now() + PATIENCE,
            _open: open,
        })
    }
}

/// The path of a GET request.
fn requested(head: &str) -> Option<&str> {
    let path = head.lines().next()?.strip_prefix("GET ")?;
    let (path, version) = path.rsplit_once(' ')?;
    (version.starts_with("HTTP/1.") && path.starts_with('/')).then_some(path)
}

fn serve(mut stream: TcpStream, calls: &Sender<Call>, waker: &Waker) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut head = Vec::new();
    let mut part = [0; 4096];
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(&mut part)?;
        if read == 0 || head.len() > HEAD_BYTES {
            return Ok(());
        }
        head.extend_from_slice(&part[..read]);
    }
    let head = String::from_utf8_lossy(&head);
    let gone = || SignInCallbackResult {
        status: 502,
        body: "Arco could not reach the other computer.".into(),
        ..SignInCallbackResult::default()
    };
    let result = requested(&head).and_then(|path| {
        let (answer, answered) = mpsc::channel();
        let path = path.to_owned();
        calls.send(Call { path, answer }).ok()?;
        waker.wake();
        answered.recv_timeout(Duration::from_secs(40)).ok()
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
        if let Some(port) = self.callback_port.take()
            && self.callback.as_ref().is_none_or(|old| old.port != port)
        {
            self.callback = None;
            match Waiting::start(port, ui.waker()) {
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
        let Some(mut waiting) = self.callback.take() else {
            return;
        };
        while let Ok(Call { path, answer }) = waiting.calls.try_recv() {
            let params = json!({"port": waiting.port, "path": path});
            let asked = self.ask("agents.signInCallback", params);
            waiting.asked.push((Some(asked), answer));
        }
        waiting.asked.retain_mut(|(asked, browser)| {
            let Some(result) = answer(asked) else {
                return true;
            };
            if let Ok(result) = result {
                let _ = browser.send(result);
            }
            false
        });
        let now = Instant::now();
        let runs = self.product.accounts.signing_in()
            || self
                .product
                .mcp
                .as_ref()
                .is_some_and(|mcp| mcp.signing_in());
        if !runs && waiting.asked.is_empty() {
            waiting.until = waiting.until.min(now + GRACE);
        }
        if now < waiting.until {
            ui.request_repaint_after(waiting.until - now);
            self.callback = Some(waiting);
        }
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

    #[test]
    fn only_a_plain_request_for_a_page_is_passed_on() {
        assert_eq!(requested("GET /a?b=c d HTTP/1.1\r\n\r\n"), Some("/a?b=c d"));
        for other in ["POST / HTTP/1.1", "GET http://x/ HTTP/1.1", "GET /", ""] {
            assert_eq!(requested(other), None, "{other}");
        }
    }
}
