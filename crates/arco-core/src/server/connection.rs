use super::*;
use std::collections::{VecDeque, hash_map::Entry};

const MAX_REQUESTS: usize = 32;

#[path = "preferences.rs"]
mod preferences;
mod relay_trace;

pub(super) fn supersede_open(
    pending: &mut HashMap<Arc<str>, PendingOpen>,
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
pub(super) async fn dispatch_reply(
    state: &Arc<HttpState>,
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
    if request.method == "threads.open"
        && let auth::Client::Relay(principal) = client
    {
        return relay::encoding::scoped(principal.budget.clone(), id, false, async {
            let result = rpc::relay_open(&state.core, connection, request.params).await;
            DesktopReply::Json(JsonReply(rpc::Response::new(id, result)))
        })
        .await;
    }
    let reply = if request.method == "threads.open" {
        rpc::open_thread(&state.core, connection, request.params)
            .await
            .map(|snapshot| DesktopReply::Opened(id, Box::new(snapshot)))
    } else {
        rpc::thread_items(&state.core, connection, request.params)
            .await
            .map(|page| DesktopReply::Items(id, page))
    };
    reply.unwrap_or_else(|error| DesktopReply::Json(JsonReply(rpc::Response::new(id, Err(error)))))
}

pub(super) async fn websocket(mut socket: Socket, state: Arc<HttpState>, host: RequestHost) {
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
    authenticated(socket, state, connection, client).await;
}

pub(super) async fn authenticated(
    mut socket: Socket,
    state: Arc<HttpState>,
    connection: rpc::Connection,
    client: auth::Client,
) {
    let mut stopping = state.stopping.clone();
    let mut connection = connection;
    let mut events = (!connection.content_only).then(|| state.core.events.subscribe());
    let transport = if client.remote() { "remote" } else { "local" };
    let presence = state.core.presence_join();
    connection.presence = Some(presence.id());
    let client = Arc::new(client);
    let mut session = SocketSession::new(&state, &client, connection);
    let invalidated = client.invalidated(&state, state.auth.changes());
    tokio::pin!(invalidated);
    if *stopping.borrow() {
        return;
    }
    loop {
        tokio::select! {
            _ = &mut invalidated => break,
            _ = stopping.changed() => break,
            incoming = socket.recv() => {
                if !session.receive(incoming, transport).await {
                    break;
                }
            },
            Some(result) = session.requests.join_next_with_id(), if !session.requests.is_empty() => {
                session.complete(result);
            },
            Some(result) = session.controls.join_next_with_id(), if !session.controls.is_empty() => {
                session.complete(result);
            },
            reply = session.preferences.next() => {
                let Some(frame) = reply else { break };
                session.outgoing.push_back(frame);
            },
            event = next_event(&mut events) => {
                if !session.event(event) {
                    break;
                }
            },
        }
        if session.revoked {
            session.close_revoked(&mut socket).await;
            break;
        }
        while let Some(frame) = session.outgoing.pop_front() {
            tokio::select! {
              _ = &mut invalidated => return,
              _ = stopping.changed() => return,
              sent = send_frame(&mut socket, frame, &state, transport, &mut session) => if !sent { return; },
            }
        }
    }
}

type Event = std::result::Result<Arc<ServerEvent>, broadcast::error::RecvError>;

/// Waits forever on a connection that takes no events.
async fn next_event(events: &mut Option<broadcast::Receiver<Arc<ServerEvent>>>) -> Event {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

type CompletedRequest = (u64, DesktopFrame, rpc::Connection, Option<Arc<str>>);
struct SocketSession<'a> {
    state: &'a Arc<HttpState>,
    client: &'a Arc<auth::Client>,
    connection: rpc::Connection,
    requests: tokio::task::JoinSet<CompletedRequest>,
    controls: tokio::task::JoinSet<CompletedRequest>,
    active_requests: HashSet<tokio::task::Id>,
    cancelled_reads: HashSet<tokio::task::Id>,
    pending_opens: HashMap<Arc<str>, PendingOpen>,
    interactive_search: InteractiveSearch,
    preferences: preferences::Lane,
    trace: Option<relay_trace::Trace>,
    outgoing: VecDeque<DesktopFrame>,
    revoked: bool,
}

async fn send_frame(
    socket: &mut Socket,
    frame: DesktopFrame,
    state: &HttpState,
    transport: &str,
    session: &mut SocketSession<'_>,
) -> bool {
    const LIMIT: Duration = Duration::from_secs(10);
    // A large answer takes minutes on a weak mobile network. The relay connection gives up by
    // itself once nothing moves any more.
    let limited = !matches!(socket, Socket::Relay(_));
    let send = async {
        if let Socket::Relay(relay) = socket {
            let label = session.trace.map(|_| relay_trace::label(&frame));
            let mut packet = relay::encoding::frame(frame, relay.budget.as_ref())?;
            if session.connection.deflate {
                packet = relay::encoding::shrink(packet).await?;
            }
            if let (Some(trace), Some(label)) = (session.trace, label) {
                trace.writing(label, packet.data.len());
            }
            let result = relay
                .send_servicing(&packet.data, session)
                .await
                .map_err(|_| "Relay closed".to_string());
            if let Some(trace) = session.trace {
                trace.wrote(result.is_ok());
            }
            result
        } else {
            socket.send(frame).await
        }
    };
    let sent = if limited {
        tokio::time::timeout(LIMIT, send).await
    } else {
        Ok(send.await)
    };
    let failure = match sent {
        Ok(Ok(())) => return true,
        Ok(Err(error)) => format!("send failed: {}", diagnostic(&error)),
        Err(_) => format!("send timed out after {} s", LIMIT.as_secs()),
    };
    state
        .core
        .home
        .log(&format!("{transport} WebSocket {failure}"));
    false
}

/// Why a link ended, for `core.log`: a relay close, a missed heartbeat or an I/O error read
/// differently. Link errors carry no credentials or paths; the length is still bounded.
fn diagnostic(error: &str) -> String {
    error.chars().take(200).collect()
}

impl<'a> SocketSession<'a> {
    fn new(
        state: &'a Arc<HttpState>,
        client: &'a Arc<auth::Client>,
        connection: rpc::Connection,
    ) -> Self {
        let trace = if matches!(client.as_ref(), auth::Client::Relay(_)) {
            connection.presence.and_then(relay_trace::Trace::new)
        } else {
            None
        };
        Self {
            state,
            client,
            connection,
            trace,
            active_requests: HashSet::new(),
            cancelled_reads: HashSet::new(),
            requests: tokio::task::JoinSet::new(),
            controls: tokio::task::JoinSet::new(),
            pending_opens: HashMap::new(),
            interactive_search: InteractiveSearch::default(),
            preferences: preferences::Lane::default(),
            outgoing: VecDeque::new(),
            revoked: false,
        }
    }
    async fn receive(
        &mut self,
        incoming: Option<std::result::Result<Message, String>>,
        transport: &str,
    ) -> bool {
        let message = match incoming {
            Some(Ok(message)) => message,
            Some(Err(error)) => {
                self.state.core.home.log(&format!(
                    "{transport} WebSocket receive failed: {}",
                    diagnostic(&error)
                ));
                return false;
            }
            None => return false,
        };
        match message {
            Message::Text(_) | Message::Binary(_) => {
                let (request, size) = match (self.client.as_ref(), &message) {
                    (auth::Client::Relay(_), Message::Binary(data)) => (
                        arco_relay_client::packet::parse_request(data).ok(),
                        data.len(),
                    ),
                    (auth::Client::Relay(_), _) => return false,
                    (_, Message::Text(text)) => {
                        (serde_json::from_str::<RpcRequest>(text).ok(), text.len())
                    }
                    _ => return true,
                };
                let Some(request) = request else {
                    return false;
                };
                if !self.client.valid(self.state) {
                    return false;
                }
                if let Some(trace) = self.trace {
                    trace.request("receive", &request);
                }
                if self.refuses(&request.method) {
                    let error = crate::bad_request("This connection only reads content");
                    self.outgoing
                        .push_back(DesktopFrame::reply(rpc::Response::new(
                            request.id,
                            Err(error),
                        )));
                } else if matches!(request.method.as_str(), "prefs.get" | "prefs.set") {
                    let id = request.id;
                    if !self
                        .preferences
                        .submit(self.state, self.client, request, size, self.trace)
                    {
                        self.outgoing
                            .push_back(DesktopFrame::busy(id, "Preference queue is full"));
                    }
                } else {
                    self.request(request).await;
                }
            }
            Message::Close(frame) => {
                if frame.is_some_and(|frame| frame.code == HEARTBEAT_TIMEOUT_CLOSE_CODE) {
                    self.state
                        .core
                        .home
                        .log(&format!("{transport} WebSocket client heartbeat timed out"));
                }
                return false;
            }
            _ => {}
        }
        true
    }

    fn refuses(&self, method: &str) -> bool {
        self.connection.content_only && method != "app.ping" && !reads_content(method)
    }

    fn supersede(&mut self, id: &str) {
        self.outgoing.extend(supersede_open(
            &mut self.pending_opens,
            &mut self.active_requests,
            &mut self.cancelled_reads,
            id,
        ));
    }
}
impl arco_relay_client::ControlHandler for SocketSession<'_> {
    fn ready_reply(&mut self) -> Option<(Vec<u8>, Option<arco_relay_client::memory::Lease>)> {
        // Only these independent tasks can pass an active transfer. A large
        // approval list keeps its original lease until the ordinary write.
        let mut result = self.controls.try_join_next_with_id()?;
        if let Ok((task, (_, DesktopFrame::Reply(DesktopReply::Json(reply)), _, _))) = &mut result
            && self.client.valid(self.state)
            && let Some(packet) = relay::encoding::take_priority(&mut reply.0)
        {
            self.active_requests.remove(task);
            return Some((packet.data, packet.lease));
        }
        self.complete(result);
        None
    }
    // During a large send, admit only small independent controls. A rejected
    // peek is retained by the transport for normal ordered dispatch.
    async fn handle(
        &mut self,
        message: &[u8],
        can_reply: bool,
    ) -> anyhow::Result<arco_relay_client::Service> {
        use arco_relay_client::Service;
        if message.len() > 64 * 1024 || self.active_requests.len() > MAX_REQUESTS {
            return Ok(Service::Defer);
        }
        let request = arco_relay_client::packet::parse_request(message)?;
        if let Some(trace) = self.trace {
            trace.request("during_write", &request);
        }
        if !self.client.valid(self.state) {
            anyhow::bail!("revoked");
        }
        if self.refuses(&request.method) {
            return Ok(Service::Defer);
        }
        match request.method.as_str() {
            "threads.respond" | "threads.interrupt" => {
                self.spawn(request, None);
                Ok(Service::Consumed)
            }
            "threads.relayActions" if self.active_requests.len() < MAX_REQUESTS => {
                self.spawn(request, None);
                Ok(Service::Consumed)
            }
            "app.presence" | "app.ping" if can_reply && message.len() <= 10 => {
                if let Some(trace) = self.trace {
                    trace.request("dispatch", &request);
                }
                let response =
                    rpc::dispatch(self.state, self.client, &mut self.connection, request).await;
                let frame = DesktopFrame::reply(response);
                let label = self.trace.map(|_| relay_trace::label(&frame));
                let packet = relay::encoding::frame(frame, None).map_err(anyhow::Error::msg)?;
                if let (Some(trace), Some(label)) = (self.trace, label) {
                    trace.writing(label, packet.data.len());
                }
                Ok(Service::Reply(packet.data, packet.lease))
            }
            _ => Ok(Service::Defer),
        }
    }
}
impl SocketSession<'_> {
    async fn request(&mut self, request: RpcRequest) {
        let method = request.method.as_str();
        let self_revoke = method == "remote.revokeDevice"
            && request.params["deviceId"] == self.client.device_key();
        let thread_id = request.params["threadId"].as_str();
        if matches!(method, "threads.open" | "threads.close")
            && let Some(id) = thread_id
        {
            self.supersede(id);
        }
        if self_revoke
            || matches!(
                method,
                "threads.close" | "threads.closeSideChat" | "app.presence"
            )
        {
            if let Some(trace) = self.trace {
                trace.request("dispatch", &request);
            }
            let response =
                rpc::dispatch(self.state, self.client, &mut self.connection, request).await;
            self.revoked = self_revoke && response.error.is_none();
            self.outgoing.push_back(DesktopFrame::reply(response));
        } else if self.active_requests.len()
            >= MAX_REQUESTS
                + usize::from(matches!(
                    method,
                    "threads.interrupt" | "threads.respond" | "threads.controlSideChat"
                ))
        {
            self.outgoing.push_back(DesktopFrame::busy(
                request.id,
                "Too many concurrent requests",
            ));
        } else {
            if method == "threads.rollback"
                && let Some(id) = thread_id
            {
                self.supersede(id);
            }
            let opened = if matches!(method, "threads.open" | "threads.rollback") {
                thread_id.map(Arc::from)
            } else {
                None
            };
            self.spawn(request, opened);
        }
    }

    fn spawn(&mut self, mut request: RpcRequest, opened: Option<Arc<str>>) {
        let relay = matches!(self.client.as_ref(), auth::Client::Relay(_));
        let permit = if relay {
            let Ok(permit) = self.state.auth.relay.work.clone().try_acquire_owned() else {
                self.outgoing
                    .push_back(DesktopFrame::busy(request.id, "Relay is busy"));
                return;
            };
            Some(permit)
        } else {
            None
        };
        let read_only = request.method == "threads.open";
        let request_id = request.id;
        let tool_summaries = self.connection.tool_summaries;
        let subscription = opened.clone();
        let state = self.state.clone();
        let client = self.client.clone();
        let search_cancel = (request.method == "search.threads"
            && request.params["interactive"] == true)
            .then(|| self.interactive_search.replace());
        let side_chat = matches!(
            request.method.as_str(),
            "threads.sideChat" | "threads.controlSideChat"
        )
        .then(|| {
            self.connection
                .prepare_side_chat(&request.method, std::mem::take(&mut request.params))
        });
        let trace = self.trace;
        let tasks = if relay
            && matches!(
                request.method.as_str(),
                "threads.respond" | "threads.interrupt" | "threads.relayActions"
            ) {
            &mut self.controls
        } else {
            &mut self.requests
        };
        let task = tasks.spawn(async move {
            let _permit = permit;
            if !client.valid(&state) {
                return (
                    request.id,
                    DesktopFrame::busy(request.id, "Disconnected"),
                    rpc::Connection::default(),
                    None,
                );
            }
            let mut request_connection = rpc::Connection::default();
            request_connection.hello = true;
            request_connection.tool_summaries = tool_summaries;
            request_connection.search_cancel = search_cancel;
            if let Some(trace) = trace {
                trace.request("dispatch", &request);
            }
            let reply = if let Some(question) = side_chat {
                let answer = rpc::answer_side_chat(&state.core, request.id, question);
                let response = if let auth::Client::Relay(principal) = client.as_ref() {
                    relay::encoding::scoped(principal.budget.clone(), request.id, false, answer)
                        .await
                } else {
                    answer.await
                };
                DesktopReply::Json(JsonReply(response))
            } else {
                dispatch_reply(&state, &client, &mut request_connection, request).await
            };
            (
                reply.id(),
                DesktopFrame::Reply(reply),
                request_connection,
                opened,
            )
        });
        self.active_requests.insert(task.id());
        if let Some(id) = subscription {
            self.pending_opens.insert(
                id,
                PendingOpen {
                    request_id,
                    read: read_only.then_some(task),
                },
            );
        }
    }

    fn complete(
        &mut self,
        result: std::result::Result<(tokio::task::Id, CompletedRequest), tokio::task::JoinError>,
    ) {
        let (task_id, (response_id, message, request_connection, opened)) = match result {
            Ok(result) => result,
            Err(error) => {
                self.active_requests.remove(&error.id());
                self.cancelled_reads.remove(&error.id());
                return;
            }
        };
        self.active_requests.remove(&task_id);
        if self.cancelled_reads.remove(&task_id) {
            return;
        }
        self.outgoing.push_back(message);
        if let Some(id) = opened {
            let Entry::Occupied(pending) = self.pending_opens.entry(id) else {
                return;
            };
            if pending.get().request_id != response_id {
                return;
            }
            pending.remove();
        }
        self.merge(request_connection);
    }

    fn merge(&mut self, completed: rpc::Connection) {
        match self.connection.merge(completed) {
            Some(events) => {
                for event in events {
                    if let Some(event) = self.connection.event(event) {
                        self.outgoing.push_back(DesktopFrame::Event(event));
                    }
                }
            }
            None => self.outgoing.push_back(DesktopFrame::resync()),
        }
    }

    fn event(&mut self, event: Event) -> bool {
        if !self.client.valid(self.state) {
            return false;
        }
        let frame = match event.map(|event| self.connection.event(event)) {
            Ok(None) => return true,
            Ok(Some(event)) if matches!(&*event, ServerEvent::RemoteUpdated { .. }) => {
                DesktopFrame::Event(Arc::new(ServerEvent::RemoteUpdated {
                    status: auth::status(self.state, Some(self.client)),
                }))
            }
            Ok(Some(event)) => {
                if let ServerEvent::ThreadsRemoved { thread_ids } = &*event {
                    // Retire the view before replying to a read that could subscribe it again.
                    self.outgoing.push_back(DesktopFrame::Event(event.clone()));
                    for id in thread_ids {
                        self.supersede(id);
                    }
                    return true;
                }
                DesktopFrame::Event(event)
            }
            Err(broadcast::error::RecvError::Lagged(_)) if self.connection.hello => {
                DesktopFrame::resync()
            }
            Err(broadcast::error::RecvError::Lagged(_)) => return true,
            Err(broadcast::error::RecvError::Closed) => return false,
        };
        self.outgoing.push_back(frame);
        true
    }

    async fn close_revoked(&mut self, socket: &mut Socket) {
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            for message in self.outgoing.drain(..) {
                socket.send(message).await?;
            }
            socket.close().await
        })
        .await;
    }
}
