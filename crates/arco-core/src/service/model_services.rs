//! Model services that the user connects Pi to by an address and a key, such as a gateway of their
//! own. Only clients on this computer may use any of it.
use super::*;
use crate::service_keys::ServiceKeys;
use arco_agent_pi::{addresses, is_built_in};
use reqwest::{StatusCode, Url};
use serde_json::json;
use std::net::{Ipv4Addr, Ipv6Addr};

const MODELS: usize = 1000;
const NAME_CHARS: usize = 200;
const KEY_CHARS: usize = 4096;
const LISTING: usize = 4 * 1024 * 1024;
const AGENT: &str = "pi";

/// What a service says about itself.
#[derive(Debug)]
struct Listing {
    models: Vec<ServiceModel>,
    bearer: bool,
}

/// The services of an agent in changed settings.
pub(crate) fn validate(agent: &str, services: &[ModelService]) -> Result<()> {
    if services.is_empty() {
        return Ok(());
    }
    if agent == "magpie" {
        let [service] = services else {
            return Err(bad_request("Magpie takes one gateway"));
        };
        check_id(&service.id)?;
        if magpie_endpoint(&service.base_url)?.0 != service.base_url {
            return Err(bad_request("Expected the Magpie gateway origin"));
        }
        return Ok(());
    }
    if agent != AGENT {
        return Err(bad_request("Only Pi takes model services"));
    }
    let mut ids = HashSet::new();
    for service in services {
        check_id(&service.id)?;
        accounts::checked_name(&service.name)?;
        if checked_address(&service.base_url)? != service.base_url {
            return Err(bad_request("The address of a model service is incomplete"));
        }
        if service.models.is_empty() || service.models.len() > MODELS {
            return Err(bad_request(format!(
                "A model service has 1 to {MODELS} models"
            )));
        }
        if !ids.insert(&service.id) {
            return Err(bad_request("Two model services have the same ID"));
        }
    }
    Ok(())
}

fn check_id(id: &str) -> Result<()> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
    if id.is_empty() || id.len() > 64 || !id.bytes().all(plain) {
        return Err(bad_request(
            "The ID of a model service has other characters",
        ));
    }
    if is_built_in(id) || id == "unknown" {
        return Err(bad_request(format!(
            "Pi has a provider of its own called {id}"
        )));
    }
    Ok(())
}

/// The part of an address that all requests start with. People also paste a whole endpoint.
fn checked_address(text: &str) -> Result<String> {
    let text = text.trim();
    let text = if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    let url = Url::parse(&text).map_err(|_| bad_request("This is not a web address"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(bad_request("This is not a web address"));
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
        return Err(bad_request(
            "The address must not contain a user name, password or parameters",
        ));
    }
    if url.scheme() == "http" && !nearby(&url) {
        return Err(bad_request(
            "Use https for a service on the internet. Others could read the key otherwise.",
        ));
    }
    let mut path = url.path().trim_end_matches('/');
    for endpoint in ["/chat/completions", "/responses", "/messages", "/models"] {
        path = path.strip_suffix(endpoint).unwrap_or(path);
    }
    let origin = url.origin().ascii_serialization();
    Ok(format!("{origin}{}", path.trim_end_matches('/')))
}

/// Whether the service is on this computer or in the same network.
fn nearby(url: &Url) -> bool {
    let near4 = |ip: Ipv4Addr| {
        let shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
        ip.is_loopback() || ip.is_private() || ip.is_link_local() || shared
    };
    let near6 = |ip: Ipv6Addr| {
        let first = ip.segments()[0];
        ip.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
    };
    let host = url.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return near4(ip);
    }
    if let Ok(ip) = host.parse::<Ipv6Addr>() {
        return near6(ip);
    }
    let local = [".local", ".lan", ".internal", ".home.arpa", ".localhost"];
    !host.contains('.') || local.iter().any(|end| host.ends_with(end))
}

fn checked_key(key: &str) -> Result<Option<String>> {
    let key = key.trim();
    if key.len() > KEY_CHARS || key.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return Err(bad_request("Paste the whole key and nothing else"));
    }
    Ok((!key.is_empty()).then(|| key.to_owned()))
}

/// The models that can hold a conversation, each once.
fn checked_models(models: impl IntoIterator<Item = ServiceModel>) -> Vec<ServiceModel> {
    let other = [
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "rerank",
        "transcribe",
    ];
    let mut seen = HashSet::new();
    models
        .into_iter()
        .filter_map(|model| {
            let id = model.id.trim().to_owned();
            let lower = id.to_ascii_lowercase();
            let fits = !id.is_empty()
                && id.chars().count() <= NAME_CHARS
                && !id.contains(char::is_control)
                && !other.iter().any(|word| lower.contains(word))
                && seen.insert(lower);
            fits.then_some(ServiceModel { id, ..model })
        })
        .take(MODELS)
        .collect()
}

/// Services name the size of a model's context in their own ways.
fn read_models(answer: &Value) -> Vec<ServiceModel> {
    let entries = answer["data"].as_array().or(answer["models"].as_array());
    let entries = entries.into_iter().flatten().filter_map(|entry| {
        let id = entry["id"].as_str().or(entry["name"].as_str())?;
        let context_window = [
            "context_window",
            "context_length",
            "max_context_length",
            "max_model_len",
            "max_input_tokens",
        ]
        .iter()
        .find_map(|key| entry[key].as_u64())
        .filter(|size| *size >= 1024)
        .and_then(|size| size.try_into().ok());
        Some(ServiceModel {
            id: id.into(),
            context_window,
        })
    });
    checked_models(entries)
}

fn unlisted() -> AgentError {
    AgentError::new(
        ErrorCode::NotFound,
        "The service does not list its models. Enter their names.",
    )
}

/// Asks the service for its models, and learns how it takes the key.
async fn list_models(address: &str, key: Option<&str>) -> Result<Listing> {
    let client = reqwest::Client::builder()
        // The key is for this address and no other.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(internal)?;
    let url = format!("{}/models?limit={MODELS}", addresses(address).1);
    let ask = async |bearer: bool| {
        let request = client
            .get(&url)
            .header("accept", "application/json")
            .header("anthropic-version", "2023-06-01");
        let request = match key {
            Some(key) if bearer => request.bearer_auth(key),
            Some(key) => request.header("x-api-key", key),
            None => request,
        };
        request.send().await.map_err(|error| {
            let error = error.without_url();
            let mut reason = error.to_string();
            let mut cause = std::error::Error::source(&error);
            while let Some(next) = cause {
                reason = next.to_string();
                cause = next.source();
            }
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("The service did not answer: {reason}"),
            )
        })
    };
    let refused = |status| matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
    let mut bearer = false;
    let mut answer = ask(bearer).await?;
    if refused(answer.status()) && key.is_some() {
        bearer = true;
        answer = ask(bearer).await?;
    }
    let status = answer.status();
    if refused(status) {
        return Err(AgentError::new(
            ErrorCode::AuthRequired,
            if key.is_some() {
                "The service did not accept the key"
            } else {
                "The service needs a key"
            },
        ));
    }
    if status.is_server_error() && status != StatusCode::NOT_IMPLEMENTED {
        return Err(AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("The service answered with {status}"),
        ));
    }
    if !status.is_success() {
        return Err(unlisted());
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|error| {
        internal(format!(
            "The answer of the service broke off: {}",
            error.without_url()
        ))
    })? {
        body.extend_from_slice(&part);
        if body.len() > LISTING {
            return Err(unlisted());
        }
    }
    let models = read_models(&serde_json::from_slice(&body).map_err(|_| unlisted())?);
    if models.is_empty() {
        return Err(unlisted());
    }
    Ok(Listing { models, bearer })
}

/// An ID for a new service. When conversations already name one that fits, that is the one, so
/// they go on with it.
fn new_id(name: &str, missing: &[String], taken: &[ModelService]) -> String {
    let mut slug = String::new();
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(40);
    let slug = match slug.trim_end_matches('-') {
        "" => "service",
        slug => slug,
    };
    let free = |id: &str| check_id(id).is_ok() && !taken.iter().any(|service| service.id == id);
    let fits = |id: &&String| {
        let id = id.to_lowercase().replace('_', "-");
        id == slug || id.ends_with(&format!("-{slug}"))
    };
    if let Some(id) = missing.iter().find(fits).filter(|id| free(id)) {
        return id.clone();
    }
    std::iter::once(slug.to_owned())
        .chain((2..).map(|number| format!("{slug}-{number}")))
        .find(|id| free(id))
        .unwrap_or_default()
}

fn origin(address: &str) -> Option<String> {
    Some(Url::parse(address).ok()?.origin().ascii_serialization())
}

fn magpie_endpoint(address: &str) -> Result<(String, Option<ModelApi>)> {
    let address = address.trim().trim_end_matches('/');
    let url = Url::parse(&checked_address(address)?).map_err(|_| bad_request("Invalid gateway"))?;
    if address.contains('#')
        || (url.scheme() == "http" && !matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
    {
        return Err(bad_request("Use HTTPS for Magpie, except on loopback"));
    }
    let full = if address.contains("://") {
        address.to_owned()
    } else {
        format!("https://{address}")
    };
    let api = match Url::parse(&full)
        .map_err(|_| bad_request("Invalid gateway"))?
        .path()
    {
        "/" | "/v1" => None,
        "/v1/messages" => Some(ModelApi::AnthropicMessages),
        "/v1/chat/completions" => Some(ModelApi::OpenaiCompletions),
        "/v1/responses" => Some(ModelApi::OpenaiResponses),
        _ => {
            return Err(bad_request(
                "Use the gateway address or a supported /v1 endpoint",
            ));
        }
    };
    Ok((url.origin().ascii_serialization(), api))
}

// Bind each encrypted key to its gateway. Editing the address in settings must not redirect it.
pub(crate) fn magpie_key(service: &ModelService) -> String {
    format!("{}@{}", service.id, service.base_url)
}

impl Core {
    fn model_services(&self) -> Vec<ModelService> {
        let settings = self.home.settings_snapshot();
        let agent = settings.agents.get(AGENT);
        agent
            .map(|agent| agent.services.clone())
            .unwrap_or_default()
    }

    async fn save_services(&self, services: &[ModelService]) -> Result<()> {
        let mut agent = json!({ "services": services });
        // A new entry is switched off unless it says otherwise.
        if !self.home.settings_snapshot().agents.contains_key(AGENT) {
            agent["enabled"] = true.into();
        }
        let patch = json!({"agents": {AGENT: agent}});
        self.update_settings(SettingsUpdateParams { patch }).await?;
        Ok(())
    }

    /// Connects a service or changes one, once it has said which models it has.
    pub(crate) async fn connect_service(
        self: &Arc<Self>,
        params: ConnectServiceParams,
    ) -> Result<ConnectServiceResult> {
        if params.agent_id == "magpie" {
            return self.save_magpie(params).await;
        }
        if params.agent_id != AGENT {
            return Err(bad_request("Only Pi takes model services"));
        }
        let name = accounts::checked_name(&params.name)?;
        let base_url = checked_address(&params.base_url)?;
        let mut services = self.model_services();
        let old = params
            .id
            .as_ref()
            .and_then(|id| services.iter().position(|service| service.id == *id));
        let keys = ServiceKeys::in_folder(self.home.root());
        let old_key = old.and_then(|at| keys.get(AGENT, &services[at].id));
        let key = match (&params.key, old) {
            (Some(key), _) => checked_key(key)?,
            (None, Some(at))
                if old_key.is_some() && origin(&services[at].base_url) != origin(&base_url) =>
            {
                return Err(bad_request("Enter the key again for another address"));
            }
            (None, _) => old_key.clone(),
        };
        let named = params.models.into_iter().flatten().map(|id| ServiceModel {
            id,
            context_window: None,
        });
        let named = checked_models(named);
        let found = if named.is_empty() {
            list_models(&base_url, key.as_deref()).await?
        } else {
            Listing {
                bearer: old.is_some_and(|at| services[at].bearer),
                models: named,
            }
        };
        let id = match (old, params.id) {
            (Some(at), _) => services[at].id.clone(),
            (None, Some(id)) => {
                check_id(&id)?;
                id
            }
            (None, None) => new_id(&name, &self.unconnected_services(), &services),
        };
        let service = ModelService {
            id: id.clone(),
            name,
            base_url,
            api: params.api,
            bearer: found.bearer,
            models: found.models,
        };
        let count = service.models.len() as u32;
        let same = old.is_some_and(|at| services[at] == service);
        match old {
            Some(at) => services[at] = service,
            None => services.push(service),
        }
        self.keep_key(&id, key).await?;
        if same {
            // Only the key is new, which running programs do not have.
            let agent = self.registry().get(AGENT)?;
            self.leave_account(agent.as_ref(), true).await;
            self.account_changed(AGENT).await;
        } else if let Err(error) = self.save_services(&services).await {
            let _ = self.keep_key(&id, old_key).await;
            return Err(error);
        }
        Ok(ConnectServiceResult { id, models: count })
    }

    async fn save_magpie(&self, params: ConnectServiceParams) -> Result<ConnectServiceResult> {
        let (base_url, inferred) = magpie_endpoint(&params.base_url)?;
        let settings = self.home.settings_snapshot();
        let current = settings.agents.get("magpie");
        let old = current.and_then(|cfg| cfg.services.first());
        let key = checked_key(params.key.as_deref().unwrap_or(""))?;
        if key.as_ref().is_some_and(|key| !key.is_ascii()) {
            return Err(bad_request("Invalid Magpie API key"));
        }
        let previous = old.map(magpie_key);
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(internal)?;
        let id = format!("gateway-{:032x}", u128::from_le_bytes(nonce));
        let service = ModelService {
            id: id.clone(),
            name: "Magpie".into(),
            base_url,
            api: params.api.or(inferred),
            ..Default::default()
        };
        let keep = old.is_some_and(|old| old.base_url == service.base_url);
        let entry = magpie_key(&service);
        let target = entry.clone();
        let prior = previous.clone();
        self.change_keys(move |keys| {
            let key = key
                .or_else(|| {
                    prior
                        .as_ref()
                        .filter(|_| keep)
                        .and_then(|old| keys.get("magpie", old))
                })
                .ok_or_else(|| bad_request("Enter the Magpie API key for this gateway"))?;
            keys.set("magpie", &target, Some(&key))
        })
        .await?;
        // A new ID also refreshes the launch environment on a key-only change.
        let patch = json!({"agents":{"magpie":{"enabled":current.is_none_or(|c| c.enabled),"services":[service]}}});
        let saved = self.update_settings(SettingsUpdateParams { patch }).await;
        let obsolete = if saved.is_ok() { previous } else { Some(entry) };
        if let Some(old) = obsolete {
            self.change_keys(move |keys| keys.set("magpie", &old, None))
                .await?;
        }
        saved?;
        Ok(ConnectServiceResult { id, models: 0 })
    }

    pub(crate) async fn disconnect_service(&self, params: DisconnectServiceParams) -> Result<()> {
        let mut services = self.model_services();
        let before = services.len();
        services.retain(|service| service.id != params.id);
        if params.agent_id != AGENT || services.len() == before {
            return Err(not_found("This model service is not connected"));
        }
        self.save_services(&services).await?;
        self.keep_key(&params.id, None).await
    }

    async fn keep_key(&self, id: &str, key: Option<String>) -> Result<()> {
        let id = id.to_owned();
        self.change_keys(move |keys| keys.set(AGENT, &id, key.as_deref()))
            .await
    }

    /// Services that conversations name and that are not connected.
    fn unconnected_services(&self) -> Vec<String> {
        self.agents_known()
            .into_iter()
            .filter(|agent| agent.id == AGENT)
            .flat_map(|agent| agent.auth.services)
            .filter(|service| service.base_url.is_none())
            .map(|service| service.id)
            .collect()
    }

    /// Asks every connected service again which models it has. One that does not answer keeps the
    /// ones it had.
    pub(crate) async fn refresh_services(self: &Arc<Self>) {
        let known = self.model_services();
        let keys = ServiceKeys::in_folder(self.home.root());
        let mut found = Vec::new();
        for service in &known {
            let key = keys.get(AGENT, &service.id);
            if let Ok(listing) = list_models(&service.base_url, key.as_deref()).await
                && listing.models != service.models
            {
                found.push((service.id.clone(), listing));
            }
        }
        if found.is_empty() {
            return;
        }
        // The user can have changed them meanwhile.
        let mut services = self.model_services();
        for (id, listing) in found {
            if let Some(service) = services.iter_mut().find(|service| service.id == id) {
                service.models = listing.models;
                service.bearer = listing.bearer;
            }
        }
        if let Err(error) = self.save_services(&services).await {
            self.home
                .log(&format!("The new models of Pi's services wait: {error}"));
        }
    }
}

#[cfg(test)]
#[path = "model_services/tests.rs"]
mod tests;
