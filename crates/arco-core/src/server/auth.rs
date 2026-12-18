use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{OnceLock, RwLock},
    time::{Duration, Instant},
};

use arco_agent_api::{AgentError, Result};
use arco_proto::rpc::{
    AuthSession, ErrorCode, Pairing, RemoteDevice, RemoteSetParams, RemoteStatus, ServerEvent,
    TailscaleStatus,
};
use axum::{
    Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, uri::Authority},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::{
    HttpState, RequestHost,
    lan::LanServer,
    tailscale::{Serve, Tailscale},
};
use crate::{
    bad_request,
    home::{Device, Home, device_token_hash, equal, secret},
    not_found, now,
};

mod device;
pub(super) use device::DeviceInfo;

const PAIR_TTL: i64 = 10 * 60 * 1000;
const PAIR_WINDOW: Duration = Duration::from_secs(60);
const PAIR_GLOBAL_LIMIT: usize = 60;
const PAIR_PEER_LIMIT: usize = 10;
const RESUME_ATTEMPTS: usize = 6;
const RESUME_RETRY: Duration = Duration::from_secs(10);

pub(super) struct Auth {
    pub(super) relay: super::relay::Relay,
    tailscale: OnceLock<Tailscale>,
    serve: AsyncMutex<Option<Serve>>,
    lan: AsyncMutex<Option<LanServer>>,
    /// Serializes remote access changes with remembering them, so a resume at launch cannot undo
    /// what the user did in the meantime.
    transition: AsyncMutex<()>,
    remote: RwLock<Remote>,
    pub(super) changes: watch::Sender<()>,
}

struct Remote {
    tailscale: TailscaleStatus,
    external: Option<ExternalOrigin>,
    lan: Option<Authority>,
    resume_error: Option<String>,
    pairing: Option<Pairing>,
    attempts: VecDeque<(Instant, IpAddr)>,
    peer_attempts: HashMap<IpAddr, usize>,
}

struct ExternalOrigin {
    url: String,
    authority: Authority,
}

impl ExternalOrigin {
    fn parse(input: &str) -> Result<Self> {
        let error =
            || bad_request("Enter an HTTPS origin with no credentials, path, query, or fragment");
        let input = input.trim();
        let uri: axum::http::Uri = input.parse().map_err(|_| error())?;
        if uri.scheme_str() != Some("https")
            || uri
                .authority()
                .is_none_or(|host| host.as_str().contains('@'))
            || uri.path() != "/"
            || uri.query().is_some()
            || input.contains(['#', '\\'])
        {
            return Err(error());
        }
        let url = reqwest::Url::parse(input).map_err(|_| error())?;
        let loopback = match url.host_str() {
            Some(host) if host.trim_end_matches('.').eq_ignore_ascii_case("localhost") => true,
            Some(host) => host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|address| {
                    address.to_canonical().is_loopback() || address.is_unspecified()
                }),
            None => true,
        };
        if loopback {
            return Err(bad_request(
                "The remote HTTPS origin must use a non-loopback hostname or address",
            ));
        }
        let url = url.origin().ascii_serialization();
        let authority = url
            .trim_start_matches("https://")
            .parse()
            .map_err(|_| error())?;
        Ok(Self { url, authority })
    }
}

impl Remote {
    fn enabled(&self) -> bool {
        self.external.is_some() || self.tailscale.serve_url.is_some() || self.lan.is_some()
    }

    fn lan_url(&self) -> Option<String> {
        self.lan
            .as_ref()
            .map(|authority| format!("http://{authority}"))
    }

    /// Whether requests for host are served, on the LAN listener when lan is set and through the
    /// loopback listener otherwise.
    fn allows(&self, host: &Authority, lan: bool) -> bool {
        if lan {
            return self.lan.as_ref() == Some(host);
        }
        self.external
            .as_ref()
            .is_some_and(|origin| &origin.authority == host)
            || self.tailscale.serve_url.as_deref().is_some_and(|url| {
                url.trim_start_matches("https://")
                    .eq_ignore_ascii_case(host.as_str())
            })
    }
}

#[derive(Clone)]
pub(super) enum Client {
    Relay(super::relay::Principal),
    Local {
        token_hash: String,
    },
    Remote {
        id: String,
        token_hash: String,
        authority: Authority,
        lan: bool,
    },
}

impl Client {
    pub(super) fn device_key(&self) -> &str {
        match self {
            Self::Local { .. } => "local",
            Self::Relay(principal) => &principal.id,
            Self::Remote { id, .. } => id,
        }
    }

    pub(super) fn remote(&self) -> bool {
        matches!(self, Self::Remote { .. } | Self::Relay(_))
    }

    pub(super) fn valid(&self, state: &HttpState) -> bool {
        match self {
            Self::Relay(principal) => state.auth.relay.valid(principal),
            Self::Local { token_hash } => state.core.home.check_local_session_hash(token_hash),
            Self::Remote {
                id,
                token_hash,
                authority,
                lan,
            } => {
                state.auth.remote.read().unwrap().allows(authority, *lan)
                    && state.core.home.read_state(|state| {
                        state.devices.get(id).is_some_and(|device| {
                            device.lan == *lan && equal(&device.token_hash, token_hash)
                        })
                    })
            }
        }
    }

    pub(super) async fn invalidated(&self, state: &HttpState, mut changes: watch::Receiver<()>) {
        while self.valid(state) && changes.changed().await.is_ok() {}
    }

    /// A host reading status as soon as hello succeeds must see the new details.
    pub(super) async fn record_connection(
        &self,
        state: &std::sync::Arc<HttpState>,
        connection: &mut super::rpc::Connection,
    ) {
        if !connection.hello || !self.remote() {
            return;
        }
        let device = std::mem::take(&mut connection.device);
        let state = state.clone();
        let client = self.clone();
        let _ =
            tokio::task::spawn_blocking(move || client.persist_connection(&state, device)).await;
    }

    fn persist_connection(&self, state: &HttpState, info: DeviceInfo) {
        if let Self::Relay(principal) = self {
            state.auth.relay.record_connection(state, principal, info);
            return;
        }
        let Self::Remote {
            id,
            token_hash,
            authority,
            lan,
        } = self
        else {
            return;
        };
        let remote = state.auth.remote.read().unwrap();
        if !remote.allows(authority, *lan) {
            return;
        }
        let timestamp = now();
        let updated = state.core.home.change_state(|home| {
            let Some(device) = home.devices.get_mut(id).filter(|device| {
                equal(&device.token_hash, token_hash)
                    && device
                        .details
                        .last_seen_at
                        .is_none_or(|previous| previous < timestamp)
            }) else {
                return false;
            };
            info.apply(&mut device.details);
            device.details.last_seen_at = Some(timestamp);
            true
        });
        drop(remote);
        match updated {
            Ok(true) => state.core.publish(ServerEvent::RemoteUpdated {
                status: status(state, None),
            }),
            Ok(false) => {}
            Err(error) => state
                .core
                .home
                .log(&format!("Could not record remote connection: {error}")),
        }
    }

    pub(super) fn desktop(&self) -> Result<()> {
        if self.remote() {
            return Err(AgentError::new(
                ErrorCode::Unauthorized,
                "Local authentication required",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub(super) struct LocalRequest {
    token: String,
}

pub(super) async fn local(
    State(state): State<std::sync::Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    headers: HeaderMap,
    Json(request): Json<LocalRequest>,
) -> Response {
    if !matches!(host, RequestHost::Local)
        || headers.contains_key("forwarded")
        || headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-forwarded-host")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !state.core.home.check_token(&request.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match state.core.home.new_local_session() {
        Ok(token) => session_response(token, false),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PairRequest {
    code: String,
    device_name: String,
    proposed_session: Option<String>,
}

fn parse_proposed_session(value: &str) -> Result<(&str, &str)> {
    let hex = |part: &str, len| {
        part.len() == len
            && part
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    value
        .split_once('.')
        .filter(|(id, token)| hex(id, 32) && hex(token, 64))
        .ok_or_else(|| bad_request("Invalid proposed pairing session"))
}

pub(super) async fn pair(
    State(state): State<std::sync::Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<PairRequest>,
) -> Response {
    let (authority, peer, lan) = match host {
        RequestHost::Remote(authority) => {
            let forwarded = headers
                .get_all("x-forwarded-for")
                .iter()
                .next_back()
                .and_then(|header| header.to_str().ok())
                .and_then(|value| value.rsplit(',').next())
                .and_then(|value| value.trim().parse().ok());
            (authority, forwarded.unwrap_or(peer.ip()), false)
        }
        RequestHost::Lan(authority) => (authority, peer.ip(), true),
        RequestHost::Local => return StatusCode::FORBIDDEN.into_response(),
    };
    match state
        .auth
        .exchange(&state.core.home, request, peer, &authority, lan)
    {
        Ok(Some(token)) => {
            state.core.publish(ServerEvent::RemoteUpdated {
                status: status(&state, None),
            });
            session_response(token, true)
        }
        Ok(None) => StatusCode::TOO_MANY_REQUESTS.into_response(),
        Err(error) if error.code == ErrorCode::BadRequest => {
            StatusCode::BAD_REQUEST.into_response()
        }
        Err(error) if error.code == ErrorCode::Unauthorized => {
            StatusCode::UNAUTHORIZED.into_response()
        }
        Err(error) => {
            state.core.home.log(&format!("Pairing failed: {error}"));
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub(super) async fn session(
    State(state): State<std::sync::Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    headers: HeaderMap,
) -> Response {
    let Some(client) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .and_then(|(_, token)| state.auth.client(&state, token, &host))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    with_no_store(
        Json(json!({"authenticated": true, "remoteClient": client.remote()})).into_response(),
    )
}

pub(super) fn status(state: &HttpState, client: Option<&Client>) -> RemoteStatus {
    let remote = state.auth.remote.read().unwrap();
    let mut devices: Vec<_> = state.core.home.read_state(|state| {
        state
            .devices
            .values()
            .filter_map(|device| {
                let mut details = device.details.clone();
                details.current =
                    matches!(client, Some(Client::Remote { id, .. }) if *id == details.id);
                (!client.is_some_and(Client::remote) || details.current).then_some(details)
            })
            .collect()
    });
    let (relay_profile_id, relay_pairing, relay_online, relay_registration_ms) =
        state.auth.relay.status(client, &mut devices);
    let saved = client.filter(|c| !c.remote()).and_then(|_| {
        let id = relay_profile_id.clone().or_else(|| {
            state.core.home.read_state(|home| {
                home.saved_relay
                    .clone()
                    .or_else(|| home.remote.as_ref()?.relay_profile_id.clone())
            })
        })?;
        state
            .auth
            .relay
            .saved_origin(state, &id)
            .map(|origin| (id, origin))
    });
    let (relay_saved_id, relay_origin) = saved.unzip();
    devices.sort_by(|left, right| (left.created_at, &left.id).cmp(&(right.created_at, &right.id)));
    RemoteStatus {
        enabled: remote.enabled() || relay_profile_id.is_some() || relay_online,
        relay_profile_id,
        relay_saved_id,
        relay_origin,
        relay_pairing,
        relay_online,
        relay_registration_ms,
        port: state.address.port(),
        tailscale: remote.tailscale.clone(),
        external_url: remote.external.as_ref().map(|origin| origin.url.clone()),
        lan_url: remote.lan_url(),
        resume_error: remote.resume_error.clone(),
        pairing_expires_at: client
            .filter(|client| !client.remote())
            .and(remote.pairing.as_ref())
            .map(|pairing| pairing.expires_at),
        devices,
    }
}

pub(super) fn revoke(state: &HttpState, client: &Client, device_id: &str) -> Result<RemoteStatus> {
    if client.remote() && client.device_key() != device_id {
        return Err(bad_request(
            "A paired device can only revoke its own session",
        ));
    }
    if device_id.starts_with("relay:") {
        state.auth.relay.revoke(state, device_id)?;
    } else if device_id == "local" {
        state.core.home.clear_local_sessions()?;
    } else if state
        .core
        .home
        .change_state(|state| {
            let removed = state.devices.remove(device_id);
            if removed.is_some() {
                state.prefs.remove(device_id);
            }
            removed
        })?
        .is_none()
    {
        return Err(not_found("Unknown device"));
    }
    state.auth.changes.send_replace(());
    let status = status(state, Some(client));
    state.core.publish(ServerEvent::RemoteUpdated {
        status: status.clone(),
    });
    Ok(status)
}

fn session_response(session: String, remote_client: bool) -> Response {
    with_no_store(
        Json(AuthSession {
            session,
            remote_client,
        })
        .into_response(),
    )
}

fn with_no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[path = "auth/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "auth/sessions.rs"]
mod sessions;
