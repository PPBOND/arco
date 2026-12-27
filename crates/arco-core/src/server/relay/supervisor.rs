use super::super::{DesktopFrame, Message, Socket, connection::authenticated, rpc};
use super::*;
use anyhow::{Context, Result, bail, ensure};
use arco_relay_channel::{Auth, Handshake};
use arco_relay_client::{Connection, Link};
use arco_relay_wire::{Control, Purpose, encode};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout, timeout_at},
};
#[cfg(test)]
mod tests;

pub(in crate::server) async fn supervise(state: Arc<HttpState>) {
    let relay = &state.auth.relay;
    let mut restart = relay.restart.subscribe();
    let mut stopping = state.stopping.clone();
    let mut failures = 0u32;
    loop {
        restart.borrow_and_update();
        let current = relay
            .active
            .lock()
            .unwrap()
            .as_ref()
            .map(|a| (a.profile.clone(), a.generation.clone()));
        let Some((profile, generation)) = current else {
            tokio::select! {_=restart.changed()=>continue,_=stopping.changed()=>return}
        };
        tokio::select! {
            _=restart.changed()=>{failures=0;continue}
            _=stopping.changed()=>return,
            _=registered(&state,&profile,&generation)=>(),
        }
        {
            let mut guard = relay.active.lock().unwrap();
            let Some(active) = guard
                .as_mut()
                .filter(|a| Arc::ptr_eq(&a.generation, &generation))
            else {
                continue;
            };
            if active.online {
                failures = 0;
            }
            active.online = false;
            active.registration_ms = None;
            active.generation = Arc::new(());
            active.pending = None;
            active.claimed = None;
            active.invitation = None;
        }
        state.auth.changes.send_replace(());
        publish(&state);
        let mut entropy = [0; 2];
        let _ = getrandom::fill(&mut entropy);
        let max = (500u64 << failures.min(6)).min(30_000);
        failures = failures.saturating_add(1);
        tokio::select! {
            _=sleep(Duration::from_millis(250+u64::from(u16::from_be_bytes(entropy))%max))=>(),
            _=restart.changed()=>failures=0,
            _=stopping.changed()=>return,
        }
    }
}

/// Open circuits at once. A device can hold two: its main one and one for content.
const CIRCUITS: usize = 8;
/// Circuits that are still being accepted or authenticated.
const HANDSHAKES: usize = 4;

async fn registered(state: &Arc<HttpState>, profile: &Profile, generation: &Arc<()>) -> Result<()> {
    let (mut control, elapsed) =
        Link::register_timed(&profile.target, &profile.slot, &profile.secret).await?;
    {
        let mut guard = state.auth.relay.active.lock().unwrap();
        let active = current(&mut guard, generation)?;
        active.online = true;
        active.registration_ms = Some(elapsed.as_millis().clamp(1, u32::MAX as u128) as u32);
    }
    publish(state);
    let circuits = Arc::new(Semaphore::new(CIRCUITS));
    let handshakes = Arc::new(Semaphore::new(HANDSHAKES));
    let mut tasks = JoinSet::new();
    loop {
        let incoming = tokio::select! {
            Some(_) = tasks.join_next() => continue,
            incoming = control.control() => incoming?,
        };
        let Control::Incoming {
            id,
            ticket,
            purpose,
        } = incoming
        else {
            bail!("invalid relay control")
        };
        if tasks.len() >= CIRCUITS + HANDSHAKES {
            continue;
        }
        let Ok(handshake) = handshakes.clone().try_acquire_owned() else {
            continue;
        };
        let circuits = circuits.clone();
        let target = profile.target.clone();
        let generation = generation.clone();
        let state = state.clone();
        tasks.spawn(async move {
            let link = Link::accept(&target, id, ticket, purpose).await?;
            let (mut link, mut channel, peer, claim) = timeout(
                Duration::from_secs(5),
                authenticate(&state, link, &id, &generation, purpose),
            )
            .await??;
            drop(handshake);
            if let Some(claim) = claim {
                let decision = approve(&state, &generation, claim, &mut link).await;
                let auth = match decision {
                    Ok(device_id) => Auth::Paired(Auth::device_bytes(&device_id)?),
                    Err(_) => Auth::Error {},
                };
                return link.write(channel.auth(&auth)?).await;
            }
            let _permit = circuits.try_acquire_owned()?;
            let Some(id) = lookup(&state, &generation, &peer) else {
                return link.write(channel.auth(&Auth::Error {})?).await;
            };
            let budget = state.auth.relay.memory.device(&id);
            let client = auth::Client::Relay(Principal {
                generation,
                id: id.clone(),
                peer,
                budget: budget.clone(),
            });
            ensure!(client.valid(&state), "revoked");
            link.write(channel.auth(&Auth::Accepted(Auth::device_bytes(&id)?))?)
                .await?;
            let mut rpc = Connection::new(link, channel, id);
            rpc.budget = Some(budget);
            let mut socket = Socket::Relay(Box::new(rpc));
            let connection =
                timeout(Duration::from_secs(4), hello(&mut socket, &state, &client)).await??;
            authenticated(socket, state, connection, client).await;
            Ok::<_, anyhow::Error>(())
        });
    }
}
fn current<'a>(guard: &'a mut Option<Active>, generation: &Arc<()>) -> Result<&'a mut Active> {
    guard
        .as_mut()
        .filter(|a| Arc::ptr_eq(&a.generation, generation))
        .context("session expired")
}
fn lookup(state: &HttpState, generation: &Arc<()>, peer: &str) -> Option<String> {
    let mut guard = state.auth.relay.active.lock().unwrap();
    let a = current(&mut guard, generation).ok()?;
    a.profile
        .grants
        .iter()
        .find(|g| g.peer == peer)
        .map(|g| g.device.id.clone())
}
type Approval = (String, Instant, oneshot::Receiver<String>);
type Claim = Option<Approval>;
async fn authenticate(
    state: &HttpState,
    mut link: Link,
    id: &[u8; 16],
    generation: &Arc<()>,
    purpose: Purpose,
) -> Result<(Link, arco_relay_channel::Channel, String, Claim)> {
    let first = link.binary().await?;
    ensure!(first.len() <= 1024, "oversize");
    let (mut h, msg, claim) = {
        let mut guard = state.auth.relay.active.lock().unwrap();
        let a = current(&mut guard, generation)?;
        let (inv, msg, claim) = if purpose == Purpose::Pair {
            let (inv, expires) = a.invitation.as_ref().context("expired")?;
            ensure!(
                first.len() > 16
                    && encode(&first[..16]) == inv.invite_id
                    && *expires > Instant::now(),
                "expired"
            );
            (
                Some(inv),
                &first[16..],
                Some((inv.invite_id.clone(), *expires)),
            )
        } else {
            (None, &first[..], None)
        };
        let (h, msg) = Handshake::responder(&a.profile.target, &a.profile.key, id, inv, msg)?;
        (h, msg, claim)
    };
    h.read(msg)?;
    let peer = h.peer()?;
    if let Some((invite_id, expires)) = &claim {
        let mut guard = state.auth.relay.active.lock().unwrap();
        let a = current(&mut guard, generation)?;
        ensure!(
            a.invitation
                .as_ref()
                .is_some_and(|(i, _)| i.invite_id == *invite_id)
                && *expires > Instant::now(),
            "claimed"
        );
        a.invitation = None;
        a.claimed = Some(invite_id.clone());
    }
    link.write(h.write(None)?).await?;
    let fingerprint = h.fingerprint();
    let mut channel = h.split()?;
    ensure!(
        matches!(channel.verify(&link.binary().await?)?, Auth::Confirm {}),
        "confirmation required"
    );
    if let Some((invitation_id, expiry)) = claim {
        let deadline = expiry.min(Instant::now() + Duration::from_secs(60));
        let request = RelayPairing {
            invitation_id: invitation_id.clone(),
            fingerprint,
            expires_at: now()
                + deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as i64,
        };
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = state.auth.relay.active.lock().unwrap();
            let a = current(&mut guard, generation)?;
            ensure!(
                a.claimed.as_ref() == Some(&invitation_id)
                    && a.pending.is_none()
                    && deadline > Instant::now(),
                "invitation replaced"
            );
            a.claimed = None;
            a.pending = Some(Pending {
                request,
                peer: peer.clone(),
                deadline,
                result: tx,
            });
        }
        publish(state);
        return Ok((link, channel, peer, Some((invitation_id, deadline, rx))));
    }
    Ok((link, channel, peer, None))
}

async fn approve(
    state: &HttpState,
    generation: &Arc<()>,
    claim: Approval,
    link: &mut Link,
) -> Result<String> {
    let (id, deadline, rx) = claim;
    let decision = tokio::select! {
        _=link.binary()=>None,
        result=timeout_at(deadline,rx)=>result.ok().and_then(|r|r.ok()),
    };
    {
        let mut guard = state.auth.relay.active.lock().unwrap();
        let a = current(&mut guard, generation)?;
        if a.pending
            .as_ref()
            .is_some_and(|p| p.request.invitation_id == id)
        {
            a.pending = None
        }
    }
    publish(state);
    decision.context("pairing declined")
}
pub(super) async fn hello(
    socket: &mut Socket,
    state: &Arc<HttpState>,
    client: &auth::Client,
) -> Result<rpc::Connection> {
    let Some(Ok(Message::Binary(bytes))) = socket.recv().await else {
        bail!("hello required")
    };
    let request = arco_relay_client::packet::parse_request(&bytes)?;
    ensure!(
        client.valid(state)
            && request.method == "app.hello"
            && request.params.get("session").is_none(),
        "invalid hello"
    );
    let mut connection = rpc::Connection::default();
    let response = rpc::dispatch(state, client, &mut connection, request).await;
    client.record_connection(state, &mut connection).await;
    socket
        .send(DesktopFrame::reply(response))
        .await
        .map_err(|_| anyhow::anyhow!("closed"))?;
    ensure!(connection.hello, "hello failed");
    Ok(connection)
}
