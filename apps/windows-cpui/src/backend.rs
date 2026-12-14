#[path = "backend_mail.rs"]
mod mail;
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
    Web(Box<WebSocket>),
    Desktop(arco_core::server::DesktopConnection),
    #[cfg(test)]
    Channel {
        incoming: queue::UnboundedReceiver<Message>,
        outgoing: queue::UnboundedSender<Message>,
    },
}

enum Incoming {
    Message(Message),
    Desktop(DesktopFrame),
}

enum Received {
    Reply(Reply),
    Event(Arc<ServerEvent>),
    Other,
}

/// A reply parsed only once its command knows the result type.
enum Reply {
    Json(Value),
    /// The result is either the JSON text the core produced or, for history, the value itself.
    Desktop(DesktopReply),
}

impl Reply {
    fn id(&self) -> Option<u64> {
        match self {
            Self::Json(packet) => packet["id"].as_u64(),
            Self::Desktop(reply) => Some(reply.id()),
        }
    }

    fn error(&self) -> Option<RpcError> {
        match self {
            Self::Json(packet) => packet.get("error").map(|error| RpcError {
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
            Self::Json(mut packet) => serde_json::from_value(packet["result"].take())?,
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
            Self::Json(packet) => packet
                .pointer("/result/thread/id")
                .and_then(Value::as_str)
                .map(str::to_owned),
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

    async fn send(&mut self, message: Message) -> Result<()> {
        match self {
            Self::Web(socket) => socket.send(message).await.map_err(Into::into),
            Self::Desktop(socket) => {
                let Message::Text(text) = message else {
                    bail!("Unsupported desktop transport frame")
                };
                socket
                    .send(text.to_string())
                    .await
                    .map_err(anyhow::Error::msg)
            }
            #[cfg(test)]
            Self::Channel { outgoing, .. } => outgoing.send(message).map_err(Into::into),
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

#[derive(Debug)]
pub enum Command {
    Subscriptions(Vec<String>),
    Catalog(Value),
    More(Value),
    Open(u64, String),
    Earlier(u64, String, u64, u64),
    Rpc(u64, &'static str, Value),
}

pub enum Update {
    Connected(arco_proto::rpc::AppInfo),
    Disconnected(String),
    ThreadFailed(u64, String, String),
    Core(std::sync::Weak<Core>, tokio::runtime::Handle),
    Badge(u32),
    Language(Option<String>),
    Notify(arco_proto::rpc::NotifyParams),
    More(Vec<ThreadSummary>, Option<String>, bool),
    Opened(u64, Box<ThreadOpenResult>),
    Earlier(u64, ThreadItemsResult),
    Event(Arc<ServerEvent>),
    Deltas(mail::Deltas),
    Failed(String),
    Stopped(String),
    Reply(u64, Value),
    Rejected(u64, String, String),
}

impl Update {
    pub(crate) fn event(event: ServerEvent) -> Self {
        Self::Event(Arc::new(event))
    }

    #[cfg(test)]
    pub(crate) fn opened(generation: u64, page: ThreadOpenResult) -> Self {
        Self::Opened(generation, Box::new(page))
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
        Self::spawn(waker, visible)
    }

    fn spawn(waker: Waker, visible: bool) -> Self {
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
            .name("arco-backend".into())
            .spawn(move || {
                trace_lifecycle(trace, "backend-worker-started", None);
                let result = tokio::runtime::Builder::new_multi_thread()
                    // The in-process core shares these workers; with two, its startup work could
                    // hold the first replies back by 20-30 ms.
                    .worker_threads(4)
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .map(|runtime| {
                        let running = Instant::now();
                        runtime.block_on(async {
                            let service = async {
                                if let Err(error) =
                                    run(rx_commands, &mailbox, stopping, visible).await
                                {
                                    mailbox.post(Update::Stopped(format!("{error:#}"))).await;
                                }
                            };
                            tokio::join!(service, resume_updates(resuming, &mailbox.waker));
                        });
                        trace_lifecycle(trace, "backend-block-on-returned", Some(running));
                        let dropping = Instant::now();
                        trace_lifecycle(trace, "backend-runtime-drop-begin", None);
                        drop(runtime);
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

    pub(crate) fn shutdown_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub(crate) fn updates_drained(&self) -> bool {
        !self.scheduled.load(Ordering::Acquire)
    }

    pub(crate) fn begin_drain(&mut self, now: Instant) -> bool {
        if self.deferred_until.is_some_and(|at| now < at) {
            return false;
        }
        self.deferred_until = None;
        self.scheduled.store(true, Ordering::Release);
        true
    }
    pub(crate) fn next_update(&self) -> Option<Update> {
        if let Ok(update) = self.rx.try_recv() {
            return Some(update);
        }
        // Rearm before checking again so a concurrent post is either consumed or wakes the app.
        self.scheduled.store(false, Ordering::Release);
        let update = self.rx.try_recv().ok();
        if update.is_some() {
            self.scheduled.store(true, Ordering::Release);
        }
        update
    }
    pub(crate) fn defer_updates(&mut self, at: Instant) {
        self.deferred_until = Some(at);
        if let Some(resume) = &self.resume {
            resume.send_replace(Some(at));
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

async fn run(
    mut commands: queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    mut stopping: oneshot::Receiver<()>,
    visible: bool,
) -> Result<()> {
    let trace = std::env::var_os("CPUI_TRACE").is_some();
    let core_started = Instant::now();
    let handle = crate::core_host::start().await?;
    trace_lifecycle(trace, "core-started", Some(core_started));
    mailbox
        .post(Update::Core(
            handle.embedded_core,
            tokio::runtime::Handle::current(),
        ))
        .await;
    let url = handle.url;
    #[cfg(windows)]
    let desktop_connector = handle
        .desktop_connector
        .filter(|_| std::env::var("CPUI_DIAGNOSTIC_TRANSPORT").as_deref() != Ok("websocket"));
    #[cfg(not(windows))]
    let desktop_connector: Option<arco_core::server::DesktopConnector> = None;
    let mut shutdown = handle.shutdown;
    let mut badge = handle.badge_rx;
    let mut language = handle.language_rx;
    let mut notifications = handle.notify_rx;
    drop(handle.theme_rx);
    if let Some(badge) = &badge {
        let count = *badge.borrow();
        mailbox.post(Update::Badge(count)).await;
    }
    if let Some(language) = &language {
        let locale = language.borrow().clone();
        mailbox.post(Update::Language(locale)).await;
    }
    let work = async {
        if let Some(connector) = desktop_connector {
            trace_lifecycle(trace, "transport-in-process", None);
            return connections(
                Endpoint::Desktop(connector),
                &mut commands,
                mailbox,
                visible,
            )
            .await;
        }
        let (auth_url, socket_url, token) = api_urls(&url)?;
        trace_lifecycle(trace, "transport-websocket", None);
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        let authenticating = Instant::now();
        let auth = loop {
            let result = async {
                let auth = http
                    .post(&auth_url)
                    .json(&json!({"token":token}))
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<arco_proto::rpc::AuthSession>()
                    .await?;
                if auth.remote_client || auth.session.is_empty() || auth.session.len() > 4096 {
                    bail!("The desktop requires a valid local core session");
                }
                Ok::<_, anyhow::Error>(auth)
            }
            .await;
            match result {
                Ok(auth) => break auth,
                Err(error) => {
                    mailbox
                        .post(Update::Disconnected(format!("{error:#}")))
                        .await;
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        };
        trace_lifecycle(trace, "local-http-authenticated", Some(authenticating));
        connections(
            Endpoint::Web(socket_url, json!(auth.session)),
            &mut commands,
            mailbox,
            visible,
        )
        .await
    };
    let completion = async {
        if let Some(shutdown) = &mut shutdown {
            shutdown.stopped().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let desktop = async {
        loop {
            tokio::select! {
                count = watch_change(&mut badge) => mailbox.post(Update::Badge(count)).await,
                locale = watch_change(&mut language) => mailbox.post(Update::Language(locale)).await,
                notification = next_notification(&mut notifications) => mailbox.post(Update::Notify(notification)).await,
            }
        }
    };
    let result = tokio::select! {
        result=work=>result,
        _=&mut stopping=>{
            trace_lifecycle(trace, "backend-stop-received", None);
            Ok(())
        },
        _=completion=>Err(anyhow::anyhow!("Core stopped")),
        _=desktop=>unreachable!(),
    };
    if let Some(shutdown) = shutdown {
        let stopping = Instant::now();
        trace_lifecycle(trace, "backend-core-stop-begin", None);
        shutdown.stop().await;
        trace_lifecycle(trace, "backend-core-stop-end", Some(stopping));
    }
    result
}

async fn watch_change<T: Clone>(rx: &mut Option<tokio::sync::watch::Receiver<T>>) -> T {
    loop {
        if let Some(receiver) = rx {
            if receiver.changed().await.is_ok() {
                return receiver.borrow_and_update().clone();
            }
            *rx = None;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

async fn next_notification(
    rx: &mut Option<tokio::sync::broadcast::Receiver<arco_proto::rpc::NotifyParams>>,
) -> arco_proto::rpc::NotifyParams {
    loop {
        if let Some(receiver) = rx {
            match receiver.recv().await {
                Ok(notification) => return notification,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => *rx = None,
            }
        } else {
            std::future::pending::<()>().await;
        }
    }
}

fn api_urls(input: &str) -> Result<(String, String, String)> {
    let url = reqwest::Url::parse(input).context("Invalid desktop core URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("Desktop core URL must use HTTP or HTTPS");
    }
    let token = url
        .fragment()
        .and_then(|s| s.strip_prefix("token="))
        .filter(|s| !s.is_empty())
        .context("Missing local launch token")?
        .to_owned();
    let origin = url.origin().ascii_serialization();
    let socket = origin.replacen("http", "ws", 1);
    Ok((
        format!("{origin}/api/auth/local"),
        format!("{socket}/api/ws"),
        token,
    ))
}

async fn connections(
    endpoint: Endpoint,
    commands: &mut queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    visible: bool,
) -> Result<()> {
    loop {
        if commands.is_closed() && commands.is_empty() {
            return Ok(());
        }
        let connecting = Instant::now();
        let result = async {
            let (socket, session) = endpoint.connect().await?;
            let mut client = Client {
                socket,
                mailbox,
                next: 0,
                desired: Default::default(),
            };
            let info = client
                .call(
                    "app.hello",
                    json!({"clientName":"Arco","protocolVersion":1,"session":session}),
                )
                .await?;
            client
                .call("app.presence", json!({"visible":visible}))
                .await?;
            trace_lifecycle(
                std::env::var_os("CPUI_TRACE").is_some(),
                "endpoint-hello-complete",
                Some(connecting),
            );
            mailbox.post(Update::Connected(info.result()?)).await;
            client.serve(commands).await
        }
        .await;
        if result.is_ok() {
            return result;
        }
        mailbox
            .post(Update::Disconnected(format!("{}", result.unwrap_err())))
            .await;
        while let Ok(command) = commands.try_recv() {
            reject(
                mailbox,
                command,
                "delivery_unknown",
                "Connection lost; check the original receipt before sending again",
            )
            .await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn reject(mailbox: &Mailbox, command: Command, code: &str, message: &str) {
    match command {
        Command::Subscriptions(_) => {}
        Command::Rpc(id, ..) => {
            mailbox
                .post(Update::Rejected(id, code.into(), message.into()))
                .await
        }
        Command::Open(g, ..) | Command::Earlier(g, ..) => {
            mailbox
                .post(Update::ThreadFailed(g, code.into(), message.into()))
                .await
        }
        _ => mailbox.post(Update::Failed(message.into())).await,
    }
}

struct Client<'a> {
    socket: Socket,
    mailbox: &'a Mailbox,
    next: u64,
    desired: std::collections::BTreeSet<String>,
}

impl Client<'_> {
    async fn close_unwanted(&mut self, thread: &str) -> Result<()> {
        if self.desired.contains(thread) {
            return Ok(());
        }
        self.next += 1;
        self.socket
            .send(Message::Text(
                json!({
                    "id": self.next, "method": "threads.close", "params": {"threadId": thread}
                })
                .to_string()
                .into(),
            ))
            .await
    }

    async fn subscriptions(&mut self, ids: Vec<String>) -> Result<()> {
        let desired = ids.into_iter().filter(|id| !id.is_empty()).collect();
        let previous = std::mem::replace(&mut self.desired, desired);
        for thread in previous
            .difference(&self.desired)
            .cloned()
            .collect::<Vec<_>>()
        {
            self.close_unwanted(&thread).await?;
        }
        Ok(())
    }

    async fn receive(&mut self) -> Result<Received> {
        let frame = self
            .socket
            .next()
            .await
            .context("Core connection closed")??;
        match frame {
            Incoming::Desktop(DesktopFrame::Reply(reply)) => {
                Ok(Received::Reply(Reply::Desktop(reply)))
            }
            Incoming::Desktop(DesktopFrame::Event(event)) => Ok(Received::Event(event)),
            Incoming::Message(Message::Text(text)) => {
                let packet: Value = serde_json::from_str(&text)?;
                if packet.get("event").is_some() {
                    Ok(serde_json::from_value(packet)
                        .map_or(Received::Other, |event| Received::Event(Arc::new(event))))
                } else {
                    Ok(Received::Reply(Reply::Json(packet)))
                }
            }
            Incoming::Message(Message::Close(_)) => bail!("Core connection closed"),
            Incoming::Message(_) => Ok(Received::Other),
        }
    }

    async fn deliver(&self, frame: Received) -> Option<Reply> {
        match frame {
            Received::Reply(reply) => Some(reply),
            Received::Event(event) => {
                self.mailbox.post(Update::Event(event)).await;
                None
            }
            Received::Other => None,
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Reply> {
        self.next += 1;
        let id = self.next;
        self.socket
            .send(Message::Text(
                json!({"id":id,"method":method,"params":params})
                    .to_string()
                    .into(),
            ))
            .await?;
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let frame = self.receive().await?;
                let Some(reply) = self.deliver(frame).await else {
                    continue;
                };
                if reply.id() != Some(id) {
                    continue;
                }
                if let Some(error) = reply.error() {
                    return Err(RpcError {
                        code: error.code,
                        message: format!("{method}: {}", error.message),
                    }
                    .into());
                }
                return Ok(reply);
            }
        })
        .await?
    }

    async fn serve(&mut self, commands: &mut queue::UnboundedReceiver<Command>) -> Result<()> {
        let mut pending = std::collections::HashMap::<u64, (Command, std::time::Instant)>::new();
        let mut deadlines = tokio::time::interval(std::time::Duration::from_secs(1));
        loop {
            tokio::select! {
                packet = self.receive() => {
                    let packet=match packet {Ok(packet)=>packet,Err(error)=>{
                        for (_, (command,_)) in pending.drain(){self.reject(command,"delivery_unknown",&format!("{error:#}")).await;}
                        return Err(error);
                    }};
                    if let Some(reply)=self.deliver(packet).await {
                        let Some((command,_))=reply.id().and_then(|id|pending.remove(&id)) else {
                            if let Some(thread)=reply.opened_thread()
                                && let Err(error)=self.close_unwanted(&thread).await {
                                    for (_, (command,_)) in pending.drain(){self.reject(command,"delivery_unknown",&format!("{error:#}")).await;}
                                    return Err(error);
                                }
                            continue;
                        };
                        if let Some(thread)=open_target(&command)
                            && let Err(error)=self.close_unwanted(thread).await {
                                self.reject(command,"delivery_unknown",&format!("{error:#}")).await;
                                for (_, (command,_)) in pending.drain(){self.reject(command,"delivery_unknown",&format!("{error:#}")).await;}
                                return Err(error);
                            }
                        if let Some(error)=reply.error(){
                            self.reject(command,&error.code,&error.message).await;
                        }else {
                            let generation=match &command {Command::Open(g,_)|Command::Earlier(g,..)=>Some(*g),_=>None};
                            if let Err(error)=self.reply(command,reply).await {
                                let message=format!("{error:#}");
                                self.mailbox.post(match generation {
                                    Some(g)=>Update::ThreadFailed(g,"invalid_response".into(),message),
                                    None=>Update::Failed(message),
                                }).await;
                            }
                        }
                    }
                }
                command = commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    let command = match command {
                        Command::Subscriptions(ids) => {
                            if let Err(error)=self.subscriptions(ids).await {
                                for (_, (command,_)) in pending.drain(){self.reject(command,"delivery_unknown",&format!("{error:#}")).await;}
                                return Err(error);
                            }
                            continue;
                        }
                        command=>command,
                    };
                    if let Command::Open(generation, _) = &command {
                        pending.retain(|_, (waiting, _)| {
                            !matches!(waiting, Command::Open(old, _) | Command::Earlier(old, ..) if *old < *generation)
                        });
                    }
                    if pending.len()>=32{self.reject(command,"busy","Too many pending requests").await;continue;}
                    let (method,params)=match &command {
                        Command::Catalog(params)|Command::More(params)=>("threads.list",params.clone()),
                        Command::Open(_,id)=>("threads.open",json!({"threadId":id,"limit":OPEN_PAGE_LIMIT,"deferTerminalOutput":true})),
                        Command::Earlier(_,id,before,seq)=>("threads.items",json!({"threadId":id,"before":before,"limit":EARLIER_PAGE_LIMIT,"snapshotSeq":seq,"deferTerminalOutput":true})),
                        Command::Rpc(_,"threads.open",params)=>{
                            let mut params=params.clone();
                            params["limit"]=json!(OPEN_PAGE_LIMIT);
                            ("threads.open",params)
                        }
                        Command::Rpc(_,method,params)=>(*method,params.clone()),
                        Command::Subscriptions(_)=>unreachable!("subscriptions bypass RPC admission"),
                    };
                    self.next+=1;let id=self.next;
                    crate::startup_trace::step(format_args!("send {method} id={id}"));
                    let timeout=match method {"conversations.submit"|"conversations.preview"=>86400,"voice.install"=>900,"threads.sideQuestion"=>780,"agents.authenticate"|"workspace.createWorktree"=>310,"voice.transcribe"=>150,"voice.cleanup"=>45,_=>30};
                    pending.insert(id,(command,std::time::Instant::now()+std::time::Duration::from_secs(timeout)));
                    if let Err(error)=self.socket.send(Message::Text(json!({"id":id,"method":method,"params":params}).to_string().into())).await {
                        for (_, (command,_)) in pending.drain(){self.reject(command,"delivery_unknown",&format!("{error:#}")).await;}
                        return Err(error);
                    }
                }
                _=deadlines.tick()=>{
                    let expired:Vec<_>=pending.iter().filter(|(_,(_,deadline))|*deadline<=std::time::Instant::now()).map(|(&id,_)|id).collect();
                    for id in expired {
                        if let Some((command,_))=pending.remove(&id){self.reject(command,"delivery_unknown","Request timed out; check the original result before retrying").await;}
                    }
                }
            }
        }
    }

    async fn reject(&self, command: Command, code: &str, message: &str) {
        reject(self.mailbox, command, code, message).await;
    }
    async fn reply(&self, command: Command, reply: Reply) -> Result<()> {
        crate::startup_trace::step(format_args!("reply {:?}", reply.id()));
        let update = match command {
            Command::Catalog(_) | Command::More(_) => {
                let reset = matches!(command, Command::Catalog(_));
                let result: ThreadsListResult = reply.result()?;
                Update::More(result.threads, result.next_cursor, reset)
            }
            Command::Open(g, _) => Update::Opened(g, reply.snapshot()?),
            Command::Earlier(g, ..) => Update::Earlier(g, reply.page()?),
            Command::Rpc(id, ..) => Update::Reply(id, reply.result()?),
            Command::Subscriptions(_) => return Ok(()),
        };
        self.mailbox.post(update).await;
        Ok(())
    }
}

fn open_target(command: &Command) -> Option<&str> {
    match command {
        Command::Open(_, thread) => Some(thread),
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
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn coalesced_deltas_skip_a_snapshot_prefix_and_reopen_only_on_a_real_gap() {
        let mut app = crate::render_tests::conversation_fixture();
        app.timeline = crate::timeline::Timeline::default();
        app.timeline.set(arco_proto::Item {
            id: "message".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::AgentMessage {
                text: "先".into(),
                streaming: true,
            },
        });
        let thread = app.selected.clone();
        let delta = |first| {
            Update::Deltas(mail::Deltas {
                thread: thread.clone(),
                item: "message".into(),
                first,
                text: "先后!".into(),
                ends: vec![3, 6, 7],
            })
        };
        app.seq = 10;
        let generation = app.generation;
        app.update_model(delta(10));
        app.update_model(delta(10));
        assert_eq!(app.seq, 12);
        assert_eq!(app.generation, generation);
        assert!(
            matches!(app.timeline.rows.back().unwrap().block.content(),crate::document::Block::Live(text) if text=="先后!")
        );
        app.update_model(delta(14));
        assert!(app.opening);
        assert_ne!(app.generation, generation);
    }

    #[test]
    fn shutdown_keeps_rendering_until_the_blocking_pool_and_worker_finish() {
        use crate::Conversation;
        use std::time::Duration;

        let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::light());
        let (release, blocked) = mpsc::channel::<()>();
        let (release_now, release_requested) = mpsc::channel::<()>();
        let release_guard = std::thread::spawn(move || {
            let _ = release_requested.recv_timeout(Duration::from_secs(10));
            let _ = release.send(());
        });
        let (started, running) = mpsc::channel::<()>();
        let (wakes, completed) = mpsc::channel::<()>();
        let waker = Waker::new(move || {
            let _ = wakes.send(());
        });
        let (stop, stopping) = oneshot::channel();
        let worker = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                tokio::task::spawn_blocking(move || {
                    started.send(()).unwrap();
                    let _ = blocked.recv();
                });
                let _ = stopping.await;
            });
            drop(runtime);
            waker.wake();
        });
        running.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut backend = Backend::with_updates(std::iter::empty());
        backend.worker = Some(worker);
        backend.stop = Some(stop);
        let mut app = Conversation::default();
        app.backend = Some(backend);
        let requested = Instant::now();
        app.request_shutdown();
        assert!(!context.frame(&mut target, &mut app).quit);
        assert!(requested.elapsed() < Duration::from_millis(250));
        assert!(!app.backend.as_ref().unwrap().shutdown_finished());
        for _ in 0..4 {
            assert!(!context.frame(&mut target, &mut app).quit);
            assert!(!app.backend.as_ref().unwrap().shutdown_finished());
        }
        assert_eq!(target.snapshot().width, 640);
        release_now.send(()).unwrap();
        completed.recv_timeout(Duration::from_secs(5)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !context.frame(&mut target, &mut app).quit {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(
            app.backend
                .as_ref()
                .unwrap()
                .worker
                .as_ref()
                .unwrap()
                .is_finished()
        );
        drop(app);
        release_guard.join().unwrap();
    }

    #[test]
    fn final_draft_writer_completes_with_frames_without_app_updates() {
        use crate::Conversation;
        use std::time::Duration;

        let directory = std::env::temp_dir().join(format!(
            "arco-native-frame-close-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home = arco_core::home::Home::open(directory.join(".arco"), directory.clone()).unwrap();
        let core = Core::new(home, arco_core::registry::Registry::default());
        let mut app = Conversation::default();
        app.core = Arc::downgrade(&core);
        app.backend = Some(Backend::with_updates(std::iter::empty()));
        app.shutdown = crate::Shutdown::FinalDrafts(crate::ExitAction::Quit);
        let mut target = cpui::Offscreen::new(640., 480., 1.).unwrap();
        let mut context = cpui::Context::new(cpui::Theme::light());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !context.frame(&mut target, &mut app).quit {
            assert!(
                Instant::now() < deadline,
                "frame-only close must consume the draft barrier and notice the writer's completed epilogue"
            );
            std::thread::yield_now();
        }
        drop(app);
        drop(core);
        std::fs::remove_dir_all(directory).unwrap();
    }

    struct ChannelDriver {
        commands: queue::UnboundedSender<Command>,
        requests: queue::UnboundedReceiver<Message>,
        replies: queue::UnboundedSender<Message>,
        updates: mail::Receiver,
        task: tokio::task::JoinHandle<Result<()>>,
    }

    impl ChannelDriver {
        fn new() -> Self {
            let (commands, mut command_rx) = queue::unbounded_channel();
            let (outgoing, requests) = queue::unbounded_channel();
            let (replies, incoming) = queue::unbounded_channel();
            let (tx, updates) = mail::channel();
            let mailbox = Mailbox {
                tx,
                scheduled: Arc::new(AtomicBool::new(false)),
                waker: Waker::new(|| {}),
            };
            let task = tokio::spawn(async move {
                let mut client = Client {
                    socket: Socket::Channel { incoming, outgoing },
                    mailbox: &mailbox,
                    next: 0,
                    desired: Default::default(),
                };
                client.serve(&mut command_rx).await
            });
            Self {
                commands,
                requests,
                replies,
                updates,
                task,
            }
        }

        async fn request(&mut self) -> Value {
            let packet =
                tokio::time::timeout(std::time::Duration::from_secs(5), self.requests.recv())
                    .await
                    .expect("Expected the foreground request to reach the transport")
                    .expect("Client transport ended");
            serde_json::from_str(packet.to_text().unwrap()).unwrap()
        }

        fn subscriptions(&self, ids: &[&str]) {
            self.commands
                .send(Command::Subscriptions(
                    ids.iter().map(|id| (*id).to_owned()).collect(),
                ))
                .unwrap();
        }

        fn reply(&self, id: u64, result: Value) {
            self.replies
                .send(Message::Text(
                    json!({"id":id,"result":result}).to_string().into(),
                ))
                .unwrap();
        }

        async fn update(&self) -> Update {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    match self.updates.try_recv() {
                        Ok(update) => return update,
                        Err(mpsc::TryRecvError::Empty) => {
                            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => panic!("Client mailbox ended"),
                    }
                }
            })
            .await
            .expect("Expected a transport update")
        }

        async fn finish(self) {
            drop(self.commands);
            self.task.await.unwrap().unwrap();
        }
    }

    fn open_snapshot(id: &str) -> Value {
        json!({
            "thread": {
                "id": id, "nativeId": id, "agentId": "fixture", "title": "Latest",
                "source": "cli", "status": "idle", "updatedAt": 0,
                "live": false, "resumable": true, "childCount": 0, "archived": false
            },
            "items": [arco_proto::Item {
                id: "body".into(), ordinal: 1, ts: None, turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: "Latest body".into(), streaming: false
                }
            }],
            "hasMore": false, "seq": 7, "options": [], "commands": [],
            "usage": arco_proto::ThreadUsage::default(), "queue": []
        })
    }

    #[tokio::test]
    async fn malformed_history_replies_keep_their_generation_and_catalog_errors_separate() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["fixture"]);
        for command in [
            Command::Open(41, "fixture".into()),
            Command::Earlier(42, "fixture".into(), 100, 0),
        ] {
            let generation = match &command {
                Command::Open(g, _) | Command::Earlier(g, ..) => *g,
                _ => unreachable!(),
            };
            driver.commands.send(command).unwrap();
            let request = driver.request().await;
            driver.reply(request["id"].as_u64().unwrap(), json!({"items":"invalid"}));
            assert!(
                matches!(driver.update().await, Update::ThreadFailed(g, code, message)
                    if g == generation && code == "invalid_response" && !message.is_empty())
            );
        }
        driver.commands.send(Command::Catalog(json!({}))).unwrap();
        let request = driver.request().await;
        driver.reply(
            request["id"].as_u64().unwrap(),
            json!({"threads":"invalid"}),
        );
        assert!(matches!(driver.update().await, Update::Failed(message) if !message.is_empty()));
        driver
            .commands
            .send(Command::Open(43, "fixture".into()))
            .unwrap();
        let request = driver.request().await;
        driver.reply(request["id"].as_u64().unwrap(), open_snapshot("fixture"));
        assert!(
            matches!(driver.update().await, Update::Opened(43, open) if !open.items.is_empty())
        );
        driver.finish().await;
    }

    #[tokio::test]
    async fn rapid_history_switches_and_reopens_keep_the_latest_body_and_send_receipts() {
        for same_thread in [false, true] {
            let mut driver = ChannelDriver::new();
            driver
                .commands
                .send(Command::Rpc(
                    901,
                    "threads.send",
                    json!({"clientMessageId":"original"}),
                ))
                .unwrap();
            driver
                .commands
                .send(Command::Rpc(
                    902,
                    "threads.respond",
                    json!({"requestId":"approval"}),
                ))
                .unwrap();
            for generation in 1..=72 {
                let id = if same_thread {
                    "history".into()
                } else {
                    format!("history-{generation}")
                };
                driver.subscriptions(&[&id]);
                driver
                    .commands
                    .send(Command::Open(generation, id.clone()))
                    .unwrap();
                if generation == 1 {
                    driver
                        .commands
                        .send(Command::Earlier(generation, id, 100, 0))
                        .unwrap();
                }
            }
            let (mut opens, mut first, mut earlier, mut latest) = (0, None, None, None);
            let mut control_ids = Vec::new();
            while opens < 72 {
                let request = driver.request().await;
                let id = request["id"].as_u64().unwrap();
                match request["method"].as_str().unwrap() {
                    "threads.send" | "threads.respond" => control_ids.push(id),
                    "threads.items" => earlier = Some(id),
                    "threads.open" => {
                        opens += 1;
                        first.get_or_insert(id);
                        latest = Some((
                            id,
                            request["params"]["threadId"].as_str().unwrap().to_owned(),
                        ));
                    }
                    "threads.close" => assert!(!same_thread),
                    other => panic!("Unexpected transport method: {other}"),
                }
            }
            assert_eq!(control_ids.len(), 2);
            driver.reply(first.unwrap(), json!({"stale":"malformed snapshot"}));
            driver.reply(earlier.unwrap(), json!({"stale":"malformed page"}));
            for id in control_ids {
                driver.reply(id, json!({"accepted":true}));
            }
            let (id, thread) = latest.unwrap();
            driver.reply(id, open_snapshot(&thread));
            let mut receipts = std::collections::BTreeSet::new();
            let mut shown = false;
            for _ in 0..3 {
                match driver.update().await {
                    Update::Reply(id, value) => {
                        assert_eq!(value["accepted"], true);
                        receipts.insert(id);
                    }
                    Update::Opened(generation, open) => {
                        assert_eq!(generation, 72);
                        assert_eq!(open.thread.id, thread);
                        assert_eq!(open.items.len(), 1);
                        assert!(
                            matches!(&open.items[0].kind, arco_proto::ItemKind::AgentMessage { text, .. } if text == "Latest body")
                        );
                        shown = true;
                    }
                    _ => panic!("Superseded history must not reject or apply a late reply"),
                }
            }
            assert_eq!(receipts, std::collections::BTreeSet::from([901, 902]));
            assert!(shown);
            assert!(driver.updates.try_recv().is_err());
            driver.finish().await;
        }
    }

    #[tokio::test]
    async fn superseded_history_releases_a_full_request_slot_before_the_capacity_check() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["new"]);
        for id in 0..31 {
            driver
                .commands
                .send(Command::Rpc(
                    id,
                    "threads.send",
                    json!({"clientMessageId":id}),
                ))
                .unwrap();
        }
        driver
            .commands
            .send(Command::Earlier(1, "old".into(), 100, 0))
            .unwrap();
        driver
            .commands
            .send(Command::Open(2, "new".into()))
            .unwrap();
        let (mut sends, mut earlier) = (Vec::new(), None);
        let latest = loop {
            let request = driver.request().await;
            let id = request["id"].as_u64().unwrap();
            match request["method"].as_str().unwrap() {
                "threads.send" => sends.push(id),
                "threads.items" => earlier = Some(id),
                "threads.open" => break id,
                other => panic!("Unexpected transport method: {other}"),
            }
        };
        assert_eq!(sends.len(), 31);
        driver.reply(earlier.unwrap(), json!({"stale":"malformed page"}));
        for id in sends {
            driver.reply(id, json!({}));
        }
        driver.reply(latest, open_snapshot("new"));
        let mut receipts = std::collections::BTreeSet::new();
        let mut shown = false;
        for _ in 0..32 {
            match driver.update().await {
                Update::Reply(id, _) => {
                    receipts.insert(id);
                }
                Update::Opened(2, open) => {
                    assert_eq!(open.thread.id, "new");
                    shown = true;
                }
                _ => panic!("A replaceable old page must not prevent the current open"),
            }
        }
        assert_eq!(receipts, (0..31).collect::<std::collections::BTreeSet<_>>());
        assert!(shown);
        driver.finish().await;
    }

    #[tokio::test]
    async fn a_new_open_preserves_current_history_and_non_replaceable_requests_at_capacity() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["current"]);
        for id in 0..31 {
            driver
                .commands
                .send(Command::Rpc(id, "threads.respond", json!({})))
                .unwrap();
        }
        driver
            .commands
            .send(Command::Earlier(2, "current".into(), 100, 0))
            .unwrap();
        driver
            .commands
            .send(Command::Open(2, "current".into()))
            .unwrap();
        let mut earlier = None;
        let mut controls = Vec::new();
        for _ in 0..32 {
            let request = driver.request().await;
            let id = request["id"].as_u64().unwrap();
            match request["method"].as_str().unwrap() {
                "threads.respond" => controls.push(id),
                "threads.items" => earlier = Some(id),
                other => panic!("Unexpected transport method: {other}"),
            }
        }
        assert!(
            matches!(driver.update().await, Update::ThreadFailed(2, code, _) if code == "busy")
        );
        for id in controls {
            driver.reply(id, json!({}));
        }
        driver.reply(earlier.unwrap(), json!({"items":[],"hasMore":false}));
        let mut receipts = std::collections::BTreeSet::new();
        let mut page = false;
        for _ in 0..32 {
            match driver.update().await {
                Update::Reply(id, _) => {
                    receipts.insert(id);
                }
                Update::Earlier(2, _) => page = true,
                _ => panic!("Current requests must survive an unsuccessful admission"),
            }
        }
        assert_eq!(receipts, (0..31).collect::<std::collections::BTreeSet<_>>());
        assert!(page);
        driver.finish().await;
    }

    #[tokio::test]
    async fn retained_hot_and_shared_child_subscriptions_close_only_after_the_last_reference() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A", "B", "A"]);
        driver.commands.send(Command::Open(1, "A".into())).unwrap();
        let a = driver.request().await;
        assert_eq!(a["method"], "threads.open");
        driver.reply(a["id"].as_u64().unwrap(), open_snapshot("A"));
        assert!(matches!(driver.update().await, Update::Opened(1, _)));
        driver.subscriptions(&["A", "B"]);
        driver.commands.send(Command::Open(2, "B".into())).unwrap();
        let b = driver.request().await;
        assert_eq!(b["method"], "threads.open");
        driver.reply(b["id"].as_u64().unwrap(), open_snapshot("B"));
        assert!(matches!(driver.update().await, Update::Opened(2, _)));
        driver.subscriptions(&["B", "A", "A"]);
        driver
            .commands
            .send(Command::Rpc(99, "app.ping", json!({})))
            .unwrap();
        let ping = driver.request().await;
        assert_eq!(
            ping["method"], "app.ping",
            "cache eviction must retain a child reference"
        );
        driver.reply(ping["id"].as_u64().unwrap(), json!({}));
        assert!(matches!(driver.update().await, Update::Reply(99, _)));
        driver.subscriptions(&["B"]);
        let close = driver.request().await;
        assert_eq!(close["method"], "threads.close");
        assert_eq!(close["params"]["threadId"], "A");
        driver.reply(close["id"].as_u64().unwrap(), json!({}));
        driver.subscriptions(&[]);
        let close = driver.request().await;
        assert_eq!(close["params"]["threadId"], "B");
        driver.finish().await;
    }

    #[tokio::test]
    async fn a_late_superseded_open_cleans_up_only_an_unwanted_subscription() {
        for retained in [false, true] {
            let mut driver = ChannelDriver::new();
            driver.subscriptions(&["A"]);
            driver.commands.send(Command::Open(1, "A".into())).unwrap();
            let a = driver.request().await;
            driver.subscriptions(if retained { &["A", "B"] } else { &["B"] });
            driver.commands.send(Command::Open(2, "B".into())).unwrap();
            if !retained {
                let close = driver.request().await;
                assert_eq!(close["method"], "threads.close");
                assert_eq!(close["params"]["threadId"], "A");
            }
            let b = driver.request().await;
            assert_eq!(b["method"], "threads.open");
            driver.reply(a["id"].as_u64().unwrap(), open_snapshot("A"));
            if !retained {
                let close = driver.request().await;
                assert_eq!(close["method"], "threads.close");
                assert_eq!(close["params"]["threadId"], "A");
            }
            driver.reply(b["id"].as_u64().unwrap(), open_snapshot("B"));
            assert!(matches!(driver.update().await, Update::Opened(2, _)));
            assert!(
                driver.requests.try_recv().is_err(),
                "a retained hot subscription must not be closed"
            );
            assert!(
                driver.updates.try_recv().is_err(),
                "the retired generation must not be applied"
            );
            driver.finish().await;
        }
    }

    #[tokio::test]
    async fn a_late_old_open_cannot_close_a_newer_open_of_the_same_thread() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A"]);
        driver.commands.send(Command::Open(1, "A".into())).unwrap();
        let old = driver.request().await;
        driver.subscriptions(&[]);
        let close = driver.request().await;
        assert_eq!(close["method"], "threads.close");
        driver.subscriptions(&["A"]);
        driver.commands.send(Command::Open(2, "A".into())).unwrap();
        let new = driver.request().await;
        assert_eq!(new["method"], "threads.open");
        driver.reply(old["id"].as_u64().unwrap(), open_snapshot("A"));
        driver.reply(new["id"].as_u64().unwrap(), open_snapshot("A"));
        assert!(matches!(driver.update().await, Update::Opened(2, _)));
        assert!(driver.requests.try_recv().is_err());
        assert!(driver.updates.try_recv().is_err());
        driver.finish().await;
    }

    #[tokio::test]
    async fn late_child_open_and_untracked_timeout_replies_do_not_leak_subscriptions() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["child"]);
        driver
            .commands
            .send(Command::Rpc(7, "threads.open", json!({"threadId":"child"})))
            .unwrap();
        let child = driver.request().await;
        assert_eq!(child["params"]["limit"], OPEN_PAGE_LIMIT);
        driver.subscriptions(&[]);
        assert_eq!(driver.request().await["method"], "threads.close");
        driver.reply(child["id"].as_u64().unwrap(), open_snapshot("child"));
        let close = driver.request().await;
        assert_eq!(close["params"]["threadId"], "child");
        assert!(matches!(driver.update().await, Update::Reply(7, _)));
        driver.reply(9_000_001, open_snapshot("retired-timeout"));
        let close = driver.request().await;
        assert_eq!(close["params"]["threadId"], "retired-timeout");
        driver.finish().await;
    }

    #[tokio::test]
    async fn subscription_changes_bypass_rpc_capacity_without_displacing_send_receipts() {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A"]);
        for id in 0..32 {
            driver
                .commands
                .send(Command::Rpc(
                    id,
                    "threads.send",
                    json!({"clientMessageId":id}),
                ))
                .unwrap();
        }
        let mut requests = Vec::new();
        for _ in 0..32 {
            let request = driver.request().await;
            assert_eq!(request["method"], "threads.send");
            requests.push(request["id"].as_u64().unwrap());
        }
        driver.subscriptions(&[]);
        assert_eq!(driver.request().await["method"], "threads.close");
        driver
            .commands
            .send(Command::Rpc(100, "app.ping", json!({})))
            .unwrap();
        assert!(matches!(driver.update().await, Update::Rejected(100, code, _) if code == "busy"));
        for id in requests {
            driver.reply(id, json!({"accepted":true}));
        }
        let mut receipts = std::collections::BTreeSet::new();
        for _ in 0..32 {
            let Update::Reply(id, value) = driver.update().await else {
                panic!("lost a send receipt")
            };
            assert_eq!(value["accepted"], true);
            receipts.insert(id);
        }
        assert_eq!(receipts, (0..32).collect::<std::collections::BTreeSet<_>>());
        driver.finish().await;
    }

    #[tokio::test]
    async fn newest_page_uses_fifty_items_and_older_pages_keep_snapshot_cursor_and_two_hundred_limit()
     {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A"]);
        driver.commands.send(Command::Open(1, "A".into())).unwrap();
        let open = driver.request().await;
        assert_eq!(open["params"]["limit"], OPEN_PAGE_LIMIT);
        assert_eq!(open["params"]["deferTerminalOutput"], true);
        let items = |range: std::ops::RangeInclusive<u64>| -> Vec<arco_proto::Item> {
            range
                .map(|ordinal| arco_proto::Item {
                    id: ordinal.to_string(),
                    ordinal,
                    ts: None,
                    turn_id: None,
                    kind: arco_proto::ItemKind::AgentMessage {
                        text: ordinal.to_string(),
                        streaming: false,
                    },
                })
                .collect()
        };
        let mut snapshot = open_snapshot("A");
        snapshot["items"] = json!(items(151..=200));
        snapshot["hasMore"] = json!(true);
        driver.reply(open["id"].as_u64().unwrap(), snapshot);
        let Update::Opened(1, snapshot) = driver.update().await else {
            panic!("missing newest page")
        };
        assert_eq!(snapshot.items.len(), 50);
        assert_eq!(snapshot.items.last().unwrap().ordinal, 200);
        assert!(snapshot.has_more);
        let before = snapshot
            .items
            .iter()
            .map(|item| item.ordinal)
            .min()
            .unwrap();
        driver
            .commands
            .send(Command::Earlier(1, "A".into(), before, snapshot.seq))
            .unwrap();
        let older = driver.request().await;
        assert_eq!(older["params"]["before"], 151);
        assert_eq!(older["params"]["snapshotSeq"], 7);
        assert_eq!(older["params"]["limit"], EARLIER_PAGE_LIMIT);
        driver.reply(
            older["id"].as_u64().unwrap(),
            json!({"items":items(1..=150),"hasMore":false}),
        );
        let Update::Earlier(1, older) = driver.update().await else {
            panic!("missing older page")
        };
        assert_eq!(older.items.first().unwrap().ordinal, 1);
        assert_eq!(older.items.last().unwrap().ordinal + 1, before);
        assert!(!older.has_more);
        driver.finish().await;
    }
    #[tokio::test]
    async fn mailbox_posts_stay_coalesced_while_a_batch_is_deferred() {
        use std::sync::atomic::AtomicUsize;

        let (tx, rx) = mail::channel();
        let mut backend = Backend::with_updates([]);
        backend.rx = rx;
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&wakes);
        let mailbox = Mailbox {
            tx,
            scheduled: Arc::clone(&backend.scheduled),
            waker: Waker::new(move || {
                observed.fetch_add(1, Ordering::SeqCst);
            }),
        };
        let now = Instant::now();
        mailbox.post(Update::Failed("first".into())).await;
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(backend.begin_drain(now));
        assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "first"));
        backend.defer_updates(now + std::time::Duration::from_millis(8));
        mailbox.post(Update::Failed("second".into())).await;
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(!backend.begin_drain(now));
        assert!(backend.begin_drain(now + std::time::Duration::from_millis(8)));
        assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "second"));
        assert!(backend.next_update().is_none());
        mailbox.post(Update::Failed("after-empty".into())).await;
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        assert!(backend.begin_drain(now + std::time::Duration::from_millis(8)));
        assert!(matches!(backend.next_update(), Some(Update::Failed(s)) if s == "after-empty"));
        assert!(backend.next_update().is_none());
    }

    #[tokio::test]
    async fn deferred_resume_coalesces_deadlines_and_wakes_only_once_per_deadline() {
        use std::time::Duration;

        let (resume, resuming) = watch::channel(None);
        let (wakes, mut observed) = queue::unbounded_channel();
        let waker = Waker::new(move || {
            let _ = wakes.send(Instant::now());
        });
        let task = tokio::spawn(async move { resume_updates(resuming, &waker).await });
        let later = Instant::now() + Duration::from_secs(60);
        resume.send_replace(Some(later));
        tokio::task::yield_now().await;
        let earlier = Instant::now() + Duration::from_millis(10);
        resume.send_replace(Some(earlier));
        let woke = tokio::time::timeout(Duration::from_secs(1), observed.recv())
            .await
            .expect("the replacement deadline must wake")
            .expect("the scheduler remains alive");
        assert!(woke >= earlier && woke < later);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), observed.recv())
                .await
                .is_err()
        );
        resume.send_replace(Some(Instant::now() + Duration::from_secs(60)));
        drop(resume);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("closing the continuation channel cancels its timer")
            .expect("the scheduler exits normally");
    }

    #[tokio::test]
    async fn closed_desktop_watches_park_without_polling() {
        let (sender, receiver) = tokio::sync::watch::channel(0u32);
        let mut watch = Some(receiver);
        sender.send(7).unwrap();
        assert_eq!(watch_change(&mut watch).await, 7);
        drop(sender);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(1),
                watch_change(&mut watch)
            )
            .await
            .is_err()
        );
        assert!(watch.is_none());
        let (sender, receiver) = tokio::sync::broadcast::channel(1);
        let mut notifications = Some(receiver);
        for n in 0..3 {
            sender
                .send(arco_proto::rpc::NotifyParams {
                    title: n.to_string(),
                    body: String::new(),
                    thread_id: None,
                })
                .unwrap();
        }
        assert_eq!(next_notification(&mut notifications).await.title, "2");
        drop(sender);
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(1),
                next_notification(&mut notifications)
            )
            .await
            .is_err()
        );
        assert!(notifications.is_none());
    }
    #[test]
    fn desktop_endpoints_do_not_forward_url_credentials_queries_or_fragments() {
        let (auth, socket, token) =
            api_urls("https://name:password@localhost:8443/ignored?private=value#token=fixture")
                .unwrap();
        assert_eq!(auth, "https://localhost:8443/api/auth/local");
        assert_eq!(socket, "wss://localhost:8443/api/ws");
        assert_eq!(token, "fixture");
        for url in [
            "file:///local#token=fixture",
            "http://localhost/",
            "http://localhost/#token=",
        ] {
            assert!(api_urls(url).is_err());
        }
    }
    #[tokio::test]
    async fn reconnect_reauthenticates_without_replaying_an_unconfirmed_send() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut sends = 0;
            for round in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                for _ in 0..2 {
                    let packet = socket.next().await.unwrap().unwrap();
                    let request: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
                    let result = if request["method"] == "app.hello" {
                        json!({"version":"fixture","protocolVersion":1,"platform":"windows","hostname":"fixture","homeDir":"C:/fixture","dataDir":"C:/fixture/data","remoteClient":false})
                    } else {
                        json!({})
                    };
                    socket
                        .send(Message::Text(
                            json!({"id":request["id"],"result":result})
                                .to_string()
                                .into(),
                        ))
                        .await
                        .unwrap();
                }
                if round == 0 {
                    let packet = socket.next().await.unwrap().unwrap();
                    let request: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
                    assert_eq!(request["method"], "threads.send");
                    sends += 1;
                    socket.send(Message::Close(None)).await.unwrap();
                } else {
                    while let Some(Ok(packet)) = socket.next().await {
                        if packet.is_text() {
                            let request: Value =
                                serde_json::from_str(packet.to_text().unwrap()).unwrap();
                            if request["method"] == "threads.send" {
                                sends += 1;
                            }
                        }
                    }
                }
            }
            sends
        });
        let (commands, mut rx) = queue::unbounded_channel();
        let (updates, received) = mail::channel();
        let mailbox = Mailbox {
            tx: updates,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let observe = async move {
            let (mut connected, mut unknown) = (0, false);
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while connected < 2 || !unknown {
                    for update in received.try_iter() {
                        match update {
                            Update::Connected(_) => {
                                connected += 1;
                                if connected == 1 {
                                    commands
                                        .send(Command::Rpc(
                                            99,
                                            "threads.send",
                                            json!({"clientMessageId":"original-receipt"}),
                                        ))
                                        .unwrap();
                                }
                            }
                            Update::Rejected(99, code, _) => unknown = code == "delivery_unknown",
                            _ => {}
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            drop(commands);
        };
        let url = format!("ws://{address}");
        let (result, ()) = tokio::join!(
            connections(
                Endpoint::Web(url, json!("fixture-session")),
                &mut rx,
                &mailbox,
                true
            ),
            observe
        );
        result.unwrap();
        assert_eq!(server.await.unwrap(), 1);
    }
    #[tokio::test]
    async fn slow_requests_do_not_block_later_replies_or_events() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut requests = Vec::new();
            for _ in 0..2 {
                let packet = socket.next().await.unwrap().unwrap();
                requests.push(serde_json::from_str::<Value>(packet.to_text().unwrap()).unwrap());
            }
            socket
                .send(Message::Text(
                    json!({"id":requests[1]["id"],"result":{"fast":true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({"event":"app.resync","data":{}}).to_string().into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({"id":requests[0]["id"],"result":{"slow":true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await;
        });
        let (tx, mut rx) = queue::unbounded_channel();
        let (updates, received) = mail::channel();
        let mailbox = Mailbox {
            tx: updates,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        let mut client = Client {
            socket: Socket::Web(Box::new(socket)),
            mailbox: &mailbox,
            next: 0,
            desired: Default::default(),
        };
        tx.send(Command::Rpc(11, "slow", json!({}))).unwrap();
        tx.send(Command::Rpc(22, "fast", json!({}))).unwrap();
        let observe = async move {
            let (mut replies, mut event) = (Vec::new(), false);
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while replies.len() < 2 || !event {
                    for update in received.try_iter() {
                        match update {
                            Update::Reply(id, _) => replies.push(id),
                            Update::Event(value)
                                if matches!(&*value, ServerEvent::AppResync {}) =>
                            {
                                event = true
                            }
                            _ => {}
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(replies, vec![22, 11]);
            drop(tx);
        };
        let (result, ()) = tokio::join!(client.serve(&mut rx), observe);
        result.unwrap();
        drop(client);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn in_process_core_delivers_typed_replies_errors_and_events() {
        use std::time::Duration;

        let directory = std::env::temp_dir().join(format!(
            "arco-native-desktop-frames-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home = arco_core::home::Home::open(directory.join(".arco"), directory.clone()).unwrap();
        let core = Core::new(home, arco_core::registry::Registry::default());
        let server = arco_core::server::Server::bind(core.clone(), Some(0))
            .await
            .unwrap();
        let connector = server.desktop_connector().unwrap();
        let (commands, mut rx) = queue::unbounded_channel();
        let (updates, received) = mail::channel();
        let mailbox = Mailbox {
            tx: updates,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let navigator = core.clone();
        let observe = async move {
            let (mut connected, mut projects, mut rejected, mut navigated) =
                (false, None, None, false);
            tokio::time::timeout(Duration::from_secs(5), async {
                while !(connected && projects.is_some() && rejected.is_some() && navigated) {
                    for update in received.try_iter() {
                        match update {
                            Update::Connected(_) => {
                                connected = true;
                                commands
                                    .send(Command::Rpc(1, "projects.list", json!({})))
                                    .unwrap();
                                commands
                                    .send(Command::Rpc(2, "threads.close", json!({})))
                                    .unwrap();
                                navigator.emit_navigate("typed".into());
                            }
                            Update::Reply(1, value) => projects = Some(value),
                            Update::Rejected(2, code, _) => rejected = Some(code),
                            Update::Event(value) if matches!(&*value, ServerEvent::AppNavigate { thread_id } if thread_id == "typed") => navigated = true,
                            _ => {}
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the in-process core answers and broadcasts without JSON frames");
            assert_eq!(projects.unwrap()["projects"], json!([]));
            assert_eq!(rejected.as_deref(), Some("bad_request"));
            drop(commands);
        };
        let (result, ()) = tokio::join!(
            connections(Endpoint::Desktop(connector), &mut rx, &mailbox, true),
            observe
        );
        result.unwrap();
        drop(server);
        drop(core);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn typed_desktop_history_reaches_updates_as_the_same_values() {
        let snapshot: ThreadOpenResult = serde_json::from_value(open_snapshot("A")).unwrap();
        let page = ThreadItemsResult {
            items: snapshot.items.clone(),
            has_more: true,
        };
        let (incoming_tx, incoming) = queue::unbounded_channel();
        let (outgoing, _requests) = queue::unbounded_channel();
        let (updates, received) = mail::channel();
        let mailbox = Mailbox {
            tx: updates,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let client = Client {
            socket: Socket::Channel { incoming, outgoing },
            mailbox: &mailbox,
            next: 0,
            desired: Default::default(),
        };
        let opened = Reply::Desktop(DesktopReply::Opened(1, Box::new(snapshot.clone())));
        assert_eq!(opened.id(), Some(1));
        assert!(opened.error().is_none());
        assert_eq!(opened.opened_thread().as_deref(), Some("A"));
        client
            .reply(Command::Open(5, "A".into()), opened)
            .await
            .unwrap();
        let Ok(Update::Opened(5, delivered)) = received.try_recv() else {
            panic!("the typed snapshot becomes the open update");
        };
        assert_eq!(
            serde_json::to_value(&delivered).unwrap(),
            serde_json::to_value(&snapshot).unwrap()
        );
        let earlier = Reply::Desktop(DesktopReply::Items(2, page.clone()));
        assert_eq!(earlier.id(), Some(2));
        assert!(earlier.opened_thread().is_none());
        client
            .reply(Command::Earlier(5, "A".into(), 1, 7), earlier)
            .await
            .unwrap();
        let Ok(Update::Earlier(5, delivered)) = received.try_recv() else {
            panic!("the typed page becomes the earlier update");
        };
        assert_eq!(
            serde_json::to_value(&delivered).unwrap(),
            serde_json::to_value(&page).unwrap()
        );
        let child = Reply::Desktop(DesktopReply::Opened(3, Box::new(snapshot.clone())));
        client
            .reply(
                Command::Rpc(9, "threads.open", json!({"threadId":"A"})),
                child,
            )
            .await
            .unwrap();
        let Ok(Update::Reply(9, value)) = received.try_recv() else {
            panic!("a generic threads.open call still receives a JSON value");
        };
        assert_eq!(value, serde_json::to_value(&snapshot).unwrap());
        drop(incoming_tx);
    }
}
