#[path = "backend_mail.rs"]
mod mail;
pub(crate) use mail::Deltas;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use arco_core::{
    Core,
    server::{DesktopFrame, DesktopReply},
};
#[cfg(windows)]
use arco_mobile::packet;
use arco_proto::{
    ThreadSummary,
    rpc::{ServerEvent, ThreadItemsResult, ThreadOpenResult, ThreadsListResult},
};
use cpui::Waker;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc as queue, oneshot, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type WebSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
pub(crate) const OPEN_PAGE_LIMIT: u32 = 50;
pub(crate) const REMOTE_OPEN_PAGE_LIMIT: u32 = 12;
pub(crate) const EARLIER_PAGE_LIMIT: u32 = 200;

fn trace_lifecycle(enabled: bool, phase: &str, started: Option<Instant>) {
    if enabled {
        let current = std::thread::current();
        eprintln!(
            "arco-native: lifecycle phase={phase} thread={} thread_id={:?} elapsed_ms={:.1}",
            current.name().unwrap_or("unnamed"),
            current.id(),
            started.map_or(0., |at| at.elapsed().as_secs_f64() * 1000.),
        );
    }
}

enum Socket {
    #[cfg(windows)]
    Ssh(Box<crate::remote_project::link::Link>),
    /// An authenticated binary RPC circuit to a paired computer.
    #[cfg(windows)]
    Relay(Box<arco_mobile::Connection>),
    Web(Box<WebSocket>),
    Desktop(arco_core::server::DesktopConnection),
    #[cfg(test)]
    Channel {
        incoming: queue::UnboundedReceiver<Message>,
        outgoing: queue::UnboundedSender<Message>,
    },
}

enum Incoming {
    #[cfg(windows)]
    Packet(packet::Kind, u64, Vec<u8>),
    Message(Message),
    Desktop(DesktopFrame),
}

enum Outgoing {
    Text(String),
    #[cfg(windows)]
    Packet(Vec<u8>),
}

enum Received {
    Reply(Reply),
    Event(Arc<ServerEvent>),
    Other,
}

/// Route large replies without allocating a Value tree for the entire history.
/// The result slice shares the WebSocket message until typed decoding finishes.
struct WireReply {
    id: Option<u64>,
    error: Option<Value>,
    text: tokio_tungstenite::tungstenite::Utf8Bytes,
    result: Option<std::ops::Range<usize>>,
}

impl WireReply {
    fn raw(&self) -> &str {
        self.result
            .clone()
            .and_then(|range| self.text.get(range))
            .unwrap_or("null")
    }

    fn parse(text: tokio_tungstenite::tungstenite::Utf8Bytes) -> Result<Received> {
        #[derive(serde::Deserialize)]
        struct Header<'a> {
            id: Option<u64>,
            error: Option<Value>,
            event: Option<serde::de::IgnoredAny>,
            #[serde(borrow)]
            result: Option<&'a serde_json::value::RawValue>,
        }
        let event = |source: &str| {
            serde_json::from_str(source).map_or(Received::Other, |e| Received::Event(Arc::new(e)))
        };
        if text.starts_with(r#"{"event":"#) {
            return Ok(event(&text));
        }
        let Header {
            id,
            error,
            event: tag,
            result,
        } = serde_json::from_str(&text)?;
        if tag.is_some() {
            return Ok(event(&text));
        }
        let result = result.map(|value| {
            // Borrowed RawValue is a contiguous substring of this exact UTF-8 input.
            let raw = value.get();
            let start = raw.as_ptr() as usize - text.as_ptr() as usize;
            start..start + raw.len()
        });
        Ok(Received::Reply(Reply::Json(Self {
            id,
            error,
            text,
            result,
        })))
    }
}

enum Reply {
    #[cfg(windows)]
    Binary(u64, Vec<u8>),
    #[cfg(windows)]
    Asset(u64, packet::Asset),
    Json(WireReply),
    /// The result is either the JSON text the core produced or, for history, the value itself.
    Desktop(DesktopReply),
}

impl Reply {
    fn id(&self) -> Option<u64> {
        match self {
            #[cfg(windows)]
            Self::Binary(id, _) | Self::Asset(id, _) => Some(*id),
            Self::Json(packet) => packet.id,
            Self::Desktop(reply) => Some(reply.id()),
        }
    }

    fn error(&self) -> Option<RpcError> {
        match self {
            #[cfg(windows)]
            Self::Binary(..) | Self::Asset(..) => None,
            Self::Json(packet) => packet.error.as_ref().map(|error| RpcError {
                code: error["code"].as_str().unwrap_or("internal").into(),
                message: error["message"].as_str().unwrap_or("Request failed").into(),
            }),
            Self::Desktop(DesktopReply::Json(reply)) => reply.error().map(|error| RpcError {
                code: match serde_json::to_value(error.code) {
                    Ok(Value::String(code)) => code,
                    _ => "internal".into(),
                },
                message: error.message.clone(),
            }),
            Self::Desktop(DesktopReply::Opened(..) | DesktopReply::Items(..)) => None,
        }
    }

    fn result<T: serde::de::DeserializeOwned>(self) -> Result<T> {
        Ok(match self {
            #[cfg(windows)]
            Self::Binary(_, body) => packet::decode(&body)?,
            #[cfg(windows)]
            Self::Asset(..) => bail!("Unexpected file reply"),
            Self::Json(packet) => serde_json::from_str(packet.raw())?,
            Self::Desktop(DesktopReply::Json(reply)) => {
                serde_json::from_str(reply.result().unwrap_or("null"))?
            }
            // Only a generic `threads.open` or `threads.items` call reaches here, which wants JSON.
            Self::Desktop(DesktopReply::Opened(_, snapshot)) => {
                serde_json::from_value(serde_json::to_value(*snapshot)?)?
            }
            Self::Desktop(DesktopReply::Items(_, page)) => {
                serde_json::from_value(serde_json::to_value(page)?)?
            }
        })
    }

    fn snapshot(self) -> Result<Box<ThreadOpenResult>> {
        match self {
            Self::Desktop(DesktopReply::Opened(_, snapshot)) => Ok(snapshot),
            reply => reply.result(),
        }
    }

    fn page(self) -> Result<ThreadItemsResult> {
        match self {
            Self::Desktop(DesktopReply::Items(_, page)) => Ok(page),
            reply => reply.result(),
        }
    }

    /// The guard values a relay host adds to an open reply.
    fn relay_actions(&self) -> Option<arco_proto::rpc::RelayActions> {
        #[cfg(windows)]
        if let Self::Binary(_, body) = self {
            return packet::decode(body).ok();
        }
        let Self::Json(packet) = self else {
            return None;
        };
        serde_json::from_str(packet.raw()).ok()
    }

    fn opened_thread(&self) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct Opened {
            thread: Thread,
        }
        #[derive(serde::Deserialize)]
        struct Thread {
            id: String,
        }
        match self {
            #[cfg(windows)]
            Self::Binary(_, body) => packet::decode::<Opened>(body).ok().map(|v| v.thread.id),
            #[cfg(windows)]
            Self::Asset(..) => None,
            Self::Json(packet) => serde_json::from_str::<Opened>(packet.raw())
                .ok()
                .map(|v| v.thread.id),
            Self::Desktop(DesktopReply::Json(reply)) => {
                serde_json::from_str::<Opened>(reply.result()?)
                    .ok()
                    .map(|opened| opened.thread.id)
            }
            Self::Desktop(DesktopReply::Opened(_, snapshot)) => Some(snapshot.thread.id.clone()),
            Self::Desktop(DesktopReply::Items(..)) => None,
        }
    }
}

impl Socket {
    async fn next(&mut self) -> Option<Result<Incoming>> {
        match self {
            #[cfg(windows)]
            Self::Ssh(link) => link
                .next()
                .await
                .map(|r| r.map(|s| Incoming::Message(Message::Text(s.into())))),
            // The connection keeps a partly received message across select cancellation.
            #[cfg(windows)]
            Self::Relay(connection) => Some(
                connection
                    .recv_packet()
                    .await
                    .map(|(kind, id, body)| Incoming::Packet(kind, id, body)),
            ),
            Self::Web(socket) => socket
                .next()
                .await
                .map(|message| message.map(Incoming::Message).map_err(Into::into)),
            Self::Desktop(socket) => socket
                .recv()
                .await
                .map(|frame| Ok(Incoming::Desktop(frame))),
            #[cfg(test)]
            Self::Channel { incoming, .. } => incoming
                .recv()
                .await
                .map(|message| Ok(Incoming::Message(message))),
        }
    }

    async fn send(&mut self, message: Outgoing) -> Result<()> {
        match (self, message) {
            #[cfg(windows)]
            (Self::Ssh(link), Outgoing::Text(text)) => link.send(&text).await,
            #[cfg(windows)]
            (Self::Relay(connection), Outgoing::Packet(bytes)) => {
                connection.send_bytes(&bytes).await
            }
            (Self::Web(socket), Outgoing::Text(text)) => socket
                .send(Message::Text(text.into()))
                .await
                .map_err(Into::into),
            (Self::Desktop(socket), Outgoing::Text(text)) => {
                socket.send(text).await.map_err(anyhow::Error::msg)
            }
            #[cfg(test)]
            (Self::Channel { outgoing, .. }, Outgoing::Text(text)) => outgoing
                .send(Message::Text(text.into()))
                .map_err(Into::into),
            #[cfg(windows)]
            _ => bail!("Unsupported transport frame"),
        }
    }
}

enum Endpoint {
    Web(String, Value),
    Desktop(arco_core::server::DesktopConnector),
}

impl Endpoint {
    async fn connect(&self) -> Result<(Socket, Value)> {
        match self {
            Self::Web(url, session) => {
                let (socket, _) = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    tokio_tungstenite::connect_async(url),
                )
                .await??;
                Ok((Socket::Web(Box::new(socket)), session.clone()))
            }
            Self::Desktop(connector) => {
                let socket = connector.connect();
                let session = json!(socket.session());
                Ok((Socket::Desktop(socket), session))
            }
        }
    }
}

/// What one backend serves. The window's own backend hosts the local core. A paired computer
/// shown in the same window has a backend of its own that reaches that computer's core over the
/// relay and never starts a core here.
#[derive(Clone)]
pub(crate) enum Target {
    Local,
    #[cfg(windows)]
    Computer(crate::relay::Computer),
}

#[derive(Debug)]
pub enum Command {
    Subscriptions(Vec<String>),
    Catalog(Value),
    More(Value),
    Open(u64, String),
    /// Reads a conversation again with a longer page, which reaches what is loaded of it.
    Reopen(u64, String),
    Earlier(u64, String, u64, u64),
    Rpc(u64, &'static str, Value),
    Submission(u64, &'static str, Arc<Value>),
}

pub enum Update {
    Connected(arco_proto::rpc::AppInfo),
    DesktopReady(arco_proto::rpc::AppInfo, Value),
    Disconnected(String),
    ThreadFailed(u64, String, String),
    Core(
        std::sync::Weak<Core>,
        tokio::runtime::Handle,
        Option<Box<crate::drafts::Worker>>,
    ),
    Badge(u32),
    Language(Option<String>),
    Notify(arco_proto::rpc::NotifyParams),
    More(Vec<ThreadSummary>, Option<String>, bool),
    Opened(u64, Box<crate::history_load::Opening>),
    Earlier(u64, ThreadItemsResult),
    Event(Arc<ServerEvent>),
    Deltas(Deltas),
    Failed(String),
    Stopped(String),
    Reply(u64, Value),
    History(u64, HistoryReply),
    #[cfg(windows)]
    Asset(u64, packet::Asset),
    Rejected(u64, String, String),
    SideChatRejected(u64, String, String),
    SideChatOpenDeferred(u64),
    /// Why a paired computer could not be reached or verified, for the computer's own view.
    #[cfg(windows)]
    Computer(arco_mobile::Failure),
}

// Secondary history reads have ordinary RPC ids and share the reliable reply budget.
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum HistoryReply {
    Opened(Box<ThreadOpenResult>),
    Items(ThreadItemsResult),
    Json(Value),
}

impl From<Value> for HistoryReply {
    fn from(value: Value) -> Self {
        Self::Json(value)
    }
}

impl HistoryReply {
    pub(crate) fn json(self) -> serde_json::Result<Value> {
        match self {
            Self::Json(value) => Ok(value),
            other => serde_json::to_value(other),
        }
    }
    pub(crate) fn opened(self) -> serde_json::Result<ThreadOpenResult> {
        match self {
            Self::Opened(open) => Ok(*open),
            other => serde_json::from_value(other.json()?),
        }
    }
    pub(crate) fn items(self) -> serde_json::Result<ThreadItemsResult> {
        match self {
            Self::Items(page) => Ok(page),
            other => serde_json::from_value(other.json()?),
        }
    }
}

impl Update {
    pub(crate) fn event(event: ServerEvent) -> Self {
        Self::Event(Arc::new(event))
    }

    #[cfg(test)]
    pub(crate) fn opened(generation: u64, page: ThreadOpenResult) -> Self {
        Self::Opened(
            generation,
            Box::new(crate::history_load::Opening::new(page, None)),
        )
    }
}

/// Shared only by a computer and its own relay circuit. Zero means no successful sample.
#[derive(Default, Clone)]
pub(crate) struct RelayLatency(Arc<std::sync::atomic::AtomicU32>);

impl RelayLatency {
    pub(crate) fn millis(&self) -> Option<u32> {
        std::num::NonZeroU32::new(self.0.load(Ordering::Relaxed)).map(|n| n.get())
    }

    pub(crate) fn record(&self, elapsed: std::time::Duration) {
        let ms = elapsed.as_millis().clamp(1, u32::MAX as u128) as u32;
        self.0.store(ms, Ordering::Relaxed);
    }

    fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

struct Mailbox {
    tx: mail::Sender,
    scheduled: Arc<AtomicBool>,
    waker: Waker,
}

impl Mailbox {
    async fn post(&self, update: Update) {
        if self.tx.send(update).await && !self.scheduled.swap(true, Ordering::AcqRel) {
            self.waker.wake();
        }
    }
}

type EarlyBackend = (Backend, Arc<std::sync::OnceLock<Waker>>);
static EARLY: std::sync::Mutex<Option<EarlyBackend>> = std::sync::Mutex::new(None);

pub struct Backend {
    tx: Option<queue::UnboundedSender<Command>>,
    rx: mail::Receiver,
    scheduled: Arc<AtomicBool>,
    deferred_until: Option<Instant>,
    resume: Option<watch::Sender<Option<Instant>>>,
    worker: Option<JoinHandle<()>>,
    stop: Option<oneshot::Sender<()>>,
}

impl Backend {
    #[cfg(test)]
    pub(crate) fn recording() -> (Self, queue::UnboundedReceiver<Command>) {
        let (tx, commands) = queue::unbounded_channel();
        let (_, rx) = mail::channel();
        (
            Self {
                tx: Some(tx),
                rx,
                scheduled: Arc::new(AtomicBool::new(false)),
                deferred_until: None,
                resume: None,
                worker: None,
                stop: None,
            },
            commands,
        )
    }
    /// Starts the backend before the event loop runs, so the core starts while the window is
    /// created. Its waker relays to the app's once [`Self::start`] hands it over; anything posted
    /// before then stays scheduled for the first drain.
    pub fn prestart(visible: bool) {
        let target = Arc::new(std::sync::OnceLock::<Waker>::new());
        let relay = target.clone();
        let backend = Self::spawn(
            Waker::new(move || {
                if let Some(waker) = relay.get() {
                    waker.wake();
                }
            }),
            visible,
            Target::Local,
        );
        *EARLY.lock().unwrap_or_else(|e| e.into_inner()) = Some((backend, target));
    }

    /// The backend started by [`Self::prestart`], if any, released when the event loop ends
    /// without the app taking it.
    pub fn take_early() -> Option<Self> {
        EARLY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|(backend, _)| backend)
    }

    pub fn start(waker: Waker, visible: bool) -> Self {
        if let Some((backend, target)) = EARLY.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = target.set(waker);
            return backend;
        }
        Self::spawn(waker, visible, Target::Local)
    }

    /// The backend of a paired computer shown in this window.
    #[cfg(windows)]
    pub(crate) fn computer(waker: Waker, computer: crate::relay::Computer, visible: bool) -> Self {
        Self::spawn(waker, visible, Target::Computer(computer))
    }

    fn spawn(waker: Waker, visible: bool, target: Target) -> Self {
        // The in-process core shares the local workers; with two, its startup work could hold the
        // first replies back by 20-30 ms. A relay circuit only decodes replies and events.
        let runtime = match target {
            Target::Local => {
                let mut builder = tokio::runtime::Builder::new_multi_thread();
                builder.worker_threads(4);
                builder
            }
            #[cfg(windows)]
            Target::Computer(_) => tokio::runtime::Builder::new_current_thread(),
        };
        let name = match target {
            Target::Local => "arco-backend",
            #[cfg(windows)]
            Target::Computer(_) => "arco-computer",
        };
        let (commands, rx_commands) = queue::unbounded_channel();
        let (updates, rx) = mail::channel();
        let (stop, stopping) = oneshot::channel();
        let (resume, resuming) = watch::channel(None);
        let scheduled = Arc::new(AtomicBool::new(false));
        let mailbox = Mailbox {
            tx: updates,
            scheduled: scheduled.clone(),
            waker,
        };
        let trace = std::env::var_os("CPUI_TRACE").is_some();
        let worker = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                trace_lifecycle(trace, "backend-worker-started", None);
                let mut runtime = runtime;
                let result = runtime
                    .thread_name(name)
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .map(|runtime| {
                        let running = Instant::now();
                        runtime.block_on(async {
                            let service = async {
                                if let Err(error) =
                                    run(target, rx_commands, &mailbox, stopping, visible).await
                                {
                                    mailbox.post(Update::Stopped(format!("{error:#}"))).await;
                                }
                            };
                            tokio::join!(service, resume_updates(resuming, &mailbox.waker));
                        });
                        trace_lifecycle(trace, "backend-block-on-returned", Some(running));
                        let dropping = Instant::now();
                        trace_lifecycle(trace, "backend-runtime-drop-begin", None);
                        shutdown_runtime(runtime);
                        trace_lifecycle(trace, "backend-runtime-drop-end", Some(dropping));
                    });
                if let Err(e) = result
                    && mailbox.tx.startup_error(format!("{e:#}"))
                {
                    mailbox.scheduled.store(true, Ordering::Release);
                }
                mailbox.waker.wake();
            })
            .expect("Could not start native backend thread");
        Self {
            tx: Some(commands),
            rx,
            scheduled,
            deferred_until: None,
            resume: Some(resume),
            worker: Some(worker),
            stop: Some(stop),
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(sender) = &self.tx {
            let _ = sender.send(command);
        }
    }

    pub(crate) fn request_shutdown(&mut self) {
        if let Some(stop) = self.stop.take() {
            trace_lifecycle(
                std::env::var_os("CPUI_TRACE").is_some(),
                "backend-stop-requested",
                None,
            );
            let _ = stop.send(());
        }
        self.tx.take();
        self.resume.take();
    }

    /// Ends the connection of a view the user closed, without waiting for its thread. Nobody reads
    /// what still arrives.
    #[cfg(windows)]
    pub(crate) fn abandon(&mut self) {
        self.request_shutdown();
        self.rx.close();
    }

    pub(crate) fn shutdown_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub(crate) fn updates_drained(&self) -> bool {
        !self.scheduled.load(Ordering::Acquire)
    }

    pub(crate) fn begin_drain(&mut self, now: Instant) -> bool {
        if let Some(at) = self.deferred_until.filter(|at| now < *at) {
            self.wake_at(Some(at));
            return false;
        }
        self.deferred_until = None;
        true
    }
    pub(crate) fn next_update(&self) -> Option<Update> {
        if let Ok(update) = self.rx.try_recv() {
            return Some(update);
        }
        // Acquire a post that saw us scheduled before checking the lock-free readable hint.
        // A later post sees false and wakes the app itself.
        self.scheduled.swap(false, Ordering::AcqRel);
        let update = self.rx.try_recv().ok();
        if update.is_some() {
            self.scheduled.store(true, Ordering::Release);
        }
        update
    }
    #[cfg(windows)]
    pub(crate) fn ready_to_drain(&self, now: Instant) -> bool {
        !self.updates_drained() && self.deferred_until.is_none_or(|at| now >= at)
    }
    #[cfg(windows)]
    pub(crate) fn resume_foreground(&mut self) {
        self.deferred_until = None;
        self.wake_at(None);
    }
    pub(crate) fn defer_updates(&mut self, at: Instant) {
        self.deferred_until = Some(at);
        // An empty mailbox has an armed producer wake. Schedule a continuation only
        // for queued work, or when that producer subsequently hits the cooldown.
        if !self.updates_drained() {
            self.wake_at(Some(at));
        }
    }
    fn wake_at(&self, at: Option<Instant>) {
        if let Some(resume) = &self.resume {
            resume.send_if_modified(|previous| {
                if *previous == at {
                    return false;
                }
                *previous = at;
                true
            });
        }
    }
    #[cfg(test)]
    pub(crate) fn with_updates(updates: impl IntoIterator<Item = Update>) -> Self {
        let (tx, rx) = mail::channel();
        let mut queued = false;
        for update in updates {
            tx.prime(update);
            queued = true;
        }
        Self {
            tx: None,
            rx,
            scheduled: Arc::new(AtomicBool::new(queued)),
            deferred_until: None,
            resume: None,
            worker: None,
            stop: None,
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let trace = std::env::var_os("CPUI_TRACE").is_some();
        self.request_shutdown();
        self.rx.close();
        if let Some(worker) = self.worker.take() {
            let joining = Instant::now();
            trace_lifecycle(trace, "backend-worker-join-begin", None);
            let _ = worker.join();
            trace_lifecycle(trace, "backend-worker-join-end", Some(joining));
        }
    }
}

fn shutdown_runtime(runtime: tokio::runtime::Runtime) {
    // Core and agent shutdown has completed. A synchronous pipe read may still
    // be waiting on an inherited writer. Tokio cannot cancel that OS call.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
}

async fn resume_updates(mut resuming: watch::Receiver<Option<Instant>>, waker: &Waker) {
    loop {
        let at = *resuming.borrow_and_update();
        if let Some(at) = at {
            tokio::select! {
                changed = resuming.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    continue;
                }
                _ = tokio::time::sleep_until(at.into()) => waker.wake(),
            }
        }
        if resuming.changed().await.is_err() {
            return;
        }
    }
}

struct Client<'a> {
    remote_history: bool,
    socket: Socket,
    mailbox: &'a Mailbox,
    next: u64,
    desired: std::collections::BTreeSet<String>,
    // The core supersedes opens by thread, even across a pane and a child panel.
    waiting_opens: Vec<(u64, Command)>,
    /// Set on a relay circuit, whose host takes approvals and Stop only with guard values.
    relay: Option<Box<relay_guards::Relay>>,
    /// Takes the large reads of a paired computer whose host offers a circuit for them.
    content: Option<queue::UnboundedSender<Command>>,
    /// The reads which that circuit could not finish.
    returned: Option<queue::UnboundedReceiver<Command>>,
}

impl<'a> Client<'a> {
    fn new(socket: Socket, mailbox: &'a Mailbox) -> Self {
        Self {
            socket,
            remote_history: false,
            mailbox,
            next: 0,
            desired: Default::default(),
            waiting_opens: Vec::new(),
            relay: None,
            content: None,
            returned: None,
        }
    }
}

fn open_target(command: &Command) -> Option<&str> {
    match command {
        Command::Open(_, thread) | Command::Reopen(_, thread) => Some(thread),
        Command::Rpc(_, "threads.open", params) => params["threadId"].as_str(),
        _ => None,
    }
}

#[derive(Debug)]
struct RpcError {
    code: String,
    message: String,
}
impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}
impl std::error::Error for RpcError {}

#[cfg(test)]
mod tests;

#[path = "backend/connection.rs"]
mod connection;
use connection::*;
#[path = "backend/client.rs"]
mod client;

#[cfg(windows)]
#[path = "backend/content.rs"]
mod content;
pub(crate) use client::{STALE_REQUEST, STALE_TURN};
#[path = "backend/relay_guards.rs"]
mod relay_guards;
