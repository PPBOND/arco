use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use arco_agent_api::Result;
use arco_proto::rpc::{
    ErrorCode, HelloParams, RpcError, RpcRequest, ServerEvent, ThreadItemsResult, ThreadOpenResult,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc, watch},
};

use crate::{Core, internal};

mod auth;
mod lan;
mod rpc;
mod tailscale;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const PLACEHOLDER: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
    <title>Arco</title><h1>Arco</h1><p>The web UI has not been built yet.</p></html>";
const DEFAULT_PORT: u16 = 47600;
const HEARTBEAT_TIMEOUT_CLOSE_CODE: u16 = 4000;
const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

pub struct Server {
    listener: TcpListener,
    state: Arc<HttpState>,
    stop: watch::Sender<bool>,
}

/// Connects an embedded desktop to this server's authenticated RPC session engine.
#[derive(Clone)]
pub struct DesktopConnector {
    state: Arc<HttpState>,
    session: String,
}

/// One bounded, in-process desktop connection. Dropping it closes the session.
pub struct DesktopConnection {
    requests: mpsc::Sender<String>,
    responses: mpsc::Receiver<DesktopFrame>,
    session: String,
}

/// What a WebSocket client would receive as one JSON text frame, in the same order, but never
/// turned into text.
pub enum DesktopFrame {
    Reply(DesktopReply),
    /// The allocation the core broadcast to every connection.
    Event(Arc<ServerEvent>),
}

/// An RPC reply as the desktop receives it.
pub enum DesktopReply {
    Json(JsonReply),
    /// A successful `threads.open`, never serialized.
    Opened(u64, Box<ThreadOpenResult>),
    /// A successful `threads.items`, never serialized.
    Items(u64, ThreadItemsResult),
}

/// A reply whose result is still the JSON text the method serialized once, so the desktop parses
/// it straight into the type it expects.
pub struct JsonReply(rpc::Response);

impl DesktopReply {
    pub fn id(&self) -> u64 {
        match self {
            Self::Json(reply) => reply.id(),
            Self::Opened(id, _) | Self::Items(id, _) => *id,
        }
    }
}

impl JsonReply {
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn result(&self) -> Option<&str> {
        self.0
            .result
            .as_deref()
            .map(serde_json::value::RawValue::get)
    }

    pub fn error(&self) -> Option<&RpcError> {
        self.0.error.as_ref()
    }
}

/// The JSON text of a typed reply, in the field order of `rpc::Response`.
#[derive(serde::Serialize)]
struct TypedReply<'a, T> {
    id: u64,
    result: &'a T,
}

impl DesktopFrame {
    fn reply(response: rpc::Response) -> Self {
        Self::Reply(DesktopReply::Json(JsonReply(response)))
    }

    fn busy(id: u64, message: &str) -> Self {
        Self::reply(rpc::Response {
            id,
            result: None,
            error: Some(RpcError {
                code: ErrorCode::Busy,
                message: message.into(),
            }),
        })
    }

    fn resync() -> Self {
        Self::Event(Arc::new(ServerEvent::AppResync {}))
    }

    fn text(&self) -> serde_json::Result<String> {
        match self {
            Self::Reply(DesktopReply::Json(reply)) => serde_json::to_string(&reply.0),
            Self::Reply(DesktopReply::Opened(id, snapshot)) => serde_json::to_string(&TypedReply {
                id: *id,
                result: &**snapshot,
            }),
            Self::Reply(DesktopReply::Items(id, page)) => serde_json::to_string(&TypedReply {
                id: *id,
                result: page,
            }),
            Self::Event(event) => serde_json::to_string(&**event),
        }
    }
}

impl DesktopConnector {
    fn new(state: Arc<HttpState>) -> Result<Self> {
        let session = state.core.home.new_process_session()?;
        Ok(Self { state, session })
    }

    /// Must be called inside the desktop's Tokio runtime.
    pub fn connect(&self) -> DesktopConnection {
        let (requests, incoming) = mpsc::channel(64);
        let (outgoing, responses) = mpsc::channel(64);
        tokio::spawn(websocket(
            Socket::Local { incoming, outgoing },
            self.state.clone(),
            RequestHost::Local,
        ));
        DesktopConnection {
            requests,
            responses,
            session: self.session.clone(),
        }
    }
}

impl DesktopConnection {
    pub fn session(&self) -> &str {
        &self.session
    }

    pub async fn send(&mut self, message: String) -> std::result::Result<(), String> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err("Desktop RPC message exceeds the size limit".into());
        }
        self.requests
            .send(message)
            .await
            .map_err(|_| "Desktop core connection closed".into())
    }

    pub async fn recv(&mut self) -> Option<DesktopFrame> {
        self.responses.recv().await
    }
}

enum Socket {
    Web(Box<WebSocket>),
    Local {
        incoming: mpsc::Receiver<String>,
        outgoing: mpsc::Sender<DesktopFrame>,
    },
}

impl Socket {
    async fn recv(&mut self) -> Option<std::result::Result<Message, String>> {
        match self {
            Self::Web(socket) => socket
                .recv()
                .await
                .map(|result| result.map_err(|e| e.to_string())),
            Self::Local { incoming, .. } => incoming
                .recv()
                .await
                .map(|text| Ok(Message::Text(text.into()))),
        }
    }

    async fn send(&mut self, frame: DesktopFrame) -> std::result::Result<(), String> {
        match self {
            Self::Web(socket) => {
                let text = frame.text().map_err(|e| e.to_string())?;
                socket
                    .send(Message::Text(text.into()))
                    .await
                    .map_err(|e| e.to_string())
            }
            Self::Local { outgoing, .. } => outgoing
                .send(frame)
                .await
                .map_err(|_| "Desktop client connection closed".into()),
        }
    }

    async fn close(&mut self) -> std::result::Result<(), String> {
        match self {
            Self::Web(socket) => socket
                .send(Message::Close(None))
                .await
                .map_err(|e| e.to_string()),
            Self::Local { .. } => Ok(()),
        }
    }
}

struct HttpState {
    core: Arc<Core>,
    auth: auth::Auth,
    address: SocketAddr,
    web_dir: Option<PathBuf>,
    stopping: watch::Receiver<bool>,
    starts: rpc::StartReceipts,
    /// The app as served on the LAN listener while serving. It holds this state, so it is
    /// taken out at shutdown to break the cycle.
    lan_router: Mutex<Option<Router>>,
}

#[derive(Clone)]
enum RequestHost {
    Local,
    /// Through Tailscale Serve or the user's reverse proxy, which reach Arco over loopback.
    Remote(Authority),
    /// Straight from the local network over plain HTTP.
    Lan(Authority),
}

impl Server {
    pub async fn bind(core: Arc<Core>, port: Option<u16>) -> Result<Self> {
        let configured = port.or_else(|| {
            let port = core.home.settings().port;
            (port != 0).then_some(port)
        });
        let listener = bind_loopback(configured).await.map_err(internal)?;
        let address = listener.local_addr().map_err(internal)?;
        let (stop, stopping) = watch::channel(false);
        let state = Arc::new(HttpState {
            core,
            auth: auth::Auth::new(),
            address,
            web_dir: std::env::var_os("ARCO_WEB_DIR").map(PathBuf::from),
            stopping,
            starts: rpc::StartReceipts::default(),
            lan_router: Mutex::new(None),
        });
        Ok(Self {
            listener,
            state,
            stop,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.state.address
    }

    pub fn local_url(&self) -> String {
        format!(
            "http://{}/#token={}",
            self.address(),
            self.state.core.home.local_token()
        )
    }

    pub fn desktop_connector(&self) -> Result<DesktopConnector> {
        DesktopConnector::new(self.state.clone())
    }

    pub fn enable_remote_proxy(&mut self, origin: &str) -> Result<()> {
        self.state.auth.enable_remote_proxy(origin)
    }

    pub async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let core = self.state.core.clone();
        let state = self.state.clone();
        let app = Router::new()
            .route("/api/health", get(health))
            .route("/api/auth/local", post(auth::local))
            .route("/api/auth/pair", post(auth::pair))
            .route("/api/auth/session", get(auth::session))
            .route("/api/ws", get(upgrade))
            .fallback(static_ui)
            .layer(middleware::from_fn_with_state(state.clone(), check_origin))
            .with_state(self.state);
        *state.lan_router.lock().unwrap() =
            Some(app.clone().layer(axum::Extension(lan::LanListener)));
        let history = tokio::spawn(core.clone().history_worker());
        let sessions = tokio::spawn(core.clone().session_worker());
        let rate_limits = tokio::spawn(core.clone().rate_limits_worker());
        let serve_watch = tokio::spawn({
            let state = state.clone();
            async move { state.auth.watch_serve(&state).await }
        });
        let resume = tokio::spawn({
            let state = state.clone();
            async move { state.auth.resume(&state).await }
        });
        let result = axum::serve(
            self.listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown.await;
            self.stop.send_replace(true);
        })
        .await;
        resume.abort();
        let _ = resume.await;
        serve_watch.abort();
        let _ = serve_watch.await;
        state.lan_router.lock().unwrap().take();
        state.auth.stop().await;
        history.abort();
        sessions.abort();
        rate_limits.abort();
        let _ = history.await;
        let _ = sessions.await;
        let _ = rate_limits.await;
        if tokio::time::timeout(Duration::from_secs(5), core.shutdown())
            .await
            .is_err()
        {
            core.home.log("Timed out shutting down the core and agents");
        }
        result
    }
}

async fn bind_loopback(port: Option<u16>) -> io::Result<TcpListener> {
    if let Some(port) = port {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await;
    }
    for port in DEFAULT_PORT..=u16::MAX {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "No free Arco port",
    ))
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

async fn check_origin(
    State(state): State<Arc<HttpState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let lan = request.extensions().get::<lan::LanListener>().is_some();
    let headers = request.headers();
    let Some(host) = authority(headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let kind = if lan {
        if !state.auth.allows(&host, true) {
            return StatusCode::FORBIDDEN.into_response();
        }
        RequestHost::Lan(host.clone())
    } else if matches!(
        host.host().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    ) {
        RequestHost::Local
    } else if state.auth.allows(&host, false) {
        RequestHost::Remote(host.clone())
    } else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if let Some(origin) = headers.get(header::ORIGIN) {
        let same_origin = origin
            .to_str()
            .ok()
            .and_then(|value| value.parse::<Uri>().ok())
            .is_some_and(|origin| {
                matches!(
                    (&kind, origin.scheme_str()),
                    (RequestHost::Local, Some("http" | "https"))
                        | (RequestHost::Remote(_), Some("https"))
                        | (RequestHost::Lan(_), Some("http"))
                ) && origin
                    .path_and_query()
                    .is_none_or(|path| path.as_str() == "/")
                    && origin
                        .authority()
                        .is_some_and(|origin| origin.as_str().eq_ignore_ascii_case(host.as_str()))
            });
        if !same_origin || headers.get_all(header::ORIGIN).iter().count() != 1 {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    request.extensions_mut().insert(kind);
    next.run(request).await
}

fn authority(headers: &HeaderMap) -> Option<Authority> {
    if headers.get_all(header::HOST).iter().count() != 1 {
        return None;
    }
    let host: Authority = headers.get(header::HOST)?.to_str().ok()?.parse().ok()?;
    (!host.as_str().contains('@')).then_some(host)
}

async fn upgrade(
    State(state): State<Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade
        .max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| websocket(Socket::Web(Box::new(socket)), state, host))
}

async fn handshake(
    socket: &mut Socket,
    state: &HttpState,
    host: RequestHost,
    connection: &mut rpc::Connection,
) -> Option<auth::Client> {
    loop {
        let request = match socket.recv().await?.ok()? {
            Message::Text(text) => serde_json::from_str::<RpcRequest>(&text).ok()?,
            Message::Close(_) => return None,
            _ => continue,
        };
        let client = (request.method == "app.hello")
            .then(|| serde_json::from_value::<HelloParams>(request.params.clone()).ok())
            .flatten()
            .and_then(|params| state.auth.client(state, params.session.as_deref()?, &host));
        let response = if let Some(client) = &client {
            let response = rpc::dispatch(state, client, connection, request).await;
            if connection.hello {
                client.record_connection(state);
            }
            response
        } else {
            rpc::Response {
                id: request.id,
                error: Some(
                    arco_agent_api::AgentError::new(
                        ErrorCode::Unauthorized,
                        "Call app.hello with a valid session",
                    )
                    .into(),
                ),
                result: None,
            }
        };
        socket.send(DesktopFrame::reply(response)).await.ok()?;
        if connection.hello {
            return client;
        }
    }
}

// Assign cancellation in receive order, before the scheduler can reorder
// workers. A device must never interrupt a different socket or a CLI read.
#[derive(Default)]
struct InteractiveSearch(arco_agent_api::blocking::Cancellation);

impl InteractiveSearch {
    fn replace(&mut self) -> arco_agent_api::blocking::Cancellation {
        self.0.cancel();
        self.0 = Default::default();
        self.0.clone()
    }
}

impl Drop for InteractiveSearch {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct PendingOpen {
    request_id: u64,
    read: Option<tokio::task::AbortHandle>,
}

fn supersede_open(
    pending: &mut HashMap<String, PendingOpen>,
    active: &mut HashSet<tokio::task::Id>,
    cancelled: &mut HashSet<tokio::task::Id>,
    thread_id: &str,
) -> Option<DesktopFrame> {
    let pending = pending.remove(thread_id)?;
    let read = pending.read?;
    let task = read.id();
    read.abort();
    active.remove(&task);
    cancelled.insert(task);
    Some(DesktopFrame::busy(
        pending.request_id,
        "The history read was superseded",
    ))
}

/// Keep history pages typed through dispatch. The native connection consumes
/// them directly and the web socket serializes the envelope and page together.
async fn dispatch_reply(
    state: &HttpState,
    client: &auth::Client,
    connection: &mut rpc::Connection,
    request: RpcRequest,
) -> DesktopReply {
    let id = request.id;
    let history =
        connection.hello && matches!(request.method.as_str(), "threads.open" | "threads.items");
    if !history {
        return DesktopReply::Json(JsonReply(
            rpc::dispatch(state, client, connection, request).await,
        ));
    }
    if client.remote() && rpc::restricted(&state.core, &request.params) {
        return DesktopReply::Json(JsonReply(rpc::Response::new(
            id,
            Err(crate::not_found("Unknown thread")),
        )));
    }
    let reply = if request.method == "threads.open" {
        rpc::open_thread(&state.core, connection, request.params)
            .await
            .map(|snapshot| DesktopReply::Opened(id, Box::new(snapshot)))
    } else {
        rpc::thread_items(&state.core, request.params)
            .await
            .map(|page| DesktopReply::Items(id, page))
    };
    reply.unwrap_or_else(|error| DesktopReply::Json(JsonReply(rpc::Response::new(id, Err(error)))))
}

async fn websocket(mut socket: Socket, state: Arc<HttpState>, host: RequestHost) {
    const MAX_REQUESTS: usize = 32;
    let mut connection = rpc::Connection::default();
    let mut stopping = state.stopping.clone();
    if *stopping.borrow() {
        return;
    }
    let client = tokio::select! {
        _ = stopping.changed() => return,
        result = tokio::time::timeout(Duration::from_secs(4), handshake(&mut socket, &state, host, &mut connection)) => {
            let Ok(Some(client)) = result else { return };
            client
        }
    };
    let mut events = state.core.events.subscribe();
    let transport = if client.remote() { "remote" } else { "local" };
    let presence = state.core.presence_join();
    connection.presence = Some(presence.id());
    let mut requests = tokio::task::JoinSet::new();
    let mut pending_opens = HashMap::new();
    let mut interactive_search = InteractiveSearch::default();
    let mut active_requests = HashSet::new();
    let mut cancelled_reads = HashSet::new();
    let invalidated = client.invalidated(&state, state.auth.changes());
    tokio::pin!(invalidated);
    if *stopping.borrow() {
        return;
    }
    loop {
        let mut completed = None;
        let mut self_revoked = false;
        let mut outgoing = Vec::new();
        let message = tokio::select! {
            _ = &mut invalidated => break,
            _ = stopping.changed() => break,
            incoming = socket.recv() => {
                let incoming = match incoming {
                    Some(Ok(message)) => message,
                    Some(Err(_)) => {
                        state.core.home.log(&format!("{transport} WebSocket receive failed"));
                        break;
                    }
                    None => break,
                };
                match incoming {
                    Message::Text(text) => {
                        let Ok(request) = serde_json::from_str::<RpcRequest>(&text) else {
                            break;
                        };
                        if !client.valid(&state) {
                            break;
                        }
                        let self_revoke = request.method == "remote.revokeDevice"
                            && request.params["deviceId"] == client.device_key();
                        let thread_id = request.params["threadId"].as_str().map(str::to_owned);
                        if matches!(request.method.as_str(), "threads.open" | "threads.close")
                            && let Some(id) = &thread_id {
                                outgoing.extend(supersede_open(
                                    &mut pending_opens, &mut active_requests, &mut cancelled_reads, id,
                                ));
                            }
                        if self_revoke || matches!(request.method.as_str(), "threads.close" | "prefs.set" | "app.presence") {
                            let response = rpc::dispatch(&state, &client, &mut connection, request).await;
                            self_revoked = self_revoke && response.error.is_none();
                            Some(DesktopFrame::reply(response))
                        } else if active_requests.len() >= MAX_REQUESTS {
                            Some(DesktopFrame::busy(request.id, "Too many concurrent requests"))
                        } else {
                            let opened = if matches!(request.method.as_str(), "threads.open" | "threads.rollback") {
                                thread_id
                            } else {
                                None
                            };
                            if let Some(id) = &opened {
                                outgoing.extend(supersede_open(
                                    &mut pending_opens, &mut active_requests, &mut cancelled_reads, id,
                                ));
                            }
                            let read_only = request.method == "threads.open";
                            let request_id = request.id;
                            let subscription = opened.clone();
                            let state = state.clone();
                            let client = client.clone();
                            let search_cancel = (request.method == "search.threads" && request.params["interactive"] == true)
                                .then(|| interactive_search.replace());
                            let task = requests.spawn(async move {
                                let mut request_connection = rpc::Connection::default();
                                request_connection.hello = true;
                                request_connection.search_cancel = search_cancel;
                                let reply = dispatch_reply(&state, &client, &mut request_connection, request).await;
                                (reply.id(), DesktopFrame::Reply(reply), request_connection, opened)
                            });
                            active_requests.insert(task.id());
                            if let Some(id) = subscription {
                                pending_opens.insert(id, PendingOpen {
                                    request_id,
                                    read: read_only.then_some(task),
                                });
                            }
                            None
                        }
                    }
                    Message::Close(frame) => {
                        if frame.is_some_and(|frame| frame.code == HEARTBEAT_TIMEOUT_CLOSE_CODE) {
                            state.core.home.log(&format!("{transport} WebSocket client heartbeat timed out"));
                        }
                        break;
                    }
                    _ => continue,
                }
            }
            Some(result) = requests.join_next_with_id(), if !requests.is_empty() => {
                let (task_id, (response_id, message, request_connection, opened)) = match result {
                    Ok(result) => result,
                    Err(error) => {
                        active_requests.remove(&error.id());
                        cancelled_reads.remove(&error.id());
                        continue;
                    }
                };
                active_requests.remove(&task_id);
                if cancelled_reads.remove(&task_id) {
                    continue;
                }
                if opened.is_none_or(|id| {
                    if !pending_opens.get(&id).is_some_and(|pending| pending.request_id == response_id) {
                        return false;
                    }
                    pending_opens.remove(&id);
                    true
                }) {
                    completed = Some(request_connection);
                }
                Some(message)
            }
            event = events.recv() => {
                if !client.valid(&state) {
                    break;
                }
                match event {
                    Ok(event) if client.remote() && !rpc::paired_event(&state.core,&event) => continue,
                    Ok(event) if !connection.accepts(&event) => continue,
                    Ok(event) if matches!(&*event, ServerEvent::RemoteUpdated { .. }) => {
                        Some(DesktopFrame::Event(Arc::new(ServerEvent::RemoteUpdated {
                            status: auth::status(&state, Some(&client)),
                        })))
                    }
                    Ok(event) => Some(DesktopFrame::Event(event)),
                    Err(broadcast::error::RecvError::Lagged(_)) if connection.hello => Some(DesktopFrame::resync()),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        };
        outgoing.extend(message);
        if self_revoked {
            let _ = tokio::time::timeout(Duration::from_secs(5), async {
                for message in outgoing {
                    socket.send(message).await?;
                }
                socket.close().await
            })
            .await;
            break;
        }
        if let Some(completed) = completed {
            match connection.merge(completed) {
                Some(events) => {
                    for event in events {
                        if (!client.remote() || rpc::paired_event(&state.core, &event))
                            && connection.accepts(&event)
                        {
                            outgoing.push(DesktopFrame::Event(event));
                        }
                    }
                }
                None => outgoing.push(DesktopFrame::resync()),
            }
        }
        for message in outgoing {
            let sent = tokio::select! {
                _ = &mut invalidated => return,
                _ = stopping.changed() => return,
                sent = tokio::time::timeout(Duration::from_secs(10), socket.send(message)) => sent,
            };
            let failure = match sent {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => "send failed",
                Err(_) => "send timed out",
            };
            state
                .core
                .home
                .log(&format!("{transport} WebSocket {failure}"));
            return;
        }
    }
}

async fn static_ui(State(state): State<Arc<HttpState>>, request: Request) -> Response {
    let uri = request.uri();
    if uri.path() == "/api" || uri.path().starts_with("/api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let target = uri.path().trim_start_matches('/');
    let target = if target.is_empty() {
        "index.html"
    } else {
        target
    };
    if target.contains(['\\', ':'])
        || Path::new(target)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut asset = None;
    if let Some(root) = &state.web_dir {
        if let Ok(root) = tokio::fs::canonicalize(root).await {
            for name in [target, "index.html"] {
                if let Ok(path) = tokio::fs::canonicalize(root.join(name)).await
                    && path.starts_with(&root)
                    && let Ok(bytes) = tokio::fs::read(path).await
                {
                    asset = Some((name, Body::from(bytes)));
                    break;
                }
            }
        }
    } else {
        asset = embedded(target).or_else(|| embedded("index.html"));
    }
    let (name, body) = asset.unwrap_or_else(|| ("index.html", Body::from(PLACEHOLDER)));
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let body = if request.method() == Method::HEAD {
        Body::empty()
    } else {
        body
    };
    let mut response = Response::new(body);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref()).unwrap(),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let cache_control = if name.starts_with("assets/") {
        HeaderValue::from_static("public, max-age=31536000, immutable")
    } else {
        HeaderValue::from_static("no-cache")
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, cache_control);
    response
}

fn embedded(name: &str) -> Option<(&str, Body)> {
    let (_, bytes) = EMBEDDED.iter().find(|(path, _)| *path == name)?;
    Some((name, Body::from(*bytes)))
}

#[cfg(test)]
mod desktop_tests {
    use super::*;
    use arco_agent_api::{
        Agent, AgentOptions, EventSink, Session, SessionPage, StartRequest, Transcript, async_trait,
    };
    use arco_proto::rpc::ServerEvent;
    use serde_json::Value;

    #[tokio::test]
    async fn paired_candidate_filters_requests_approvals_and_catalog_events() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(dir.path().join(".arco"), dir.path().into()).unwrap();
        let core = crate::Core::new(
            home,
            crate::registry::Registry::new(Vec::<Arc<dyn Agent>>::new()).unwrap(),
        );
        let candidate = crate::sessions::new_summary("claude", "candidate", "Hidden".into(), None);
        core.home
            .change_state(|s| {
                s.provisional
                    .insert("op".into(), ("claude".into(), Some(candidate.id.clone())));
            })
            .unwrap();
        assert!(rpc::restricted(
            &core,
            &serde_json::json!({"threadId":candidate.id,"requestId":"approval"})
        ));
        assert!(!rpc::restricted(
            &core,
            &serde_json::json!({"threadId":"claude:other"})
        ));
        let event = ServerEvent::ThreadsUpserted {
            threads: vec![candidate],
        };
        assert!(!rpc::paired_event(&core, &event));
        core.home.change_state(|s| s.provisional.clear()).unwrap();
        assert!(rpc::paired_event(&core, &event));
    }
    struct BlockedHistory {
        started: mpsc::UnboundedSender<String>,
        gate: tokio::sync::Semaphore,
        transcript: Transcript,
    }

    #[async_trait]
    impl Agent for BlockedHistory {
        fn id(&self) -> &str {
            "blocked"
        }

        async fn info(&self) -> arco_proto::AgentInfo {
            let mut info = crate::registry::disabled_info(self.id());
            info.installed = true;
            info.auth.state = arco_proto::AuthState::Ok;
            info.capabilities.resume = true;
            info
        }

        async fn authenticate(&self, _: &str) -> Result<arco_proto::rpc::AuthenticateResult> {
            unreachable!()
        }

        async fn options(
            &self,
            _: Option<&Path>,
            _: &std::collections::BTreeMap<String, String>,
        ) -> Result<AgentOptions> {
            Ok(AgentOptions::default())
        }

        async fn list(&self, _: Option<String>) -> Result<SessionPage> {
            Ok(SessionPage::default())
        }

        async fn read(&self, native_id: &str, _: Option<&Path>) -> Result<Transcript> {
            self.started.send(native_id.into()).unwrap();
            let _permit = self.gate.acquire().await.map_err(internal)?;
            Ok(self.transcript.clone())
        }

        async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn attach(
            &self,
            _: &str,
            _: Option<&Path>,
            _: EventSink,
        ) -> Result<Arc<dyn Session>> {
            unreachable!()
        }

        async fn shutdown(&self) {}
    }

    struct BlockedUpdater {
        started: mpsc::UnboundedSender<()>,
        gate: Arc<tokio::sync::Semaphore>,
    }

    impl crate::updater::UpdateDriver for BlockedUpdater {
        fn check(&self) -> crate::updater::UpdateFuture<'_, arco_proto::rpc::UpdateCheckResult> {
            Box::pin(async move {
                let _ = self.started.send(());
                let _permit = self.gate.acquire().await.map_err(internal)?;
                Ok(arco_proto::rpc::UpdateCheckResult {
                    current_version: "test".into(),
                    latest_version: None,
                    available: false,
                    can_auto_install: false,
                    release_url: None,
                    notes: None,
                    published_at: None,
                })
            })
        }

        fn install(
            &self,
            _publish: Arc<dyn Fn(ServerEvent) + Send + Sync>,
        ) -> crate::updater::UpdateFuture<'_, arco_proto::rpc::UpdateInstallResult> {
            Box::pin(async { Err(internal("The test never installs an update")) })
        }
    }

    fn fixture() -> (tempfile::TempDir, Arc<HttpState>, watch::Sender<bool>) {
        fixture_with_registry(crate::registry::Registry::default())
    }

    fn fixture_with_registry(
        registry: crate::registry::Registry,
    ) -> (tempfile::TempDir, Arc<HttpState>, watch::Sender<bool>) {
        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let core = Core::new(home, registry);
        let (stop, stopping) = watch::channel(false);
        let state = Arc::new(HttpState {
            core,
            auth: auth::Auth::new(),
            address: "127.0.0.1:47600".parse().unwrap(),
            web_dir: None,
            stopping,
            starts: rpc::StartReceipts::default(),
            lan_router: Mutex::new(None),
        });
        (root, state, stop)
    }

    async fn request(
        connection: &mut DesktopConnection,
        id: u64,
        method: &str,
        params: Value,
    ) -> Value {
        connection
            .send(json!({"id":id,"method":method,"params":params}).to_string())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = connection
                    .recv()
                    .await
                    .expect("the connection remains open");
                let response = json_of(response);
                if response["id"] == id {
                    return response;
                }
            }
        })
        .await
        .expect("the in-process RPC completes without a TCP connection")
    }

    /// What a WebSocket client would have parsed from the same frame.
    fn json_of(frame: DesktopFrame) -> Value {
        serde_json::from_str(&frame.text().unwrap()).unwrap()
    }

    async fn hello(connection: &mut DesktopConnection) {
        let session = connection.session().to_owned();
        let response = request(
            connection,
            1,
            "app.hello",
            json!({"protocolVersion":1,"clientName":"desktop-test","session":session}),
        )
        .await;
        assert!(response.get("error").is_none());
        assert_eq!(response["result"]["remoteClient"], false);
    }

    #[tokio::test]
    async fn superseded_history_reads_release_request_capacity_without_tcp() {
        let (started, mut starts) = mpsc::unbounded_channel();
        let agent = Arc::new(BlockedHistory {
            started,
            gate: tokio::sync::Semaphore::new(0),
            transcript: Transcript::default(),
        });
        let registry = crate::registry::Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        let (_root, state, _stop) = fixture_with_registry(registry);
        let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
        hello(&mut connection).await;
        let sender = connection.requests.clone();
        let producer_state = state.clone();
        let producer = tokio::spawn(async move {
            for index in 0..128_u64 {
                if index > 0 && index % 2 == 0 {
                    sender
                        .send(
                            json!({
                                "id":1000+index,"method":"threads.close",
                                "params":{"threadId":format!("blocked:{}",index/2-1)}
                            })
                            .to_string(),
                        )
                        .await
                        .unwrap();
                }
                sender
                    .send(
                        json!({
                            "id":2+index,"method":"threads.open",
                            "params":{"threadId":format!("blocked:{}",index/2),"limit":200}
                        })
                        .to_string(),
                    )
                    .await
                    .unwrap();
                assert_eq!(starts.recv().await.unwrap(), (index / 2).to_string());
            }
            sender
                .send(json!({"id":2000,"method":"projects.list","params":{}}).to_string())
                .await
                .unwrap();
            sender
                .send(
                    json!({"id":2001,"method":"prefs.set","params":{"prefs":{"language":"zh"}}})
                        .to_string(),
                )
                .await
                .unwrap();
            producer_state.core.publish(ServerEvent::ProjectsUpdated {
                projects: Vec::new(),
            });
            agent.gate.add_permits(1);
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut replies = HashSet::new();
            let mut received_event = false;
            while replies.len() < 193 || !received_event {
                let response = json_of(connection.recv().await.unwrap());
                let Some(id) = response["id"].as_u64() else {
                    received_event |= response["event"] == "projects.updated";
                    continue;
                };
                assert!(
                    replies.insert(id),
                    "each request receives exactly one reply: {id}"
                );
                if (2..129).contains(&id) {
                    assert_eq!(response["error"]["code"], "busy");
                    assert_eq!(
                        response["error"]["message"],
                        "The history read was superseded"
                    );
                } else {
                    assert!(response.get("error").is_none(), "{response}");
                    if id == 129 {
                        assert_eq!(response["result"]["thread"]["id"], "blocked:63");
                    }
                }
            }
            producer.await.unwrap();
        })
        .await
        .expect("switching history never leaves 32 obsolete reads occupying the RPC limit");
        assert!(state.core.sessions.get("blocked:0").is_none());
        assert!(state.core.sessions.get("blocked:63").is_some());
        assert_eq!(state.core.home.prefs("local")["language"], "zh");
    }

    #[tokio::test]
    async fn closing_or_reopening_keeps_the_rollback_reply_without_tcp() {
        let (started, mut starts) = mpsc::unbounded_channel();
        let agent = Arc::new(BlockedHistory {
            started,
            gate: tokio::sync::Semaphore::new(0),
            transcript: Transcript::default(),
        });
        let registry = crate::registry::Registry::new([agent.clone() as Arc<dyn Agent>]).unwrap();
        let (_root, state, _stop) = fixture_with_registry(registry);
        let mut connection = DesktopConnector::new(state).unwrap().connect();
        hello(&mut connection).await;
        connection.send(json!({
            "id":2,"method":"threads.rollback","params":{
                "threadId":"blocked:rollback","beforeTurnId":"turn","lastSeenUserMessageId":"message"
            }
        }).to_string()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), starts.recv())
            .await
            .unwrap()
            .unwrap();
        let closed = request(
            &mut connection,
            3,
            "threads.close",
            json!({"threadId":"blocked:rollback"}),
        )
        .await;
        assert!(closed.get("error").is_none());
        connection
            .send(
                json!({
                    "id":4,"method":"threads.open","params":{"threadId":"blocked:rollback"}
                })
                .to_string(),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), starts.recv())
            .await
            .unwrap()
            .unwrap();
        agent.gate.add_permits(2);
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut replies = HashSet::new();
            while replies.len() < 2 {
                let response = json_of(connection.recv().await.unwrap());
                let Some(id) = response["id"].as_u64() else { continue };
                assert!(replies.insert(id));
                match id {
                    2 => {
                        assert_eq!(response["error"]["code"], "bad_request");
                        assert_eq!(response["error"]["message"], "Agent does not support conversation rollback");
                    }
                    4 => assert!(response.get("error").is_none()),
                    _ => panic!("unexpected reply: {response}"),
                }
            }
        }).await.expect("the original mutation request retains its own completion reply after a close and a newer open");
    }

    #[tokio::test]
    async fn desktop_connection_authenticates_and_cleans_presence_without_tcp() {
        let (_root, state, _stop) = fixture();
        let connector = DesktopConnector::new(state.clone()).unwrap();
        let mut connection = connector.connect();
        let rejected = request(&mut connection, 0, "app.ping", json!({})).await;
        assert_eq!(rejected["error"]["code"], "unauthorized");
        hello(&mut connection).await;
        let visible = request(&mut connection, 2, "app.presence", json!({"visible":true})).await;
        assert!(visible.get("error").is_none());
        assert!(state.core.presence.snapshot().0);
        let projects = request(&mut connection, 3, "projects.list", json!({})).await;
        assert_eq!(projects["result"]["projects"], json!([]));
        let prefs = request(
            &mut connection,
            4,
            "prefs.set",
            json!({"prefs":{"language":"zh"}}),
        )
        .await;
        assert!(prefs.get("error").is_none());
        assert_eq!(state.core.home.prefs("local")["language"], "zh");
        let mut tap = state.core.events.subscribe();
        state.core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
        let published = tap.recv().await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(5), connection.recv())
            .await
            .unwrap()
            .unwrap();
        let DesktopFrame::Event(event) = frame else {
            panic!("the desktop receives the broadcast event, not a reply");
        };
        assert!(
            Arc::ptr_eq(&event, &published),
            "the desktop shares the broadcast allocation instead of a JSON round trip"
        );
        drop(connection);
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.core.presence.snapshot().0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping the desktop connection releases presence");
    }

    #[tokio::test]
    async fn desktop_reconnections_share_start_receipts_without_tcp() {
        let (_root, state, _stop) = fixture();
        let connector = DesktopConnector::new(state).unwrap();
        let mut first = connector.connect();
        hello(&mut first).await;
        let params = json!({
            "agentId":"missing-test-agent", "cwd":"", "content":[{"type":"text","text":"test"}],
            "clientMessageId":"desktop-receipt-test"
        });
        let rejected = request(&mut first, 2, "threads.start", params.clone()).await;
        assert!(rejected["error"]["code"].is_string());
        assert_ne!(rejected["error"]["code"], "delivery_unknown");
        drop(first);
        let mut second = connector.clone().connect();
        hello(&mut second).await;
        let mut params = params;
        params["recoverOnly"] = true.into();
        let recovered = request(&mut second, 2, "threads.start", params).await;
        assert_eq!(recovered["error"], rejected["error"]);
    }

    #[tokio::test]
    async fn desktop_rejects_oversized_requests_without_poisoning_the_connection() {
        let (_root, state, _stop) = fixture();
        let connector = DesktopConnector::new(state).unwrap();
        let mut connection = connector.connect();
        hello(&mut connection).await;
        assert!(
            connection
                .send("x".repeat(MAX_MESSAGE_BYTES + 1))
                .await
                .is_err()
        );
        let projects = request(&mut connection, 2, "projects.list", json!({})).await;
        assert_eq!(projects["result"]["projects"], json!([]));
    }

    #[tokio::test]
    async fn blocked_desktop_requests_keep_control_and_events_live_at_the_concurrency_limit() {
        let (_root, state, _stop) = fixture();
        let (started, mut starts) = mpsc::unbounded_channel();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        state.core.set_updater(Arc::new(BlockedUpdater {
            started,
            gate: gate.clone(),
        }));
        let connector = DesktopConnector::new(state.clone()).unwrap();
        let mut connection = connector.connect();
        hello(&mut connection).await;
        for id in 2..34 {
            connection
                .send(json!({"id":id,"method":"app.checkUpdate","params":{}}).to_string())
                .await
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            for _ in 0..32 {
                starts.recv().await.unwrap();
            }
        })
        .await
        .expect("all 32 real RPC futures start while the updater remains blocked");
        let busy = request(&mut connection, 40, "projects.list", json!({})).await;
        assert_eq!(busy["error"]["code"], "busy");
        let prefs = request(
            &mut connection,
            41,
            "prefs.set",
            json!({"prefs":{"language":"zh"}}),
        )
        .await;
        assert!(prefs.get("error").is_none());
        assert_eq!(state.core.home.prefs("local")["language"], "zh");
        state.core.publish(ServerEvent::ProjectsUpdated {
            projects: Vec::new(),
        });
        let event = tokio::time::timeout(Duration::from_secs(5), connection.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(json_of(event)["event"], "projects.updated");
        gate.add_permits(32);
        let replies = tokio::time::timeout(Duration::from_secs(5), async {
            let mut replies = std::collections::HashSet::new();
            while replies.len() < 32 {
                let response = json_of(connection.recv().await.unwrap());
                let id = response["id"].as_u64().unwrap();
                assert!((2..34).contains(&id));
                assert!(response.get("error").is_none());
                assert!(replies.insert(id), "a completed request is delivered once");
            }
            replies
        })
        .await
        .expect("releasing the updater completes every held RPC");
        assert_eq!(replies.len(), 32);
        let projects = request(&mut connection, 42, "projects.list", json!({})).await;
        assert_eq!(projects["result"]["projects"], json!([]));
    }

    #[tokio::test]
    async fn invalidating_a_local_session_closes_other_desktop_connections() {
        let (_root, state, _stop) = fixture();
        let connector = DesktopConnector::new(state.clone()).unwrap();
        let mut victim = connector.connect();
        hello(&mut victim).await;
        request(&mut victim, 2, "app.presence", json!({"visible":true})).await;
        assert!(state.core.presence.snapshot().0);
        let mut revoker = connector.connect();
        hello(&mut revoker).await;
        let revoked = request(
            &mut revoker,
            2,
            "remote.revokeDevice",
            json!({"deviceId":"local"}),
        )
        .await;
        assert!(revoked.get("error").is_none());
        tokio::time::timeout(Duration::from_secs(5), async {
            while victim.recv().await.is_some() {}
        })
        .await
        .expect("local-session revocation reaches every in-process connection");
        assert!(!state.core.presence.snapshot().0);
    }

    #[tokio::test]
    async fn stopping_the_core_cancels_a_backpressured_desktop_sender() {
        let (_root, state, stop) = fixture();
        let connector = DesktopConnector::new(state.clone()).unwrap();
        let mut connection = connector.connect();
        hello(&mut connection).await;
        request(&mut connection, 2, "app.presence", json!({"visible":true})).await;
        for _ in 0..100 {
            state.core.publish(ServerEvent::ProjectsUpdated {
                projects: Vec::new(),
            });
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while connection.responses.len() != 64 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the bounded output channel fills without a consumer");
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.core.presence.snapshot().0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown must release presence before the consumer drains its full channel");
        let mut remaining = 0;
        while connection.recv().await.is_some() {
            remaining += 1;
        }
        assert_eq!(remaining, 64);
        assert!(connection.send("{}".into()).await.is_err());
    }

    #[tokio::test]
    async fn lagging_desktop_connection_resynchronizes_without_tcp_or_closing() {
        let (_root, state, _stop) = fixture();
        let connector = DesktopConnector::new(state.clone()).unwrap();
        let mut connection = connector.connect();
        hello(&mut connection).await;
        for _ in 0..2048 {
            state.core.publish(ServerEvent::ProjectsUpdated {
                projects: Vec::new(),
            });
        }
        let event = tokio::time::timeout(Duration::from_secs(5), connection.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(event, DesktopFrame::Event(event) if matches!(*event, ServerEvent::AppResync {}))
        );
        let projects = request(&mut connection, 2, "projects.list", json!({})).await;
        assert_eq!(projects["result"]["projects"], json!([]));
    }

    #[tokio::test]
    async fn desktop_replies_keep_their_batch_order_without_json() {
        let (started, mut starts) = mpsc::unbounded_channel();
        let agent = Arc::new(BlockedHistory {
            started,
            gate: tokio::sync::Semaphore::new(0),
            transcript: Transcript::default(),
        });
        let registry = crate::registry::Registry::new([agent as Arc<dyn Agent>]).unwrap();
        let (_root, state, _stop) = fixture_with_registry(registry);
        let mut connection = DesktopConnector::new(state).unwrap().connect();
        hello(&mut connection).await;
        for (id, method) in [(2, "threads.open"), (3, "threads.close")] {
            connection
                .send(
                    json!({"id":id,"method":method,"params":{"threadId":"blocked:a"}}).to_string(),
                )
                .await
                .unwrap();
            if id == 2 {
                tokio::time::timeout(Duration::from_secs(5), starts.recv())
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
        let mut replies = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while replies.len() < 2 {
                match connection.recv().await.unwrap() {
                    DesktopFrame::Reply(DesktopReply::Json(reply)) => replies.push(reply),
                    DesktopFrame::Reply(_) => {
                        panic!("the superseded read must not deliver history")
                    }
                    DesktopFrame::Event(_) => {}
                }
            }
        })
        .await
        .expect("closing the thread answers the superseded read and the close");
        assert_eq!(replies[0].id(), 2);
        assert_eq!(
            replies[0].error().map(|error| error.code),
            Some(ErrorCode::Busy)
        );
        assert_eq!(replies[1].id(), 3);
        assert!(replies[1].error().is_none());
        assert!(replies[1].result().is_some());
    }

    fn history_transcript() -> Transcript {
        use arco_proto::{ItemKind, ToolCall, ToolContent, ToolKind, ToolStatus};
        let mut items: Vec<_> = (0..6)
            .map(|index| arco_agent_api::ItemDraft {
                id: format!("message-{index}"),
                ts: Some(index),
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: format!("message {index}"),
                    streaming: false,
                },
            })
            .collect();
        items.push(arco_agent_api::ItemDraft {
            id: "shell".into(),
            ts: None,
            turn_id: None,
            kind: ItemKind::ToolCall(ToolCall {
                call_id: "shell".into(),
                kind: ToolKind::Execute,
                name: Some("Bash".into()),
                title: "ls".into(),
                status: ToolStatus::Completed,
                input: None,
                output: None,
                content: vec![ToolContent::Terminal {
                    command: Some("ls".into()),
                    cwd: None,
                    output: "x".repeat(9 * 1024),
                    output_deferred: None,
                    exit_code: Some(0),
                }],
                locations: Vec::new(),
                child_thread_ids: Vec::new(),
            }),
        });
        Transcript {
            items,
            ..Transcript::default()
        }
    }

    async fn desktop_reply(connection: &mut DesktopConnection, id: u64) -> DesktopReply {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let DesktopFrame::Reply(reply) = connection.recv().await.unwrap()
                    && reply.id() == id
                {
                    return reply;
                }
            }
        })
        .await
        .expect("the in-process history request completes")
    }

    #[tokio::test]
    async fn desktop_history_replies_are_typed_and_match_the_websocket_json() {
        let (started, _starts) = mpsc::unbounded_channel();
        let agent = Arc::new(BlockedHistory {
            started,
            gate: tokio::sync::Semaphore::new(64),
            transcript: history_transcript(),
        });
        let registry = crate::registry::Registry::new([agent as Arc<dyn Agent>]).unwrap();
        let (_root, state, _stop) = fixture_with_registry(registry);
        let mut connection = DesktopConnector::new(state.clone()).unwrap().connect();
        hello(&mut connection).await;
        let client = state
            .auth
            .client(&state, connection.session(), &RequestHost::Local)
            .unwrap();
        let browser_reply = |id: u64, method: &str, params: &Value| {
            let request = RpcRequest {
                id,
                method: method.into(),
                params: params.clone(),
            };
            let (state, client) = (state.clone(), client.clone());
            async move {
                let mut request_connection = rpc::Connection::default();
                request_connection.hello = true;
                let response =
                    rpc::dispatch(&state, &client, &mut request_connection, request).await;
                serde_json::to_string(&response).unwrap()
            }
        };

        let open = json!({"threadId":"blocked:history","limit":3,"deferTerminalOutput":true});
        connection
            .send(json!({"id":2,"method":"threads.open","params":open}).to_string())
            .await
            .unwrap();
        let reply = desktop_reply(&mut connection, 2).await;
        let browser = browser_reply(2, "threads.open", &open).await;
        let frame = DesktopFrame::Reply(reply);
        assert_eq!(frame.text().unwrap(), browser);
        let DesktopFrame::Reply(DesktopReply::Opened(2, snapshot)) = frame else {
            panic!("the desktop receives the open snapshot as a value");
        };
        assert!(snapshot.has_more);
        assert!(!snapshot.items.is_empty());
        assert!(snapshot.items.iter().any(|item| matches!(
            &item.kind,
            arco_proto::ItemKind::ToolCall(tool) if matches!(
                &tool.content[..],
                [arco_proto::ToolContent::Terminal { output, output_deferred: Some(true), .. }]
                    if output.is_empty()
            )
        )));
        let browser: Value = serde_json::from_str(&browser).unwrap();
        assert_eq!(browser["result"]["thread"]["id"], "blocked:history");

        let before = snapshot
            .items
            .iter()
            .map(|item| item.ordinal)
            .min()
            .unwrap();
        let items = json!({
            "threadId":"blocked:history","before":before,"limit":2,
            "snapshotSeq":snapshot.seq,"deferTerminalOutput":true
        });
        connection
            .send(json!({"id":3,"method":"threads.items","params":items}).to_string())
            .await
            .unwrap();
        let reply = desktop_reply(&mut connection, 3).await;
        let browser = browser_reply(3, "threads.items", &items).await;
        let frame = DesktopFrame::Reply(reply);
        assert_eq!(frame.text().unwrap(), browser);
        let DesktopFrame::Reply(DesktopReply::Items(3, page)) = frame else {
            panic!("the desktop receives the older page as a value");
        };
        assert_eq!(page.items.len(), 2);
        assert!(page.items.iter().all(|item| item.ordinal < before));
        assert!(page.has_more);

        let missing = json!({"threadId":"blocked:history","before":"not a number"});
        connection
            .send(json!({"id":4,"method":"threads.items","params":missing}).to_string())
            .await
            .unwrap();
        let reply = desktop_reply(&mut connection, 4).await;
        let browser = browser_reply(4, "threads.items", &missing).await;
        let frame = DesktopFrame::Reply(reply);
        assert_eq!(frame.text().unwrap(), browser);
        let DesktopFrame::Reply(DesktopReply::Json(reply)) = frame else {
            panic!("history errors keep the JSON error reply");
        };
        assert_eq!(
            reply.error().map(|error| error.code),
            Some(ErrorCode::BadRequest)
        );
    }

    #[test]
    fn websocket_frames_keep_their_json_text() {
        assert_eq!(
            DesktopFrame::resync().text().unwrap(),
            r#"{"event":"app.resync","data":{}}"#
        );
        assert_eq!(
            DesktopFrame::busy(7, "Too many concurrent requests")
                .text()
                .unwrap(),
            r#"{"id":7,"error":{"code":"busy","message":"Too many concurrent requests"}}"#
        );
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[tokio::test]
    async fn chooses_a_stable_default_and_skips_bound_ports() {
        let first = bind_loopback(None).await.unwrap();
        let second = bind_loopback(None).await.unwrap();
        let first_port = first.local_addr().unwrap().port();
        assert!(first_port >= DEFAULT_PORT);
        assert!(second.local_addr().unwrap().port() > first_port);
    }

    #[tokio::test]
    async fn lagging_websocket_requests_resynchronization_without_closing() {
        use arco_proto::rpc::ServerEvent;
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::{connect_async, tungstenite};

        let root = tempfile::tempdir().unwrap();
        let home = crate::home::Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let session = home.new_local_session().unwrap();
        let core = Core::new(home, crate::registry::Registry::default());
        let server = Server::bind(core.clone(), Some(0)).await.unwrap();
        let request = format!("ws://{}/api/ws", server.address());
        let (stop, stopping) = tokio::sync::oneshot::channel();
        let serving = tokio::spawn(server.serve(async {
            let _ = stopping.await;
        }));
        let (mut socket, _) = connect_async(request).await.unwrap();
        socket.send(tungstenite::Message::Text(json!({
            "id": 1, "method": "app.hello", "params": {"protocolVersion": 1, "clientName": "test", "session": session},
        }).to_string().into())).await.unwrap();
        let frame = socket.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(frame.to_text().unwrap()).unwrap()["id"],
            1
        );
        for _ in 0..2048 {
            core.publish(ServerEvent::ProjectsUpdated {
                projects: Vec::new(),
            });
        }
        let frame = socket.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(frame.to_text().unwrap()).unwrap()["event"],
            "app.resync"
        );
        socket
            .send(tungstenite::Message::Text(
                json!({
                    "id": 2, "method": "projects.list", "params": {},
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = socket.next().await.unwrap().unwrap();
                let value: serde_json::Value =
                    serde_json::from_str(frame.to_text().unwrap()).unwrap();
                if value["id"] == 2 {
                    assert_eq!(value["result"]["projects"], json!([]));
                    break;
                }
            }
        })
        .await
        .unwrap();
        stop.send(()).unwrap();
        serving.await.unwrap().unwrap();
    }
}

#[test]
fn interactive_search_cancels_only_the_same_socket_and_stops_on_disconnect() {
    use arco_agent_api::blocking::cancelled;
    let mut first = InteractiveSearch::default();
    let mut second = InteractiveSearch::default();
    let old = first.replace();
    let other = second.replace();
    let latest = first.replace();
    assert!(old.scope(cancelled));
    assert!(!latest.scope(cancelled));
    drop(first);
    assert!(latest.scope(cancelled));
    assert!(!other.scope(cancelled));
    assert!(!cancelled());
}
