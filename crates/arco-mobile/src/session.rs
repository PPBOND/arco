use crate::{
    vault::{Attempt, Card, ids, valid_id},
    view::{queued, row},
    *,
};
use arco_proto::{rpc::*, *};
use arco_relay_client::{Connection, Invitation, connect, pair};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::mpsc,
    time::{Duration, Instant, timeout},
};
use uuid::Uuid;

mod chat;
#[cfg(test)]
mod tests;

struct Session {
    others: (usize, usize),
    vault: Box<dyn Vault>,
    card: Option<Card>,
    offer: Option<Invitation>,
    socket: Option<Connection>,
    tx: mpsc::Sender<Batch>,
    view: View,
    next_id: u64,
    cursor: Option<String>,
    before: u64,
    snapshot_seq: u64,
    incarnation: String,
    requests: HashMap<String, String>,
    mid_turn: Vec<String>,
    thread_agent: String,
    thread_accepts_input: bool,
    observed_worker_steer: bool,
    dirty: bool,
    resync: bool,
    observed: u64,
    delta: Option<(Instant, Batch)>,
}

fn session(vault: Box<dyn Vault>, tx: mpsc::Sender<Batch>) -> Session {
    Session {
        others: (0, 0),
        vault,
        card: None,
        offer: None,
        socket: None,
        tx,
        view: View::default(),
        next_id: 0,
        cursor: None,
        before: 0,
        snapshot_seq: 0,
        incarnation: String::new(),
        requests: HashMap::new(),
        mid_turn: vec![],
        thread_agent: String::new(),
        thread_accepts_input: false,
        observed_worker_steer: false,
        dirty: false,
        resync: false,
        observed: 0,
        delta: None,
    }
}

pub async fn run(
    vault: Box<dyn Vault>,
    mut commands: mpsc::Receiver<(u64, Operation)>,
    tx: mpsc::Sender<Batch>,
) {
    let mut s = session(vault, tx);
    s.view.failure = s.catalog().err();
    let mut retry = None;
    let mut failures = 0u32;
    let mut completed = false;
    loop {
        if s.publish(completed).await.is_err() {
            break;
        }
        completed = false;
        let result = loop {
            let flush = s.delta.as_ref().map(|(time, _)| *time);
            let event = tokio::select! {
                cmd=commands.recv()=>{
                    let Some((generation,op))=cmd else{return};
                    completed=true;
                    if s.flush().await.is_err(){return}
                    if generation!=s.view.generation{break Err(Failure::StaleView)}
                    retry=None;
                    failures=0;
                    break s.execute(op).await
                }
                _=async{tokio::time::sleep_until(flush.unwrap()).await},if flush.is_some()=>{
                    if s.flush().await.is_err(){return}
                    continue
                }
                _=tokio::time::sleep(Duration::from_millis(50)),if s.socket.is_some()&&(s.dirty||s.resync)=>{
                    break s.sync().await
                }
                result=async{s.socket.as_mut().unwrap().recv_packet().await},if s.socket.is_some()=>result,
                _=async{tokio::time::sleep_until(retry.unwrap()).await},if retry.is_some()=>{
                    retry=None;
                    break s.resume().await
                }
            };
            let Ok((kind, seq, body)) = event else {
                break Err(Failure::TransportClosed);
            };
            if let Err(e) = s
                .event(packet::event(kind, seq, &body).map_err(|_| Failure::TransportClosed))
                .await
            {
                break Err(e);
            }
            if s.dirty || s.resync {
                break s.sync().await;
            }
        };
        if let Err(error) = result {
            s.view.failure = Some(error);
            if matches!(
                error,
                Failure::TransportClosed
                    | Failure::RevokeUnconfirmed
                    | Failure::UnsupportedVersion
                    | Failure::UntrustedKey
                    | Failure::HostUnavailable
                    | Failure::Locked
            ) || s.socket.is_some() && !s.view.online
            {
                s.socket = None;
                s.view.online = false;
                s.view.approvals.clear();
                s.view.turn.clear();
                s.view.steer = false;
                s.view.generation += 1;
                if matches!(error, Failure::TransportClosed | Failure::HostUnavailable)
                    && s.card.as_ref().is_some_and(|c| c.device.is_some())
                {
                    let base = 500u64 << failures.min(5);
                    failures = failures.saturating_add(1);
                    retry = Some(
                        Instant::now()
                            + Duration::from_millis(base + Uuid::new_v4().as_u128() as u64 % base),
                    );
                    if s.card.as_ref().is_some_and(|c| !c.journal.is_empty()) {
                        s.view.failure = Some(Failure::DeliveryUnknown)
                    }
                }
            }
        } else {
            failures = 0
        }
    }
}

impl Session {
    async fn flush(&mut self) -> Result<()> {
        if let Some((_, batch)) = self.delta.take() {
            self.tx
                .send(batch)
                .await
                .map_err(|_| Failure::TransportClosed)?;
        }
        Ok(())
    }

    async fn publish(&mut self, completed: bool) -> Result<()> {
        self.delta = None;
        if let Some(card) = &self.card {
            self.view.attempts = card
                .journal
                .iter()
                .map(|a| {
                    Entry::new(
                        &a.id,
                        &a.method,
                        a.params["threadId"].as_str().unwrap_or_default(),
                    )
                })
                .collect()
        }
        let v = &self.view;
        self.tx
            .send(Batch {
                generation: v.generation,
                first_seq: v.seq,
                last_seq: v.seq,
                snapshot: Some(v.clone()),
                item: String::new(),
                delta: String::new(),
                completed,
            })
            .await
            .map_err(|_| Failure::TransportClosed)?;
        self.view.failure = None;
        self.view.confirmed = None;
        self.view.revoked = false;
        Ok(())
    }

    fn catalog(&mut self) -> Result<()> {
        self.socket = None;
        self.card = None;
        self.offer = None;
        self.dirty = false;
        self.resync = false;
        self.observed = 0;
        self.view = View {
            generation: self.view.generation + 1,
            ..View::default()
        };
        self.others = (0, 0);
        for id in ids(&*self.vault)? {
            self.view.hosts.push(match Card::load(&*self.vault, &id) {
                Ok(c) => {
                    self.others.0 += c.journal.len();
                    self.others.1 += c.bytes();
                    Entry::new(
                        id,
                        &c.name,
                        if c.device.is_none() {
                            format!("Pending · {}", c.target.origin)
                        } else {
                            format!("{} · {}", c.target.origin, c.seen)
                        },
                    )
                }
                Err(_) => Entry::new(id, "Locked", "Forget and pair again"),
            })
        }
        Ok(())
    }

    fn pairing_card(&mut self, offer: &Invitation) -> Result<Card> {
        let card = Card::new(offer)?;
        let existing = ids(&*self.vault)?;
        for id in &existing {
            if let Ok(mut c) = Card::load(&*self.vault, id)
                && c.target.host_key == card.target.host_key
                && c.target.origin == card.target.origin
            {
                if c.device.is_none() {
                    // Keep the identity recoverable even when an accepted pairing lost its reply.
                    c.target = offer.target();
                    return Ok(c);
                }
                self.catalog()?;
                return Err(Failure::DuplicateHost);
            }
        }
        if existing.len() >= 128 {
            return Err(Failure::Busy);
        }
        Ok(card)
    }

    async fn enroll(&mut self) -> Result<()> {
        let offer = self.offer.take().ok_or(Failure::InvalidOffer)?;
        let card = self.pairing_card(&offer)?;
        card.save(&*self.vault)?;
        self.view.card = card.id.clone();
        self.view.host = card.name.clone();
        let pending = pair(offer, &card.key)
            .await
            .map_err(|_| Failure::HostUnavailable)?;
        self.view.fingerprint = pending.fingerprint().into();
        self.publish(false).await?;
        let result = pending.finish().await;
        self.view.fingerprint.clear();
        let mut card = card;
        if let Ok(id) = result {
            card.device = Some(id);
            card.save(&*self.vault)?;
        }
        self.card = Some(card);
        self.resume().await
    }

    fn reset_connection(&mut self) {
        self.observed = 0;
        self.snapshot_seq = 0;
        self.delta = None;
        self.dirty = false;
        self.resync = false;
        self.requests.clear();
        self.incarnation.clear();
        self.view.turn.clear();
        self.view.steer = false;
        self.view.approvals.clear();
        self.view.seq = 0;
        self.view.generation += 1;
    }

    async fn resume(&mut self) -> Result<()> {
        self.reset_connection();
        self.view.online = false;
        self.socket = None;
        let card = self.card.as_ref().ok_or(Failure::Locked)?;
        self.view.host = card.name.clone();
        self.view.card = card.id.clone();
        self.view.origin = card.target.origin.clone();
        let connection = connect(&card.target, &card.key, card.device.as_deref())
            .await
            .map_err(|e| {
                if e.is::<arco_relay_client::Untrusted>() {
                    Failure::UntrustedKey
                } else {
                    Failure::HostUnavailable
                }
            })?;
        let device = connection.device_id().to_owned();
        self.socket = Some(connection);
        let hello: Value = self
            .rpc(
                "app.hello",
                json!({"protocolVersion":PROTOCOL_VERSION,"clientName":"Arco Native","devicePlatform":std::env::consts::OS,
                    "deflate":true,"toolSummaries":true}),
            )
            .await?;
        if hello["remoteClient"] != true
            || hello["protocolVersion"] != PROTOCOL_VERSION
            || hello["relayActionsV1"] != true
        {
            return Err(Failure::UnsupportedVersion);
        }
        let card = self.card.as_mut().unwrap();
        card.device = Some(device);
        card.seen = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        card.save(&*self.vault)?;
        self.rpc::<Value>("app.presence", json!({"visible":true}))
            .await?;
        self.resync = true;
        self.sync().await?;
        self.view.online = true;
        Ok(())
    }

    async fn sync(&mut self) -> Result<()> {
        if !self.resync {
            return self.refresh().await;
        }
        self.resync = false;
        self.view.preview.clear();
        self.view.image.clear();
        self.view.turn.clear();
        self.view.steer = false;
        self.view.approvals.clear();
        self.projects().await?;
        if self.view.projects.iter().any(|p| p.id == self.view.project) {
            self.threads(None).await?;
            if !self.view.thread.is_empty() {
                self.refresh().await?
            }
        } else {
            self.reset_thread();
            self.view.project.clear();
            self.view.threads.clear();
        }
        Ok(())
    }

    async fn rpc<T: DeserializeOwned>(&mut self, method: &str, params: Value) -> Result<T> {
        self.next_id += 1;
        let id = self.next_id;
        let wire = packet::request(id, method, &params).map_err(|_| Failure::TooLarge)?;
        let connection = self.socket.as_mut().ok_or(Failure::TransportClosed)?;
        connection
            .send_bytes(&wire)
            .await
            .map_err(|_| Failure::TransportClosed)?;
        timeout(Duration::from_secs(125), async {
            loop {
                let (kind, number, body) = connection
                    .recv_packet()
                    .await
                    .map_err(|_| Failure::TransportClosed)?;
                if matches!(kind, packet::Kind::Event | packet::Kind::Delta) {
                    match packet::event(kind, number, &body)
                        .map_err(|_| Failure::TransportClosed)?
                    {
                        ServerEvent::AppResync {} => self.resync = true,
                        ServerEvent::Thread { thread_id, seq, .. }
                            if thread_id == self.view.thread =>
                        {
                            self.observed = self.observed.max(seq);
                            self.dirty = true;
                        }
                        _ => {}
                    }
                    continue;
                }
                if number != id {
                    return Err(Failure::TransportClosed);
                }
                if kind == packet::Kind::Error {
                    let error: Value =
                        packet::decode(&body).map_err(|_| Failure::TransportClosed)?;
                    return Err(match error["code"].as_str() {
                        // Older hosts may report Busy or internal after accepting a send.
                        Some("bad_request" | "unauthorized") => Failure::PermissionDenied,
                        _ if matches!(method, "threads.start" | "threads.send") => {
                            Failure::DeliveryUnknown
                        }
                        Some("busy") => Failure::Busy,
                        Some("delivery_unknown") => Failure::DeliveryUnknown,
                        Some("history_changed" | "not_found" | "stale_view") => Failure::StaleView,
                        Some("response_too_large") => Failure::TooLarge,
                        _ => Failure::PermissionDenied,
                    });
                }
                if kind != packet::Kind::Reply
                    && !(kind == packet::Kind::Catalog && method == "threads.list")
                {
                    return Err(Failure::TransportClosed);
                }
                return packet::decode(&body).map_err(|_| Failure::UnsupportedVersion);
            }
        })
        .await
        .map_err(|_| Failure::TransportClosed)?
    }

    async fn projects(&mut self) -> Result<()> {
        let projects: ProjectsResult = self.rpc("projects.list", json!({})).await?;
        self.view.projects = projects
            .projects
            .into_iter()
            .filter(|p| p.exists && !p.hidden)
            .map(|p| Entry::new(p.path, p.name, p.thread_count.to_string()))
            .collect();
        let agents: AgentsResult = self.rpc("agents.list", json!({})).await?;
        self.mid_turn = agents
            .agents
            .iter()
            .filter(|a| a.capabilities.mid_turn_input)
            .map(|a| a.id.clone())
            .collect();
        self.view.agents = agents
            .agents
            .into_iter()
            .filter(|a| a.installed)
            .map(|a| Entry::new(a.id, a.name, ""))
            .collect();
        Ok(())
    }

    async fn threads(&mut self, cursor: Option<String>) -> Result<()> {
        let page: ThreadsListResult = self
            .rpc(
                "threads.list",
                json!({"projectPath":self.view.project,"limit":40,"cursor":cursor}),
            )
            .await?;
        if cursor.is_none() {
            self.view.threads.clear()
        }
        self.cursor = page.next_cursor;
        self.view.more_threads = self.cursor.is_some();
        self.view.threads.extend(
            page.threads
                .into_iter()
                .map(|t| Entry::new(t.id, t.title, format!("{} · {:?}", t.agent_id, t.status))),
        );
        Ok(())
    }

    async fn preview(&mut self, path: String, diff: bool) -> Result<()> {
        if self.view.project.is_empty()
            || path.is_empty()
            || path.starts_with(['/', '\\'])
            || path.contains(':')
            || path.split(['/', '\\']).any(|s| s == "..")
        {
            return Err(Failure::PermissionDenied);
        }
        // The host scales a picture to what a phone shows.
        let params = json!({"cwd":self.view.project,"path":path,"edge":2048});
        self.view.preview.clear();
        self.view.image.clear();
        if diff {
            let r: GitDiffResult = self.rpc("workspace.gitDiff", params).await?;
            self.view.preview = r.diff.unwrap_or_else(|| "No text diff".into());
            if r.truncated {
                self.view.preview.push_str("\n[Truncated]")
            }
        } else {
            let r: WorkspaceFileResult = self.rpc("workspace.readFile", params).await?;
            match r.content {
                FilePreviewContent::Text {
                    text, truncated, ..
                } => {
                    self.view.preview = text;
                    if truncated {
                        self.view.preview.push_str("\n[Truncated]")
                    }
                }
                FilePreviewContent::Image { base64, .. } if base64.len() <= 5592408 => {
                    self.view.image = STANDARD.decode(base64).map_err(|_| Failure::TooLarge)?
                }
                FilePreviewContent::Unsupported { reason } => self.view.preview = reason,
                _ => return Err(Failure::TooLarge),
            }
        }
        Ok(())
    }
}
