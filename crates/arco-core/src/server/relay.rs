#![forbid(unsafe_code)]
pub(super) mod encoding;
mod store;
mod supervisor;
use super::{HttpState, auth};
use crate::{bad_request, internal, now};
use arco_agent_api::Result;
use arco_proto::rpc::{
    AnswerRelayPairingParams, ConfigureRelayParams, RelayInvitation, RelayPairing, RelayProfile,
    RemoteDevice, ServerEvent,
};
use arco_relay_channel::Invitation;
use arco_relay_wire::random;
use std::sync::{Arc, Mutex};
use store::{Grant, Profile};
pub(super) use supervisor::supervise;
use tokio::{
    sync::{Semaphore, oneshot, watch},
    time::{Duration, Instant},
};

pub(super) struct Relay {
    // Disk writers always acquire this before active. Authorization only needs
    // active and can proceed while a metadata snapshot is being persisted.
    profile_writer: Mutex<()>,
    active: Mutex<Option<Active>>,
    restart: watch::Sender<()>,
    pub work: Arc<Semaphore>,
    pub memory: arco_relay_client::memory::Pool,
    failed_revoke: Mutex<Option<Profile>>,
    saved: Mutex<Option<(String, String)>>,
}
impl Default for Relay {
    fn default() -> Self {
        Self {
            active: Mutex::new(None),
            profile_writer: Mutex::new(()),
            restart: watch::channel(()).0,
            work: Arc::new(Semaphore::new(64)),
            memory: Default::default(),
            failed_revoke: Mutex::new(None),
            saved: Mutex::new(None),
        }
    }
}
struct Active {
    profile: Profile,
    generation: Arc<()>,
    online: bool,
    registration_ms: Option<u32>,
    invitation: Option<(Invitation, Instant)>,
    claimed: Option<String>,
    pending: Option<Pending>,
}
struct Pending {
    request: RelayPairing,
    peer: String,
    deadline: Instant,
    result: oneshot::Sender<String>,
}
#[derive(Clone)]
pub(super) struct Principal {
    generation: Arc<()>,
    pub id: String,
    peer: String,
}
fn publish(state: &HttpState) {
    state.core.publish(ServerEvent::RemoteUpdated {
        status: auth::status(state, None),
    });
}
impl Relay {
    fn unchanged(active: &Option<Active>, params: &ConfigureRelayParams) -> bool {
        active.as_ref().is_some_and(|a| {
            a.profile.id == params.profile_id
                && a.profile.target.origin == params.origin
                && a.profile.slot == params.slot
                && a.profile.secret == params.secret
        })
    }

    pub fn saved_origin(&self, state: &HttpState, id: &str) -> Option<String> {
        let mut saved = self.saved.lock().unwrap();
        if let Some((_, origin)) = saved.as_ref().filter(|(key, _)| key == id) {
            return Some(origin.clone());
        }
        let profile = Profile::load(state.core.home.root(), id).ok()?;
        let origin = profile.target.origin;
        *saved = Some((profile.id, origin.clone()));
        Some(origin)
    }

    /// Probe a fresh route so checking a replacement key cannot displace an active host.
    pub async fn check(&self, params: ConfigureRelayParams) -> Result<RelayProfile> {
        if Self::unchanged(&self.active.lock().unwrap(), &params) {
            return Ok(RelayProfile {
                profile_id: params.profile_id,
            });
        }
        let failed = || bad_request("Check the relay address and access key");
        arco_relay_wire::decode::<16>(&params.slot).map_err(|_| failed())?;
        arco_relay_wire::decode::<32>(&params.secret).map_err(|_| failed())?;
        let target = arco_relay_channel::Target {
            origin: arco_relay_channel::origin(&params.origin).map_err(|_| failed())?,
            route: random::<24>().map_err(internal)?,
            host_key: arco_relay_channel::generate_keypair().map_err(internal)?.1,
        };
        let probe = arco_relay_client::Link::register(&target, params.slot, params.secret)
            .await
            .map_err(|_| failed())?;
        drop(probe);
        Ok(RelayProfile {
            profile_id: params.profile_id,
        })
    }

    pub fn active(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }
    pub fn activate(&self, state: &HttpState, id: Option<&str>) -> Result<()> {
        let _writer = self.profile_writer.lock().unwrap();
        let mut active = self.active.lock().unwrap();
        if id.is_some() {
            self.retry_revoke(state)?;
        }
        let profile = id
            .map(|id| Profile::load(state.core.home.root(), id))
            .transpose()
            .map_err(|_| bad_request("Relay profile is unavailable"))?;
        *active = profile.map(|profile| Active {
            profile,
            generation: Arc::new(()),
            online: false,
            registration_ms: None,
            invitation: None,
            claimed: None,
            pending: None,
        });
        self.restart.send_replace(());
        Ok(())
    }
    pub fn configure(
        &self,
        state: &HttpState,
        params: ConfigureRelayParams,
    ) -> Result<RelayProfile> {
        let _writer = self.profile_writer.lock().unwrap();
        let mut active = self.active.lock().unwrap();
        self.retry_revoke(state)?;
        if Self::unchanged(&active, &params) {
            return Ok(RelayProfile {
                profile_id: params.profile_id,
            });
        }
        if active.as_ref().is_some_and(|a| {
            a.profile.id == params.profile_id && a.profile.target.origin != params.origin
        }) {
            return Err(bad_request("A different relay requires a new profile"));
        }
        let profile = Profile::configure(state.core.home.root(), params).map_err(|_| {
            bad_request(
                "Invalid or unreadable relay profile. Use a new profile for a different origin",
            )
        })?;
        if let Some(a) = active.as_mut().filter(|a| a.profile.id == profile.id) {
            a.profile = profile.clone();
            a.generation = Arc::new(());
            a.online = false;
            a.registration_ms = None;
            a.invitation = None;
            a.claimed = None;
            a.pending = None;
            self.restart.send_replace(());
            state.auth.changes.send_replace(());
            drop(active);
            drop(_writer);
            publish(state);
        }
        Ok(RelayProfile {
            profile_id: profile.id,
        })
    }
    pub fn status(
        &self,
        client: Option<&auth::Client>,
        devices: &mut Vec<RemoteDevice>,
    ) -> (Option<String>, Option<RelayPairing>, bool, Option<u32>) {
        let guard = self.active.lock().unwrap();
        let Some(a) = guard.as_ref() else {
            return (None, None, false, None);
        };
        let local = client.is_some_and(|c| !c.remote());
        for grant in &a.profile.grants {
            let mut d = grant.device.clone();
            d.current = client.is_some_and(|c| c.device_key() == d.id);
            if !client.is_some_and(auth::Client::remote) || d.current {
                devices.push(d)
            }
        }
        let pending = a
            .pending
            .as_ref()
            .filter(|p| local && !p.result.is_closed() && p.deadline > Instant::now())
            .map(|p| p.request.clone());
        (
            local.then(|| a.profile.id.clone()),
            pending,
            a.online,
            a.registration_ms.filter(|_| local && a.online),
        )
    }
    pub(super) fn record_connection(
        &self,
        state: &HttpState,
        p: &Principal,
        info: auth::DeviceInfo,
    ) {
        let _writer = self.profile_writer.lock().unwrap();
        let mut guard = self.active.lock().unwrap();
        let Some(active) = guard
            .as_mut()
            .filter(|a| a.online && Arc::ptr_eq(&a.generation, &p.generation))
        else {
            return;
        };
        let Some(grant) = active
            .profile
            .grants
            .iter_mut()
            .find(|g| g.peer == p.peer && g.device.id == p.id)
        else {
            return;
        };
        let timestamp = now();
        let changed = info.apply(&mut grant.device);
        // Avoid rewriting encrypted credentials for every brief reconnect.
        if !changed
            && grant
                .device
                .last_seen_at
                .is_some_and(|at| timestamp.saturating_sub(at) < 60_000)
        {
            return;
        }
        grant.device.last_seen_at = Some(timestamp);
        // Serialize with revoke. A delayed save must never put an old grant back.
        let snapshot = active.profile.clone();
        drop(guard);
        let saved = snapshot.save(state.core.home.root()).is_ok();
        drop(_writer);
        if !saved {
            state
                .core
                .home
                .log("Could not persist relay device details");
        }
        publish(state);
    }

    pub fn valid(&self, p: &Principal) -> bool {
        self.active.lock().unwrap().as_ref().is_some_and(|a| {
            a.online
                && Arc::ptr_eq(&p.generation, &a.generation)
                && a.profile
                    .grants
                    .iter()
                    .any(|g| g.peer == p.peer && g.device.id == p.id)
        })
    }
    pub fn invite(&self, state: &HttpState, profile: RelayProfile) -> Result<RelayInvitation> {
        let mut guard = self.active.lock().unwrap();
        let a = guard
            .as_mut()
            .filter(|a| a.online && a.profile.id == profile.profile_id)
            .ok_or_else(|| bad_request("Relay is offline"))?;
        let expires_at = now() + 600_000;
        let inv =
            Invitation::create(a.profile.target.clone(), expires_at as u64).map_err(internal)?;
        let url = inv.package().map_err(internal)?;
        a.pending = None;
        a.claimed = None;
        a.invitation = Some((inv, Instant::now() + Duration::from_secs(600)));
        drop(guard);
        publish(state);
        Ok(RelayInvitation { url, expires_at })
    }
    pub fn answer(&self, state: &HttpState, params: AnswerRelayPairingParams) -> Result<()> {
        let _writer = self.profile_writer.lock().unwrap();
        let mut guard = self.active.lock().unwrap();
        let a = guard
            .as_mut()
            .ok_or_else(|| bad_request("Relay inactive"))?;
        if !a.pending.as_ref().is_some_and(|p| {
            p.request.invitation_id == params.invitation_id
                && p.deadline > Instant::now()
                && !p.result.is_closed()
        }) {
            return Err(bad_request("Pairing expired"));
        }
        let pending = a.pending.take().unwrap();
        if params.allow {
            if a.profile.grants.len() >= 256
                || a.profile.grants.iter().any(|g| g.peer == pending.peer)
            {
                return Err(bad_request("Device already paired or limit reached"));
            }
            let id = format!("relay:{}", random::<16>().map_err(internal)?);
            let device = RemoteDevice {
                platform: None,
                model: None,
                id: id.clone(),
                name: format!("Relay {}", &id[6..12]),
                created_at: now(),
                last_seen_at: None,
                current: false,
            };
            let mut profile = a.profile.clone();
            profile.grants.push(Grant {
                peer: pending.peer,
                device,
            });
            profile
                .save(state.core.home.root())
                .map_err(|_| internal("Could not persist relay grant"))?;
            a.profile = profile;
            let _ = pending.result.send(id);
        }
        drop(guard);
        drop(_writer);
        publish(state);
        Ok(())
    }
    pub fn revoke(&self, state: &HttpState, id: &str) -> Result<()> {
        let _writer = self.profile_writer.lock().unwrap();
        let mut guard = self.active.lock().unwrap();
        let a = guard
            .as_mut()
            .ok_or_else(|| bad_request("Relay inactive"))?;
        let index = a
            .profile
            .grants
            .iter()
            .position(|g| g.device.id == id)
            .ok_or_else(|| crate::not_found("Unknown relay device"))?;
        a.profile.grants.remove(index);
        if a.profile.save(state.core.home.root()).is_err() {
            *self.failed_revoke.lock().unwrap() = Some(a.profile.clone());
            *guard = None;
            self.restart.send_replace(());
            state.auth.changes.send_replace(());
            drop(guard);
            drop(_writer);
            let _ = state.core.home.change_state(|home| home.remote = None);
            publish(state);
            return Err(internal(
                "Revocation failed. Relay stopped. Repair storage and re-enable before restarting Arco",
            ));
        }
        Ok(())
    }
    fn retry_revoke(&self, state: &HttpState) -> Result<()> {
        let mut blocked = self.failed_revoke.lock().unwrap();
        if let Some(profile) = blocked.as_ref() {
            profile
                .save(state.core.home.root())
                .map_err(|_| internal("Relay disabled until revocation is saved"))?;
            *blocked = None;
        }
        Ok(())
    }
}
