use super::*;

use std::borrow::Cow;
use std::time::Duration;

type PendingRequests = std::collections::HashMap<u64, (Command, Instant)>;

#[derive(serde::Serialize)]
struct Request<'a> {
    id: u64,
    method: &'static str,
    params: Cow<'a, Value>,
}

impl Command {
    fn request(&self, id: u64) -> Request<'_> {
        use Cow::{Borrowed, Owned};
        let (method, params) = match self {
            Self::Catalog(params) | Self::More(params) => ("threads.list", Borrowed(params)),
            Self::Open(_, thread) => (
                "threads.open",
                Owned(json!({
                   "threadId":thread,"limit":OPEN_PAGE_LIMIT,"deferTerminalOutput":true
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
                page["limit"] = json!(OPEN_PAGE_LIMIT);
                ("threads.open", Owned(page))
            }
            Self::Rpc(_, method, params) => (*method, Borrowed(params)),
            Self::Subscriptions(_) => unreachable!("subscriptions bypass RPC admission"),
        };
        Request { id, method, params }
    }

    fn supersede(&self, pending: &mut PendingRequests) -> bool {
        match self {
            Self::Open(generation, _) => {
                pending.retain(|_, (waiting, _)| match waiting {
                    Self::Open(old, _) | Self::Earlier(old, ..) => *old >= *generation,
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

fn timeout_for(method: &str) -> Duration {
    let timeout = match method {
        "conversations.submit" | "conversations.preview" => 86400,
        "voice.install" => 900,
        "threads.sideQuestion" => 780,
        "threads.sideChat" => 200,
        "agents.authenticate" | "workspace.createWorktree" => 310,
        "voice.transcribe" => 150,
        "voice.cleanup" => 45,
        _ => 30,
    };
    Duration::from_secs(timeout)
}

impl Client<'_> {
    pub(super) async fn close_unwanted(&mut self, thread: &str) -> Result<()> {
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

    pub(super) async fn serve(
        &mut self,
        commands: &mut queue::UnboundedReceiver<Command>,
    ) -> Result<()> {
        let mut pending = PendingRequests::new();
        let mut deadlines = tokio::time::interval(Duration::from_secs(1));
        loop {
            let result = tokio::select! {
               packet = self.receive() => match packet {
                   Ok(frame) => self.route_packet(frame, &mut pending).await,
                   Err(error) => Err(error),
               },
               command = commands.recv() => match command {
                   Some(command) => self.send_command(command, &mut pending).await,
                   None => return Ok(()),
               },
               _ = deadlines.tick() => {
                   self.expire_requests(&mut pending).await;
                   Ok(())
               }
            };
            if let Err(error) = result {
                let reason = format!("{error:#}");
                for (_, (command, _)) in pending.drain() {
                    self.reject(command, "delivery_unknown", &reason).await;
                }
                return Err(error);
            }
        }
    }

    async fn route_packet(
        &mut self,
        packet: Received,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        let Some(reply) = self.deliver(packet).await else {
            return Ok(());
        };
        let Some((command, _)) = reply.id().and_then(|id| pending.remove(&id)) else {
            if let Some(thread) = reply.opened_thread() {
                self.close_unwanted(&thread).await?;
            }
            return Ok(());
        };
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
            if let Err(error) = self.reply(command, reply).await {
                let message = format!("{error:#}");
                self.mailbox
                    .post(match generation {
                        Some(g) => Update::ThreadFailed(g, "invalid_response".into(), message),
                        None => Update::Failed(message),
                    })
                    .await;
            }
        }
        Ok(())
    }

    async fn send_command(
        &mut self,
        command: Command,
        pending: &mut PendingRequests,
    ) -> Result<()> {
        if let Command::Subscriptions(ids) = command {
            return self.subscriptions(ids).await;
        }
        let closing_side = command.supersede(pending);
        if !closing_side && pending.len() >= 32 {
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
        self.next += 1;
        let id = self.next;
        let request = command.request(id);
        let method = request.method;
        crate::startup_trace::step(format_args!("send {method} id={id}"));
        let message = serde_json::to_string(&request)?;
        if !closing_side {
            pending.insert(id, (command, Instant::now() + timeout_for(method)));
        }
        self.socket.send(Message::Text(message.into())).await
    }

    async fn expire_requests(&self, pending: &mut PendingRequests) {
        let now = Instant::now();
        let expired: Vec<_> = pending
            .iter()
            .filter(|(_, (_, deadline))| *deadline <= now)
            .map(|(&id, _)| id)
            .collect();
        for id in expired {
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
            Command::Rpc(id, ..) => Update::Reply(id, reply.result()?),
            Command::Subscriptions(_) => return Ok(()),
        };
        self.mailbox.post(update).await;
        Ok(())
    }
}
