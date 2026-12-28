//! One explicitly opened development window. Pairing and approval stay in Grant.
mod cdp;
mod launch;
#[cfg(test)]
mod tests;

use cpui::Waker;
use reqwest::Url;
use serde_json::Value;
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Semaphore, mpsc, oneshot},
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BrowserKind {
    Chrome,
    Edge,
}

type Problem = (&'static str, &'static str);
const DISCONNECTED: Problem = ("外部浏览器已断开", "External browser disconnected");
const START: Problem = (
    "无法启动独立浏览器窗口",
    "Could not start a separate browser window",
);
const INVALID: Problem = (
    "请使用不含凭据的 HTTP 或 HTTPS 测试页面",
    "Use an HTTP or HTTPS test page without credentials",
);
const LOAD_FAILED: Problem = ("外部页面加载失败", "The external page failed to load");
const REJECTED: Problem = (
    "外部浏览器拒绝了操作",
    "The external browser rejected the operation",
);
const TIMED_OUT: Problem = (
    "外部浏览器操作超时，结果未知，请检查页面",
    "External browser operation timed out. The outcome is unknown. Check the page.",
);
const CHANGED: &str = "Page or authorization changed";
const MAX_WINDOWS: usize = 4;
static WINDOWS: Semaphore = Semaphore::const_new(MAX_WINDOWS);
static COMPLETIONS: AtomicU64 = AtomicU64::new(0);
thread_local! {
    // Allow the last cancellation on the UI thread to cover process exit and profile retries.
    static CLEANUP_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

impl super::Browser {
    pub(crate) fn external_cleanup_pending() -> bool {
        WINDOWS.available_permits() < MAX_WINDOWS
            && CLEANUP_DEADLINE
                .get()
                .is_some_and(|until| Instant::now() < until)
    }
}

fn message((zh, en): Problem) -> String {
    if crate::assets::current_language().starts_with("zh") {
        zh
    } else {
        en
    }
    .into()
}

fn page_url(input: &str) -> Result<String, Problem> {
    if input.len() > 8192
        || input.contains(['\\', '\r', '\n', '\t', '\0'])
        || !input.contains("://")
    {
        return Err(INVALID);
    }
    let url = Url::parse(input).map_err(|_| INVALID)?;
    if !super::allowed_url(&url)
        || url
            .host_str()
            .is_some_and(|host| host.split('.').next() == Some(super::preview::SCHEME))
        || url.as_str().len() > 8192
    {
        return Err(INVALID);
    }
    // Keep login callbacks and Arco's own bearer fragments out of a new profile.
    let sensitive = |url: &Url| {
        url.query_pairs().any(|(key, _)| {
            [
                "token",
                "access_token",
                "id_token",
                "refresh_token",
                "password",
                "api_key",
                "apikey",
                "code",
                "client_secret",
                "authorization",
                "auth",
                "access_key",
                "signature",
            ]
            .iter()
            .any(|name| key.eq_ignore_ascii_case(name))
        })
    };
    if sensitive(&url)
        || url.fragment().is_some_and(|fragment| {
            if !fragment.contains('=') {
                return false;
            }
            let mut parsed = url.clone();
            parsed.set_query(Some(&fragment.replace('?', "&")));
            sensitive(&parsed)
        })
    {
        return Err(INVALID);
    }
    Ok(url.into())
}

#[derive(Default)]
struct Status {
    url: Option<String>,
    error: Option<Problem>,
}

struct Shared {
    epoch: Arc<AtomicU64>,
    status: Mutex<Status>,
    finished: AtomicBool,
    pub(super) diagnostics: Mutex<super::diagnostics::Log>,
    ownership: AtomicU64,
    reset: tokio::sync::Notify,
    wake: Waker,
}

impl Shared {
    fn new(wake: Waker) -> Self {
        Self {
            epoch: Arc::default(),
            status: Mutex::default(),
            finished: AtomicBool::new(false),
            diagnostics: Mutex::default(),
            ownership: AtomicU64::new(0),
            reset: tokio::sync::Notify::new(),
            wake,
        }
    }

    fn reset(&self) {
        self.ownership.fetch_add(1, Ordering::AcqRel);
        self.diagnostics.lock().unwrap().clear();
        self.reset.notify_one();
    }

    fn revoke(&self, error: Option<Problem>) {
        let mut status = self.status.lock().unwrap();
        self.epoch.fetch_add(1, Ordering::AcqRel);
        let changed = status.url.take().is_some() || error != status.error;
        status.error = error;
        drop(status);
        self.reset();
        if changed {
            self.wake.wake();
        }
    }

    fn ready(&self, url: String) {
        *self.status.lock().unwrap() = Status {
            url: Some(url),
            error: None,
        };
        self.wake.wake();
    }

    fn finish(&self) {
        self.finished.store(true, Ordering::Release);
        COMPLETIONS.fetch_add(1, Ordering::Release);
        self.wake.wake();
    }
}

type Reply = Box<dyn FnOnce(Result<Value, String>) + Send>;

struct Call {
    generation: u64,
    ownership: u64,
    deadline: Instant,
    method: &'static str,
    params: Value,
    reply: Option<Reply>,
}

impl Call {
    fn current(&self, state: &Shared) -> bool {
        self.generation == state.epoch.load(Ordering::Acquire)
            && self.ownership == state.ownership.load(Ordering::Acquire)
    }

    fn complete(mut self, result: Result<Value, String>) {
        self.reply.take().unwrap()(result);
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        // Cancellation also finishes requests already accepted into the bounded queue.
        if let Some(reply) = self.reply.take() {
            reply(Err(CHANGED.into()));
        }
    }
}

pub(super) struct External {
    kind: BrowserKind,
    shared: Arc<Shared>,
    observed: Cell<u64>,
    sender: mpsc::Sender<Call>,
    _stop: oneshot::Sender<()>,
    #[cfg(test)]
    worker: Option<std::thread::JoinHandle<bool>>,
}

impl Drop for External {
    fn drop(&mut self) {
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        if !self.finished() {
            CLEANUP_DEADLINE.set(Some(Instant::now() + Duration::from_secs(6)));
        }
        // Dropping _stop cancels even a pending handshake or evaluation.
    }
}

impl External {
    pub(super) fn launch(kind: BrowserKind, url: &str, wake: Waker) -> Result<Self, String> {
        let url = page_url(url).map_err(message)?;
        Self::spawn(kind, wake, move |state, queue, cancelled| {
            launch::run(kind, &url, state, queue, cancelled)
        })
    }

    fn spawn(
        kind: BrowserKind,
        wake: Waker,
        run: impl FnOnce(&Shared, mpsc::Receiver<Call>, oneshot::Receiver<()>) -> Result<(), Problem>
        + Send
        + 'static,
    ) -> Result<Self, String> {
        let slot = WINDOWS
            .try_acquire()
            .map_err(|_| message(("请先关闭一个独立窗口", "Close a development window first")))?;
        let (sender, queue) = mpsc::channel(4);
        let (stop, cancelled) = oneshot::channel();
        let shared = Arc::new(Shared::new(wake));
        let state = shared.clone();
        let _worker = std::thread::Builder::new()
            .name("arco-external-browser".into())
            .spawn(move || {
                let result = run(&state, queue, cancelled);
                if let Err(problem) = result {
                    state.revoke(Some(problem));
                }
                drop(slot);
                state.finish();
                result.is_ok()
            })
            .map_err(|_| message(START))?;
        Ok(Self {
            kind,
            shared,
            observed: Cell::new(0),
            sender,
            _stop: stop,
            #[cfg(test)]
            worker: Some(_worker),
        })
    }

    pub(super) fn kind(&self) -> BrowserKind {
        self.kind
    }

    pub(super) fn finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    pub(super) fn completion_revision() -> u64 {
        COMPLETIONS.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn test_window() -> (Self, impl FnOnce()) {
        let shared = Arc::new(Shared::new(Waker::new(|| {})));
        shared.revoke(Some(DISCONNECTED));
        let (sender, _) = mpsc::channel(1);
        let (stop, _) = oneshot::channel();
        let window = Self {
            kind: BrowserKind::Chrome,
            shared: shared.clone(),
            observed: Cell::new(0),
            sender,
            _stop: stop,
            worker: None,
        };
        (window, move || shared.finish())
    }

    pub(super) fn epoch(&self) -> Arc<AtomicU64> {
        self.shared.epoch.clone()
    }

    pub(super) fn diagnostics(&self) -> &Mutex<super::diagnostics::Log> {
        &self.shared.diagnostics
    }

    pub(super) fn reset(&self) {
        self.shared.reset();
    }

    pub(super) fn url(&self) -> Option<String> {
        let status = self.shared.status.lock().unwrap();
        self.observed.set(self.shared.epoch.load(Ordering::Acquire));
        status.url.clone()
    }

    pub(super) fn error(&self) -> Option<String> {
        self.shared.status.lock().unwrap().error.map(message)
    }

    /// The caller checks ownership and approval after reading url(). Never retarget a
    /// request if a reload committed between that check and the send.
    pub(super) fn call(
        &self,
        method: &'static str,
        params: Value,
        reply: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> bool {
        let generation = self.observed.get();
        if !cdp::allowed(method, &params)
            || self.shared.status.lock().unwrap().url.is_none()
            || generation != self.shared.epoch.load(Ordering::Acquire)
        {
            return false;
        }
        let Ok(permit) = self.sender.try_reserve() else {
            return false;
        };
        permit.send(Call {
            generation,
            ownership: self.shared.ownership.load(Ordering::Acquire),
            deadline: Instant::now() + Duration::from_secs(9),
            method,
            params,
            reply: Some(Box::new(reply)),
        });
        true
    }
}
