use super::*;

use std::borrow::Cow;
use std::time::Duration;

pub(super) type PendingRequests = std::collections::HashMap<u64, (Command, Option<Instant>)>;

#[tokio::test]
async fn side_turns_survive_other_deadlines_and_close_individually() {
    let (tx, updates) = mail::channel();
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let (_, incoming) = queue::unbounded_channel();
    let (outgoing, _requests) = queue::unbounded_channel();
    let mut client = Client::new(Socket::Channel { incoming, outgoing }, &mailbox);
    let mut pending = PendingRequests::new();
    let side = |id| json!({"threadId":"parent","chatId":id});
    for id in [1, 2] {
        client
            .send_command(Command::Rpc(id, "threads.sideChat", side(id)), &mut pending)
            .await
            .unwrap();
    }
    assert!(pending.values().all(|(_, deadline)| deadline.is_none()));
    assert!(deadline_for("threads.sideQuestion").is_none());
    assert!(deadline_for("threads.list").is_some());
    pending.insert(
        99,
        (
            Command::Rpc(99, "threads.list", json!({})),
            Some(Instant::now()),
        ),
    );
    client.expire_requests(&mut pending).await;
    assert!(matches!(updates.try_recv(), Ok(Update::Rejected(99, ..))));
    client
        .send_command(
            Command::Rpc(3, "threads.closeSideChat", side(1)),
            &mut pending,
        )
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    let id = *pending.keys().next().unwrap();
    let packet = WireReply::parse(
        json!({"id":id,"result":{"answer":"late"}})
            .to_string()
            .into(),
    )
    .unwrap();
    client.route_packet(packet, &mut pending).await.unwrap();
    assert!(
        matches!(updates.try_recv(), Ok(Update::Reply(2, answer)) if answer["answer"] == "late")
    );
    assert!(pending.is_empty());
}

/// A conversation that opens in one half of a split window leaves the other half alone.
#[cfg(test)]
#[test]
fn an_open_drops_only_the_older_opens_of_its_pane() {
    let pane = |pane: u64, count: u64| pane << 40 | count;
    let mut pending = PendingRequests::new();
    let waiting = [
        Command::Open(pane(0, 4), "a".into()),
        Command::Earlier(pane(0, 3), "a".into(), 9, 9),
        Command::Open(pane(1, 7), "b".into()),
        Command::Open(pane(2, 1), "c".into()),
        Command::Rpc(1, "threads.list", json!({})),
    ];
    for (id, command) in (1..).zip(waiting) {
        pending.insert(id, (command, None));
    }
    Command::Open(pane(1, 8), "d".into()).supersede(&mut pending);
    let mut left: Vec<u64> = pending.keys().copied().collect();
    left.sort_unstable();
    assert_eq!(left, [1, 2, 4, 5]);
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn malformed_download_reply_rejects_the_original_ui_request() {
    let (tx, updates) = mail::channel();
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    let (_, incoming) = queue::unbounded_channel();
    let (outgoing, _) = queue::unbounded_channel();
    let mut client = Client::new(Socket::Channel { incoming, outgoing }, &mailbox);
    let mut pending = PendingRequests::from([(
        7,
        (
            Command::Rpc(55, "workspace.downloadFile", json!({})),
            Some(Instant::now()),
        ),
    )]);
    client
        .route_packet(Received::Reply(Reply::Binary(7, vec![])), &mut pending)
        .await
        .unwrap();
    assert!(pending.is_empty());
    assert!(
        matches!(updates.try_recv(),Ok(Update::Rejected(55,code,_)) if code=="invalid_response")
    );
}

#[cfg(test)]
#[test]
fn a_remote_picture_is_read_no_larger_than_the_viewer_shows_it() {
    let edge = |params: Value, remote| {
        let read = Command::Rpc(1, "workspace.readFile", params);
        read.request(1, remote).params["edge"].clone()
    };
    assert_eq!(edge(json!({"path":"a.png"}), true), 4096);
    assert_eq!(edge(json!({"path":"a.png","edge":192}), true), 192);
    assert!(edge(json!({"path":"a.png"}), false).is_null());
}

#[derive(serde::Serialize)]
struct Request<'a> {
    id: u64,
    method: &'a str,
    params: Cow<'a, Value>,
}

impl Socket {
    fn encode_request(&self, request: &Request<'_>) -> Result<Message> {
        #[cfg(windows)]
        if matches!(self, Self::Relay(_)) {
            return Ok(Message::Binary(
                packet::request(request.id, request.method, &request.params)?.into(),
            ));
        }
        Ok(Message::Text(serde_json::to_string(request)?.into()))
    }
}

impl Command {
    /// `remote` when the host is another computer. A page from there leaves out the images that
    /// messages embed, and each is read once it is shown, no larger than the viewer shows it.
    fn request(&self, id: u64, remote: bool) -> Request<'_> {
        use Cow::{Borrowed, Owned};
        let open_limit = if remote {
            REMOTE_OPEN_PAGE_LIMIT
        } else {
            OPEN_PAGE_LIMIT
        };
        let (method, mut params) = match self {
            Self::Catalog(params) | Self::More(params) => ("threads.list", Borrowed(params)),
            Self::Open(_, thread) => (
                "threads.open",
                Owned(json!({
                   "threadId":thread,"limit":open_limit,"deferTerminalOutput":true
                })),
            ),
            Self::Earlier(_, thread, before, seq) => (
                "threads.items",
                Owned(json!({
                   "threadId":thread,"before":before,"limit":EARLIER_PAGE_LIMIT,
                   "snapshotSeq":seq,"deferTerminalOutput":true
                })),
            ),
            Self::Rpc(_, "threads.open", params) => {
                let mut page = params.clone();
                page["limit"] = json!(open_limit);
                ("threads.open", Owned(page))
            }
            Self::Rpc(_, method, params) => (*method, Borrowed(params)),
            Self::Submission(_, method, params) => (*method, Borrowed(params.as_ref())),
            Self::Subscriptions(_) => unreachable!("subscriptions bypass RPC admission"),
        };
        // A read of one whole item defers nothing.
        if remote
            && matches!(method, "threads.open" | "threads.items")
            && params["deferTerminalOutput"] == true
        {
            params.to_mut()["deferImages"] = json!(true);
        }
        // The host scales a picture alone. A text file has no such size.
        if remote && method == "workspace.readFile" && params["edge"].is_null() {
            params.to_mut()["edge"] = json!(4096);
        }
        Request { id, method, params }
    }

    /// Whether a paired computer's second circuit can serve this.
    fn reads_content(&self) -> bool {
        match self {
            Self::Earlier(..) => true,
            Self::Rpc(_, method, _) => arco_proto::rpc::reads_content(method),
            _ => false,
        }
    }

    fn supersede(&self, pending: &mut PendingRequests) -> bool {
        match self {
            Self::Open(generation, _) => {
                // Each pane of a split window opens conversations of its own.
                let pane = crate::split::pane_of(*generation);
                pending.retain(|_, (waiting, _)| match waiting {
                    Self::Open(old, _) | Self::Earlier(old, ..) => {
                        *old >= *generation || crate::split::pane_of(*old) != pane
                    }
                    _ => true,
                });
                false
            }
            Self::Rpc(_, "threads.closeSideChat", close) => {
                pending.retain(|_, (waiting, _)| match waiting {
                    Self::Rpc(_, "threads.sideChat", ask) => {
                        ask["chatId"] != close["chatId"] || ask["threadId"] != close["threadId"]
                    }
                    _ => true,
                });
                true
            }
            _ => false,
        }
    }
}

/// `show_failure` translates these by prefix.
pub(crate) const STALE_REQUEST: &str =
    "This request is no longer waiting for an answer. Check the conversation for its state";
pub(crate) const STALE_TURN: &str = "This turn has already ended";

fn deadline_for(method: &str) -> Option<Instant> {
    let timeout = match method {
        "conversations.submit" | "conversations.preview" => 86400,
        "voice.install" => 900,
        // A side turn can keep working without sending intermediate replies.
        "threads.sideQuestion" | "threads.sideChat" => return None,
        "agents.authenticate" | "workspace.createWorktree" | "workspace.applyTurnChanges" => 310,
        // Downloads, and a user who signs in on a page, take their time.
        "harnesses.changeCodex" | "agents.mcpSignInEnd" => 900,
        "agents.checkMcp" => 310,
        "agents.mcpAccount" | "agents.mcpSignIn" | "agents.mcpSignOut" => 90,
        "voice.transcribe" => 150,
        "voice.cleanup" => 45,
        _ => 30,
    };
    Some(Instant::now() + Duration::from_secs(timeout))
}

impl Client<'_> {
    pub(super) async fn close_unwanted(&mut self, thread: &str) -> Result<()> {
        if self.desired.contains(thread) {
            return Ok(());
        }
        if let Some(relay) = self.relay.as_mut() {
            relay.forget(thread);
        }
        self.next += 1;
        let msg = self.socket.encode_request(&Request {
            id: self.next,
            method: "threads.close",
            params: Cow::Owned(json!({"threadId":thread})),
        })?;
        self.socket.send(msg).await
    }

    pub(super) async fn subscriptions(&mut self, ids: Vec<String>) -> Result<()> {
        // A hot switch usually changes just the order. Check both directions:
        // the main window and the child pane can refer to the same thread.
        if self.desired.len() == ids.len() && self.desired.iter().all(|id| ids.contains(id)) {
            return Ok(());
        }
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

    pub(super) async fn receive(&mut self) -> Result<Received> {
        let frame = self
            .socket
            .next()
            .await
            .context("Core connection closed")??;
        match frame {
            #[cfg(windows)]
            Incoming::Packet(kind, id, body) => Ok(match kind {
                packet::Kind::Event | packet::Kind::Delta => {
                    // A newer host can have events that this window does not know.
                    packet::event(kind, id, &body)
                        .map_or(Received::Other, |event| Received::Event(Arc::new(event)))
                }
                packet::Kind::Reply | packet::Kind::Catalog => {
                    Received::Reply(Reply::Binary(id, body))
                }
                packet::Kind::Asset => {
                    Received::Reply(Reply::Asset(id, packet::Asset::parse(body)?))
                }
                packet::Kind::Error => Received::Reply(Reply::Json(WireReply {
                    id: Some(id),
                    error: Some(packet::decode(&body)?),
                    text: "".into(),
                    result: None,
                })),
            }),
            Incoming::Desktop(DesktopFrame::Reply(reply)) => {
                Ok(Received::Reply(Reply::Desktop(reply)))
            }
            Incoming::Desktop(DesktopFrame::Event(event)) => Ok(Received::Event(event)),
            Incoming::Message(Message::Text(text)) => WireReply::parse(text),
            Incoming::Message(Message::Close(_)) => bail!("Core connection closed"),
            Incoming::Message(_) => Ok(Received::Other),
        }
    }

    pub(super) async fn deliver(&self, frame: Received) -> Option<Reply> {
        match frame {
            Received::Reply(reply) => Some(reply),
            Received::Event(event) => {
                self.mailbox.post(Update::Event(event)).await;
                None
            }
            Received::Other => None,
        }
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Reply> {
        self.next += 1;
        let id = self.next;
        let msg = self.socket.encode_request(&Request {
            id,
            method,
            params: Cow::Owned(params),
        })?;
        self.socket.send(msg).await?;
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

    pub(super) async fn serve(
        &mut self,
        commands: &mut queue::UnboundedReceiver<Command>,
    ) -> Result<()> {
        let mut pending = PendingRequests::new();
        let mut returned = self.returned.take();
        loop {
            let next = pending
                .values()
                .filter_map(|(_, at)| *at)
                .chain(
                    self.relay
                        .iter()
                        .flat_map(|relay| relay.ahead.values().map(|(_, at)| *at)),
                )
                .min();
            let result = tokio::select! {
               packet = self.receive() => match packet {
                   Ok(frame) => self.route_packet(frame, &mut pending).await,
                   Err(error) => Err(error),
               },
               command = commands.recv() => match command {
                   Some(command) => self.send_command(command, &mut pending).await,
                   None => return Ok(()),
               },
               Some(command) = async { returned.as_mut().unwrap().recv().await }, if returned.is_some() => {
                   self.send_here(command, &mut pending).await
               },
               _ = async { tokio::time::sleep_until(next.unwrap().into()).await }, if next.is_some() => {
                   self.expire_requests(&mut pending).await;
                   Ok(())
               }
            };
            if let Err(error) = result {
                let reason = format!("{error:#}");
                for (_, (command, _)) in pending.drain() {
                    self.reject(command, "delivery_unknown", &reason).await;
                }
                while let Some(Ok(command)) = returned.as_mut().map(|returned| returned.try_recv())
                {
                    self.reject(command, "delivery_unknown", &reason).await;
                }
                return Err(error);
            }
        }
    }

    pub(super) async fn route_packet(
        &mut self,
        packet: Received,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        if let (Some(relay), Received::Event(event)) = (self.relay.as_mut(), &packet)
            && let Some(thread) = relay.changed(event)
        {
            self.read_ahead(thread).await?;
        }
        let Some(reply) = self.deliver(packet).await else {
            return Ok(());
        };
        let id = reply.id();
        if let (Some(relay), Some(id)) = (self.relay.as_mut(), id) {
            relay.received_control(id, &reply);
        }
        if let (Some(relay), Some(id)) = (self.relay.as_mut(), id)
            && relay.ahead.contains_key(&id)
        {
            let actions = reply
                .error()
                .is_none()
                .then(|| reply.result::<arco_proto::rpc::RelayActions>().ok())
                .flatten();
            if let Some(thread) = relay.read(id, actions) {
                self.read_ahead(thread).await?;
            }
            return Ok(());
        }
        let Some((command, _)) = id.and_then(|id| pending.remove(&id)) else {
            if let Some(thread) = reply.opened_thread() {
                self.close_unwanted(&thread).await?;
            }
            return Ok(());
        };
        if let (Some(relay), Some(id)) = (self.relay.as_mut(), id) {
            if relay.reads.remove(&id) {
                return self.send_guarded(command, reply, pending).await;
            }
            if relay.optimistic.remove(&id)
                && let Some(error) = reply.error()
                && relay_guards::refused(&error)
                && let Command::Rpc(_, _, params) = &command
            {
                // The known values went stale and the host acted on nothing. Read them once.
                let thread = params["threadId"].clone();
                return self.read_guard(thread, command, pending).await;
            }
            if let Some(thread) = open_target(&command)
                && let Some(actions) = reply.relay_actions()
            {
                relay.opened(thread, actions);
            }
        }
        if let Some(thread) = open_target(&command)
            && let Err(error) = self.close_unwanted(thread).await
        {
            self.reject(command, "delivery_unknown", &format!("{error:#}"))
                .await;
            return Err(error);
        }
        if let Some(error) = reply.error() {
            self.reject(command, &error.code, &error.message).await;
        } else {
            let generation = match &command {
                Command::Open(g, _) | Command::Earlier(g, ..) => Some(*g),
                _ => None,
            };
            let rpc = match &command {
                Command::Rpc(id, method, _) | Command::Submission(id, method, _) => {
                    Some((*id, *method))
                }
                _ => None,
            };
            if let Err(error) = self.reply(command, reply).await {
                let message = format!("{error:#}");
                self.mailbox
                    .post(match (generation, rpc) {
                        (Some(g), _) => Update::ThreadFailed(g, "invalid_response".into(), message),
                        (_, Some((id, method))) => {
                            // A malformed reply does not establish whether a write was applied.
                            let code = match method {
                                "workspace.downloadFile"
                                | "workspace.readAsset"
                                | "threads.list" => "invalid_response",
                                _ => "delivery_unknown",
                            };
                            Update::Rejected(id, code.into(), message)
                        }
                        _ => Update::Failed(message),
                    })
                    .await;
            }
        }
        Ok(())
    }

    pub(super) async fn send_command(
        &mut self,
        command: Command,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        if let Command::Subscriptions(ids) = command {
            return self.subscriptions(ids).await;
        }
        let command = match &self.content {
            Some(content) if command.reads_content() => match content.send(command) {
                Ok(()) => return Ok(()),
                Err(queue::error::SendError(command)) => command,
            },
            _ => command,
        };
        self.send_here(command, pending).await
    }

    /// Sends on this circuit whatever the second one could serve.
    async fn send_here(&mut self, command: Command, pending: &mut PendingRequests) -> Result<()> {
        let closing_side = command.supersede(pending);
        // Match the core's single extra slot for Stop and approval replies.
        let control = matches!(
            command,
            Command::Rpc(_, "threads.interrupt" | "threads.respond", _)
        );
        if !closing_side && pending.len() >= 32 + usize::from(control) {
            if let Command::Rpc(id, "threads.sideChat", params) = &command
                && params["requireExisting"] == false
            {
                self.mailbox.post(Update::SideChatOpenDeferred(*id)).await;
            } else {
                self.reject(command, "busy", "Too many pending requests")
                    .await;
            }
            return Ok(());
        }
        if let (Some(relay), Command::Rpc(request, method, params)) =
            (self.relay.as_mut(), &command)
            && (matches!(*method, "threads.respond" | "threads.interrupt")
                || (*method == "threads.steerQueued" && params["stopAndSend"] == true))
        {
            let method: &'static str = method;
            let thread = params["threadId"].clone();
            let Some(guarded) = relay.known(method, params) else {
                return self.read_guard(thread, command, pending).await;
            };
            // Read ahead when the approval or turn appeared, so the action leaves at once.
            self.next += 1;
            let id = self.next;
            relay.optimistic.insert(id);
            let message = self.socket.encode_request(&Request {
                id,
                method,
                params: Cow::Borrowed(&guarded),
            })?;
            // A retry must keep the occurrence the user acted on.
            let command = Command::Rpc(*request, method, guarded);
            pending.insert(id, (command, deadline_for(method)));
            return self.socket.send(message).await;
        }
        let mut command = command;
        if let (Some(relay), Command::Rpc(_, "remote.revokeDevice", params)) =
            (&self.relay, &mut command)
            && params["deviceId"].is_null()
        {
            // A paired computer's view revokes the device its circuit authenticated as.
            params["deviceId"] = json!(relay.device);
        }
        self.next += 1;
        let id = self.next;
        let request = command.request(id, self.remote_history || self.relay.is_some());
        let method = request.method;
        crate::startup_trace::step(format_args!("send {method} id={id}"));
        let message = self.socket.encode_request(&request)?;
        if method == "app.presence"
            && let Some(relay) = self.relay.as_mut()
        {
            relay.sent_control(id);
        }
        if !closing_side {
            let deadline = deadline_for(method);
            pending.insert(id, (command, deadline));
        }
        self.socket.send(message).await
    }

    /// Reads a thread's guard values ahead of any action, after an approval arrived or a turn
    /// started or ended. Its reply only updates the known values.
    async fn read_ahead(&mut self, thread: String) -> Result<()> {
        let Some(relay) = self.relay.as_mut() else {
            return Ok(());
        };
        let Some(id) = relay.read_ahead(thread.clone(), self.next + 1) else {
            return Ok(());
        };
        self.next = id;
        relay.sent_control(id);
        let message = self.socket.encode_request(&Request {
            id,
            method: "threads.relayActions",
            params: Cow::Owned(json!({ "threadId": thread })),
        })?;
        self.socket.send(message).await
    }

    /// A relay host takes an answer or a Stop only with the session incarnation, and the action
    /// or turn it currently waits on, so an answer meant for a replaced session never reaches the
    /// new one. Without known values, read them right before sending. The command stays pending
    /// meanwhile, so its timeout, a disconnect or the reply table's limit fail it as they would
    /// fail the action.
    async fn read_guard(
        &mut self,
        thread: Value,
        command: Command,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        self.next += 1;
        let id = self.next;
        let message = self.socket.encode_request(&Request {
            id,
            method: "threads.relayActions",
            params: Cow::Owned(json!({ "threadId": thread })),
        })?;
        if let Some(relay) = self.relay.as_mut() {
            relay.sent_control(id);
            relay.reads.insert(id);
        }
        pending.insert(id, (command, deadline_for("threads.relayActions")));
        self.socket.send(message).await
    }

    async fn send_guarded(
        &mut self,
        command: Command,
        reply: Reply,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        if let Some(error) = reply.error() {
            self.reject(command, &error.code, &error.message).await;
            return Ok(());
        }
        let Command::Rpc(request, method, params) = command else {
            unreachable!("only approvals and Stop read relay guards");
        };
        let guarded = reply
            .result::<arco_proto::rpc::RelayActions>()
            .ok()
            .and_then(|actions| {
                let guarded = relay_guards::guard(method, &params, &actions);
                // Refresh a refused cached occurrence, never cache a one-shot lookup.
                if params.get("incarnation").is_some()
                    && let (Some(relay), Some(thread)) =
                        (self.relay.as_mut(), params["threadId"].as_str())
                {
                    relay.opened(thread, actions);
                }
                guarded
            });
        let Some(guarded) = guarded else {
            let message = if matches!(method, "threads.interrupt" | "threads.steerQueued") {
                STALE_TURN
            } else {
                STALE_REQUEST
            };
            let command = Command::Rpc(request, method, params);
            self.reject(command, "stale_view", message).await;
            return Ok(());
        };
        self.next += 1;
        let id = self.next;
        let message = self.socket.encode_request(&Request {
            id,
            method,
            params: Cow::Owned(guarded),
        })?;
        let command = Command::Rpc(request, method, params);
        pending.insert(id, (command, deadline_for(method)));
        self.socket.send(message).await
    }

    pub(super) async fn expire_requests(&mut self, pending: &mut PendingRequests) {
        let now = Instant::now();
        let expired: Vec<_> = pending
            .iter()
            .filter(|(_, (_, deadline))| deadline.is_some_and(|at| at <= now))
            .map(|(&id, _)| id)
            .collect();
        if let Some(relay) = self.relay.as_mut() {
            relay.expire(now);
        }
        for id in expired {
            if let Some(relay) = self.relay.as_mut() {
                relay.reads.remove(&id);
                relay.optimistic.remove(&id);
            }
            if let Some((command, _)) = pending.remove(&id) {
                self.reject(
                    command,
                    "delivery_unknown",
                    "Request timed out; check the original result before retrying",
                )
                .await;
            }
        }
    }

    pub(super) async fn reject(&self, command: Command, code: &str, message: &str) {
        reject(self.mailbox, command, code, message).await;
    }

    pub(super) async fn reply(&self, command: Command, reply: Reply) -> Result<()> {
        crate::startup_trace::step(format_args!("reply {:?}", reply.id()));
        let update = match command {
            Command::Catalog(_) | Command::More(_) => {
                let reset = matches!(command, Command::Catalog(_));
                let result: ThreadsListResult = reply.result()?;
                Update::More(result.threads, result.next_cursor, reset)
            }
            Command::Open(g, _) => Update::Opened(
                g,
                Box::new(crate::history_load::Opening::new(
                    *reply.snapshot()?,
                    Some(&self.mailbox.waker),
                )),
            ),
            Command::Earlier(g, ..) => Update::Earlier(g, reply.page()?),
            #[cfg(windows)]
            Command::Rpc(id, "threads.list", _) if matches!(reply, Reply::Binary(..)) => {
                Update::Reply(
                    id,
                    serde_json::to_value(reply.result::<ThreadsListResult>()?)?,
                )
            }
            #[cfg(windows)]
            Command::Rpc(id, "workspace.readAsset", _) => match reply {
                Reply::Asset(_, asset) => Update::Asset(id, asset),
                other => Update::Reply(id, other.result()?),
            },
            Command::Rpc(id, ..) | Command::Submission(id, ..) => match reply {
                Reply::Desktop(DesktopReply::Opened(_, open)) => {
                    Update::History(id, HistoryReply::Opened(open))
                }
                Reply::Desktop(DesktopReply::Items(_, page)) => {
                    Update::History(id, HistoryReply::Items(page))
                }
                other => Update::Reply(id, other.result()?),
            },
            Command::Subscriptions(_) => return Ok(()),
        };
        self.mailbox.post(update).await;
        Ok(())
    }
}
