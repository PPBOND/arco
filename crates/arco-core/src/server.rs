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
    reads_content,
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
mod relay;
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
        match self.0.result.as_ref()? {
            rpc::Output::Json(raw) => Some(raw.get()),
            rpc::Output::Packet(_) => None,
        }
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

    pub fn text(&self) -> serde_json::Result<String> {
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

/// Start the desktop protocol over a private stream without a network listener.
/// The owning SSH process holds the stop sender until the transport closes.
pub fn ssh_connection(
    core: Arc<Core>,
    path: String,
) -> Result<(DesktopConnection, watch::Sender<bool>)> {
    core.add_project(arco_proto::rpc::ProjectAddParams { path, create: None })?;
    let (stop, stopping) = watch::channel(false);
    let state = Arc::new(HttpState {
        core: core.clone(),
        auth: auth::Auth::new(),
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        web_dir: None,
        stopping,
        starts: rpc::StartReceipts::default(),
        lan_router: Mutex::new(None),
    });
    let connection = DesktopConnector::new(state)?.connect();
    tokio::spawn(core.clone().history_worker());
    tokio::spawn(core.clone().session_worker());
    tokio::spawn(core.rate_limits_worker());
    Ok((connection, stop))
}

impl DesktopConnection {
    pub fn request_sender(&self) -> mpsc::Sender<String> {
        self.requests.clone()
    }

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
    Relay(Box<arco_relay_client::Connection>),
    Web(Box<WebSocket>),
    Local {
        incoming: mpsc::Receiver<String>,
        outgoing: mpsc::Sender<DesktopFrame>,
    },
}

impl Socket {
    async fn recv(&mut self) -> Option<std::result::Result<Message, String>> {
        match self {
            Self::Relay(socket) => Some(
                socket
                    .recv_bytes()
                    .await
                    .map(|s| Message::Binary(s.into()))
                    .map_err(|_| "Relay closed".into()),
            ),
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
            Self::Relay(socket) => {
                let packet = relay::encoding::frame(frame, socket.budget.as_ref())?;
                socket
                    .send_bytes(&packet.data)
                    .await
                    .map_err(|_| "Relay closed".into())
            }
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
            Self::Local { .. } | Self::Relay(_) => Ok(()),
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

// Assign cancellation in receive order, before the scheduler can reorder
// workers. A device must never interrupt a different socket or a CLI read.
#[derive(Default)]
struct InteractiveSearch(arco_agent_api::blocking::Cancellation);

struct PendingOpen {
    request_id: u64,
    read: Option<tokio::task::AbortHandle>,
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
    serve_asset(target, &state, request.method() == Method::HEAD).await
}

async fn serve_asset(target: &str, state: &HttpState, head: bool) -> Response {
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
    let body = if head { Body::empty() } else { body };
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

#[path = "server/desktop_tests.rs"]
#[cfg(test)]
mod desktop_tests;

#[path = "server/port_tests.rs"]
#[cfg(test)]
mod port_tests;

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

#[path = "server/listener.rs"]
mod listener;
use listener::*;
#[path = "server/connection.rs"]
mod connection;
use connection::*;
