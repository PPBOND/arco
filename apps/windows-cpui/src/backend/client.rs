use super::*;

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::time::Duration;

pub(super) type PendingRequests = std::collections::HashMap<u64, (Command, Option<Instant>)>;
pub(super) const UNSENT: u64 = 0;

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
    let mut waiting = vec![(1, Command::Reopen(pane(1, 6), "a".into()))];
    Command::Open(pane(1, 8), "d".into()).supersede(&mut pending, &mut waiting);
    assert!(waiting.is_empty());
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
fn child_bookmarks_keep_the_long_page_on_local_and_remote_opens() {
    for remote in [false, true] {
        for limit in [OPEN_PAGE_LIMIT, EARLIER_PAGE_LIMIT] {
            let params = json!({"threadId":"child","limit":limit,"deferTerminalOutput":true});
            let open = Command::Rpc(1, "threads.open", params);
            let request = open.request(2, remote);
            let expected = if remote && limit == OPEN_PAGE_LIMIT {
                REMOTE_OPEN_PAGE_LIMIT
            } else {
                limit
            };
            assert_eq!(request.params["limit"], expected);
            assert_eq!(request.params["deferImages"] == true, remote);
        }
    }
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
    fn encode_request(&self, request: &Request<'_>) -> Result<Outgoing> {
        #[cfg(windows)]
        if matches!(self, Self::Relay(_)) {
            return packet::request(request.id, request.method, &request.params)
                .map(Outgoing::Packet);
        }
        let text = serde_json::to_string(request)?;
        // Match the core and SSH frame limit before any bytes reach the transport.
        anyhow::ensure!(text.len() <= 32 * 1024 * 1024, "RPC request exceeds 32 MiB");
        Ok(Outgoing::Text(text))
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
            Self::Reopen(_, thread) => (
                "threads.open",
                Owned(json!({
                   "threadId":thread,"limit":EARLIER_PAGE_LIMIT,"deferTerminalOutput":true
                })),
            ),
            Self::Earlier(_, thread, before, seq) => (
                "threads.items",
                Owned(json!({
                   "threadId":thread,"before":before,"limit":EARLIER_PAGE_LIMIT,
                   "snapshotSeq":seq,"deferTerminalOutput":true
                })),
            ),
            Self::Rpc(_, method, params) => (*method, Borrowed(params)),
            Self::Submission(_, method, params) => (*method, Borrowed(params.as_ref())),
            Self::Subscriptions(_) => unreachable!("subscriptions bypass RPC admission"),
        };
        // A child reopening at a bookmark asks for the longer page, just like Reopen.
        if method == "threads.open"
            && (params["limit"].is_null() || (remote && params["limit"] == OPEN_PAGE_LIMIT))
        {
            params.to_mut()["limit"] = json!(open_limit);
        }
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

    fn pending_open(&self, pending: &PendingRequests) -> Option<u64> {
        let thread = open_target(self)?;
        pending
            .iter()
            .find_map(|(&id, (command, _))| (open_target(command) == Some(thread)).then_some(id))
    }

    fn subscribes_to_result(&self) -> bool {
        let params = match self {
            Self::Rpc(_, "threads.fork", _) => return true,
            Self::Rpc(_, "threads.start", params) => params,
            Self::Submission(_, "threads.start", params) => params.as_ref(),
            _ => return false,
        };
        params["recoverOnly"] != true && params["parentId"].is_null()
    }

    fn supersede(&self, pending: &mut PendingRequests, waiting: &mut Vec<(u64, Command)>) -> bool {
        match self {
            Self::Open(generation, _) | Self::Reopen(generation, _) => {
                // Each pane of a split window opens conversations of its own.
                let pane = crate::split::pane_of(*generation);
                let keep = |command: &Command| match command {
                    Self::Open(old, _) | Self::Reopen(old, _) | Self::Earlier(old, ..) => {
                        *old >= *generation || crate::split::pane_of(*old) != pane
                    }
                    _ => true,
                };
                pending.retain(|_, (command, _)| keep(command));
                waiting.retain(|(_, command)| keep(command));
                false
            }
            Self::Rpc(_, "threads.closeSideChat", close) => {
                pending.retain(|_, (waiting, _)| match waiting {
                    Self::Rpc(_, "threads.sideChat" | "threads.controlSideChat", ask) => {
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
        // Keep both sets local so the sends can borrow the retired IDs.
        let previous = std::mem::take(&mut self.desired);
        for thread in previous.difference(&desired) {
            self.close_unwanted(thread).await?;
        }
        self.desired = desired;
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
            let mut result = tokio::select! {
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
            while result.is_ok()
                && let Some(index) = self
                    .waiting_opens
                    .iter()
                    .position(|(id, _)| !pending.contains_key(id))
            {
                let (_, command) = self.waiting_opens.remove(index);
                if open_target(&command).is_some_and(|thread| !self.desired.contains(thread)) {
                    let reason = "The conversation was closed";
                    reject(self.mailbox, &command, "not_sent", reason).await;
                } else {
                    result = self.send_here(command, &mut pending).await;
                }
            }
            if let Err(error) = result {
                let reason = format!("{error:#}");
                for (_, (command, _)) in pending.drain() {
                    // A restore lookup can wait for reconnect. A timeout on a live link cannot.
                    let code = match command {
                        Command::Rpc(
                            _,
                            "conversations.bindings" | "conversations.activeMember",
                            _,
                        ) => "lookup_disconnected",
                        _ => "delivery_unknown",
                    };
                    reject(self.mailbox, &command, code, &reason).await;
                }
                for (_, command) in self.waiting_opens.drain(..) {
                    reject(self.mailbox, &command, "not_sent", &reason).await;
                }
                while let Some(Ok(command)) = returned.as_mut().map(|returned| returned.try_recv())
                {
                    reject(self.mailbox, &command, "delivery_unknown", &reason).await;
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
            && let Some(thread) = relay.changed(event, &self.desired)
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
        let Some(Entry::Occupied(entry)) = id.map(|id| pending.entry(id)) else {
            if let Some(thread) = reply.opened_thread() {
                self.close_unwanted(&thread).await?;
            }
            return Ok(());
        };
        // Losing the main circuit cancels a content reply waiting for mailbox space.
        // Keep its request available to Reads::reject until the post completes.
        let command = &entry.get().0;
        if let Some(relay) = self.relay.as_mut() {
            if relay.reads.remove(entry.key()) {
                return self.send_guarded(entry.remove().0, reply, pending).await;
            }
            if relay.optimistic.remove(entry.key())
                && let Some(error) = reply.error()
                && relay_guards::refused(&error)
                && let Command::Rpc(_, _, params) = command
            {
                // The known values went stale and the host acted on nothing. Read them once.
                let thread = params["threadId"].clone();
                return self.read_guard(thread, entry.remove().0, pending).await;
            }
        }
        let opening = open_target(command);
        if let Some(thread) = opening {
            self.close_unwanted(thread).await?;
        }
        if let Some(error) = reply.error() {
            reject(self.mailbox, command, &error.code, &error.message).await;
            entry.remove();
            return Ok(());
        }
        let guards = opening
            .filter(|thread| self.relay.is_some() && self.desired.contains(*thread))
            .and_then(|thread| reply.relay_actions().map(|actions| (thread, actions)));
        let created = match self.reply(command, reply).await {
            Ok(created) => {
                if let (Some(relay), Some((thread, actions))) = (&mut self.relay, guards) {
                    relay.opened(thread, actions);
                }
                created
            }
            Err(error) => {
                // A malformed reply does not establish whether a write was applied.
                let code = match command {
                    Command::Open(..)
                    | Command::Reopen(..)
                    | Command::Rpc(_, "threads.list" | "threads.open", _) => "invalid_response",
                    _ if command.reads_content() => "invalid_response",
                    _ => "delivery_unknown",
                };
                reject(self.mailbox, command, code, &format!("{error:#}")).await;
                None
            }
        };
        entry.remove();
        // A failed unsubscribe cannot undo a start or fork receipt already delivered.
        if let Some(thread) = created {
            self.close_unwanted(&thread).await?;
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
        let closing_side = command.supersede(pending, &mut self.waiting_opens);
        // Match the core's single extra slot for Stop and approval replies.
        let control = matches!(
            command,
            Command::Rpc(
                _,
                "threads.interrupt" | "threads.respond" | "threads.controlSideChat",
                _
            )
        );
        if !closing_side && pending.len() + self.waiting_opens.len() >= 32 + usize::from(control) {
            if let Command::Rpc(id, "threads.sideChat", params) = &command
                && params["requireExisting"] == false
            {
                self.mailbox.post(Update::SideChatOpenDeferred(*id)).await;
            } else {
                self.reject_unsent(pending, command, "busy", "Too many pending requests")
                    .await;
            }
            return Ok(());
        }
        // Preserve each reader's page size and generation. Only opens of this thread wait.
        if let Some(id) = command.pending_open(pending) {
            self.waiting_opens.push((id, command));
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
            });
            // A retry must keep the occurrence the user acted on.
            let command = Command::Rpc(*request, method, guarded);
            return self
                .send_pending(pending, command, deadline_for(method), message)
                .await;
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
        let message = self.socket.encode_request(&request);
        if method == "app.presence"
            && let Some(relay) = self.relay.as_mut()
        {
            relay.sent_control(id);
        }
        if closing_side {
            return self.socket.send(message?).await;
        }
        let deadline = deadline_for(method);
        self.send_pending(pending, command, deadline, message).await
    }

    // Reads::reject must still find a read if the main circuit ends during a local rejection.
    // No wire request uses zero, and only one send can be awaiting mailbox space here.
    async fn reject_unsent(
        &self,
        pending: &mut PendingRequests,
        command: Command,
        code: &str,
        reason: &str,
    ) {
        let entry = pending.entry(UNSENT).insert_entry((command, None));
        reject(self.mailbox, &entry.get().0, code, reason).await;
        entry.remove();
    }

    async fn send_pending(
        &mut self,
        pending: &mut PendingRequests,
        command: Command,
        deadline: Option<Instant>,
        message: Result<Outgoing>,
    ) -> Result<()> {
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                if let Some(relay) = self.relay.as_mut() {
                    relay.reads.remove(&self.next);
                    relay.optimistic.remove(&self.next);
                }
                self.reject_unsent(pending, command, "not_sent", &error.to_string())
                    .await;
                return Ok(());
            }
        };
        // A transport error after this point leaves delivery uncertain.
        pending.insert(self.next, (command, deadline));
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
        });
        if let Some(relay) = self.relay.as_mut() {
            relay.sent_control(id);
            relay.reads.insert(id);
        }
        self.send_pending(
            pending,
            command,
            deadline_for("threads.relayActions"),
            message,
        )
        .await
    }

    async fn send_guarded(
        &mut self,
        command: Command,
        reply: Reply,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        if let Some(error) = reply.error() {
            reject(self.mailbox, &command, &error.code, &error.message).await;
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
                    && self.desired.contains(thread)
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
            reject(self.mailbox, &command, "stale_view", message).await;
            return Ok(());
        };
        self.next += 1;
        let id = self.next;
        let message = self.socket.encode_request(&Request {
            id,
            method,
            params: Cow::Owned(guarded),
        });
        let command = Command::Rpc(request, method, params);
        self.send_pending(pending, command, deadline_for(method), message)
            .await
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
            if let Entry::Occupied(entry) = pending.entry(id) {
                reject(
                    self.mailbox,
                    &entry.get().0,
                    "delivery_unknown",
                    "Request timed out; check the original result before retrying",
                )
                .await;
                entry.remove();
            }
        }
    }

    pub(super) async fn reply(&self, command: &Command, reply: Reply) -> Result<Option<String>> {
        crate::startup_trace::step(format_args!("reply {:?}", reply.id()));
        let update = match *command {
            Command::Catalog(_) | Command::More(_) => {
                let reset = matches!(command, Command::Catalog(_));
                let result: ThreadsListResult = reply.result()?;
                Update::More(result.threads, result.next_cursor, reset)
            }
            Command::Open(g, ref thread) | Command::Reopen(g, ref thread) => {
                let snapshot = reply.snapshot()?;
                anyhow::ensure!(
                    snapshot.thread.id == *thread,
                    "Unexpected conversation in open reply"
                );
                Update::Opened(
                    g,
                    Box::new(crate::history_load::Opening::new(
                        *snapshot,
                        Some(&self.mailbox.waker),
                    )),
                )
            }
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
            Command::Subscriptions(_) => return Ok(None),
        };
        if let Command::Rpc(_, "threads.open", params) = command {
            let opened = match &update {
                Update::History(_, HistoryReply::Opened(open)) => Some(open.thread.id.as_str()),
                Update::Reply(_, value) => value["thread"]["id"].as_str(),
                _ => None,
            };
            anyhow::ensure!(
                opened.is_some() && opened == params["threadId"].as_str(),
                "Unexpected conversation in open reply"
            );
        }
        // The core subscribes a new conversation even if the user has already moved on.
        let created = match &update {
            Update::Reply(_, value) if command.subscribes_to_result() => {
                value["thread"]["id"].as_str().map(str::to_owned)
            }
            _ => None,
        };
        self.mailbox.post(update).await;
        Ok(created)
    }
}
