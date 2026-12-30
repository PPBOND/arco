use std::{
    collections::{BTreeMap, HashMap},
    env,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Result, Session, SessionPage, SessionWatch,
    StartRequest, Transcript, WireLog, async_trait, process::Process,
};
use arco_proto::{
    AgentAuth, AgentCapabilities, AgentInfo, AgentKind, AuthMethod, AuthState, ConfigCategory,
    ConfigChoice, ConfigOption, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, OnceCell};

pub use arco_agent_api::process::SpawnSpec;
pub use mapping::ensure_antigravity_turbo_option;
pub use quota::QuotaCommand;

mod account;
mod devin_history;
mod dialect;
mod interaction;
mod kiro_history;
mod mapping;
mod quota;
mod session;
mod wire;

use arco_agent_api::children::{self, ToolServer};
use dialect::Dialect;
use mapping::{array, string};
use session::AcpSession;
use wire::{Connection, agent_error, load_error};

pub struct AcpAgent {
    id: String,
    dialect: Dialect,
    name: String,
    spec: SpawnSpec,
    connector: Option<arco_proto::rpc::McpServer>,
    steering: bool,
    magpie_history: std::sync::atomic::AtomicBool,
    handshake_version_only: bool,
    adapted_cli: Option<&'static str>,
    version: OnceCell<Option<String>>,
    runtime: AsyncMutex<Option<Arc<Runtime>>>,
    directories: Mutex<HashMap<String, PathBuf>>,
    connection: Mutex<Weak<Connection>>,
    previous_method: Option<Arc<Mutex<Option<String>>>>,
    quota: Option<Arc<quota::QuotaReader>>,
    /// The folder with its sign-in, settings and conversations.
    folder: Option<PathBuf>,
    /// An agent that the user added. Nothing it does may reach the harness's own sign-in.
    added: bool,
    /// Who was signed in when the agent last said so.
    email: Mutex<Option<String>>,
}

struct Runtime {
    connection: Arc<Connection>,
    capabilities: Capabilities,
    methods: Vec<AuthMethod>,
    terminal_logins: account::TerminalLogins,
    prepared: Mutex<Option<(Instant, Arc<AcpSession>)>>,
    auth_probe: OnceCell<()>,
}

const PREPARED_TTL: Duration = Duration::from_secs(60);
/// Quota changes with each turn; reading it at most this often keeps the agent's command cheap.
pub(crate) const QUOTA_MAX_AGE: Duration = Duration::from_secs(30);
const KIRO_PERMISSIONS: &str = "permissionPreset";
const KIRO_DEFAULT_PERMISSIONS: &str = "native-default";
const KIRO_ALLOW_ALL: &str = "allow-all";
const KIRO_LIST_PRESETS: &str = "_kiro/permissions/presets/list";

#[derive(Default)]
pub(crate) struct Capabilities {
    options: bool,
    image: bool,
    steering: bool,
    kiro_steering: bool,
    kiro_presets: bool,
    load: bool,
    resume: bool,
    list: bool,
    close: bool,
    delete: bool,
    fork: bool,
    magpie_history: bool,
    side_question: bool,
    logout: bool,
    auth_status: bool,
    /// Takes tool servers over HTTP, as Arco's child tools are.
    tool_servers: bool,
    quota: Option<(Arc<quota::QuotaReader>, SpawnSpec)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devin_status_parses_login_and_optional_tier() {
        assert_eq!(
            parse_devin_auth_status("LOGGED IN\n Tier: Devin Max"),
            (AuthState::Ok, Some("Devin Max".into()))
        );
        assert_eq!(parse_devin_auth_status("Logged in"), (AuthState::Ok, None));
        assert_eq!(
            parse_devin_auth_status("Not logged in\nTier: none"),
            (AuthState::Required, None)
        );
        assert_eq!(
            parse_devin_auth_status("Not authenticated"),
            (AuthState::Required, None)
        );
        assert_eq!(
            parse_devin_auth_status("You are not currently logged in"),
            (AuthState::Required, None)
        );
        assert_eq!(
            parse_devin_auth_status("unexpected output"),
            (AuthState::Unknown, None)
        );
    }
}

mod provider;
mod runtime;
use provider::*;
mod discovery;
use discovery::*;
