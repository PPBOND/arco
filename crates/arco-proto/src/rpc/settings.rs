use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum OpenTarget {
    Folder,
    Terminal,
    Editor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct OpenExternalParams {
    pub cwd: String,
    pub target: OpenTarget,
    /// Optional file path (relative to `cwd` or inside `cwd`) when `target` is `editor`.
    pub path: Option<String>,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct NotifyParams {
    pub title: String,
    pub body: String,
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BadgeParams {
    pub count: u32,
}

/// Whether this connection's page is on screen.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PresenceParams {
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NotificationMode {
    Off,
    #[default]
    Notifications,
    Sound,
    NotificationsAndSound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BadgeScope {
    #[default]
    Attention,
    NeedsInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BadgeClearMode {
    #[default]
    OnThreadOpen,
    OnWindowFocus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct NotificationSettings {
    pub mode: NotificationMode,
    pub on_complete: bool,
    pub on_input: bool,
    pub on_error: bool,
    pub background_only: bool,
    pub badge_enabled: bool,
    pub badge_scope: BadgeScope,
    pub badge_clear: BadgeClearMode,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            mode: NotificationMode::Notifications,
            on_complete: true,
            on_input: true,
            on_error: true,
            background_only: true,
            badge_enabled: true,
            badge_scope: BadgeScope::Attention,
            badge_clear: BadgeClearMode::OnThreadOpen,
        }
    }
}

// --- settings ----------------------------------------------------------------------------------

/// An explicitly configured MCP server. Credential fields contain variable names only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct McpServer {
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env_vars: Vec<String>,
    #[serde(default)]
    pub bearer_env: String,
}

/// Keys for an MCP server that the user typed. Without `Debug`, so that none can end up in a log.
#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpKeysParams {
    /// The server's name, which is the same for every agent that uses it.
    pub server: String,
    /// By the environment variable that the server reads. An empty key is forgotten.
    pub keys: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpKeysResult {
    /// The variables of each MCP server that Arco has a key for.
    pub stored: BTreeMap<String, Vec<String>>,
}

/// The MCP servers in an agent's own configuration file, whose names Arco must not use again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpNative {
    pub agent_id: String,
    /// The file.
    pub path: String,
    /// `None` when it could not be read.
    pub names: Option<Vec<String>>,
}

/// `agents.mcpHost`: what decides on the host which MCP servers can be added and which still need
/// something. It names variables and never their values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpHostResult {
    pub agents: Vec<McpNative>,
    /// Of `npx` and `uvx`, those that are installed.
    pub runners: Vec<String>,
    /// The environment variables that have a value.
    pub variables: Vec<String>,
    /// A connector for project memory that is installed there.
    pub connector: Option<McpServer>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpCheckParams {
    pub server: McpServer,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpTool {
    pub name: String,
    pub detail: String,
}

/// Why Arco does not take a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpInvalid {
    TooMany,
    Name,
    Variable,
    CodeVariable,
    Command,
    Address,
}

impl McpInvalid {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooMany => "MCP limit: 32 servers / 8 KiB per agent",
            Self::Name => "Use a unique MCP name (A-Z, a-z, 0-9, _ or -, up to 64 characters)",
            Self::Variable => "Enter an environment variable name, not a secret",
            Self::CodeVariable => "This variable decides which code runs. A server cannot use it",
            Self::Command => "Invalid stdio command or arguments",
            Self::Address => "Use HTTPS or loopback HTTP without credentials, query or fragment",
        }
    }
}

/// Why a server could not be reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
#[ts(export)]
pub enum McpFailure {
    Invalid(McpInvalid),
    NoProgram(String),
    NotAllowed,
    /// The variable that has no value.
    MissingKey(String),
    /// The service wants a sign-in or another key.
    Unauthorized,
    NotFound,
    Unreachable,
    Timeout,
    /// The program ended, with its last words.
    Closed(String),
    Protocol,
}

/// `agents.checkMcp`: the host connected to the server once and listed its tools. It called none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpCheckResult {
    pub tools: Vec<McpTool>,
    /// Whether the tunnel of the installed connector is open.
    pub tunnel: Option<bool>,
    pub cleanup_failed: bool,
    pub failure: Option<McpFailure>,
}

/// An agent, and the server that it should be signed in to.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpAccountParams {
    pub agent_id: String,
    pub server: McpServer,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum McpAccountState {
    SignedIn,
    SignedOut,
    /// The server asks nobody to sign in.
    Open,
    #[default]
    Unknown,
}

/// What the agent says about the server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpAccountResult {
    pub state: McpAccountState,
    /// The tools, where the agent lists them.
    pub tools: Vec<String>,
}

/// `agents.mcpSignIn` answers as soon as the agent's program names the page to sign in on. The end
/// comes from `agents.mcpSignInEnd`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpSignInResult {
    pub id: String,
    /// `None` when the program is done without one.
    pub page: Option<String>,
    /// The program opened the page on the host.
    pub opened: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct McpSignInParams {
    pub id: String,
}

/// Per-agent launch settings. Arco passes nothing to an agent beyond what is listed here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AgentSettings {
    pub enabled: bool,
    /// Ignore this harness and all its accounts until the user restores it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub removed: bool,
    /// What the user calls this agent, instead of its harness's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Use this binary instead of the one found on the machine.
    pub binary_path: Option<String>,
    /// Extra command-line arguments appended as given.
    pub extra_args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_servers: Option<Vec<McpServer>>,
    /// Extra environment variables for the agent process.
    pub env: BTreeMap<String, String>,
    /// Model services the agent is connected to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(optional = nullable)]
    pub services: Vec<ModelService>,
}

/// A user-defined ACP agent: any command that speaks ACP on stdio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CustomAcpAgent {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Voice dictation configuration. No API keys or credentials are ever stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct VoiceSettings {
    pub model_id: Option<String>,
    /// Recognition language (`zh`, `en`, `ja`, `ko`, `yue`). None detects it.
    pub language: Option<String>,
    /// One entry per line: a word the model should favour, or `spoken = written` to replace
    /// `spoken` after recognition.
    pub terms: Vec<String>,
    /// Favour common developer terms when the model supports hotwords.
    pub developer_terms: bool,
    /// Drop standalone hesitation sounds such as "um" and "uh".
    pub remove_fillers: bool,
    /// Optional local OpenAI-compatible `/v1/audio/transcriptions` URL.
    pub endpoint_url: Option<String>,
    /// Optional model name sent to `endpoint_url`.
    pub endpoint_model: Option<String>,
    /// Optional local OpenAI-compatible `/v1/chat/completions` URL that tidies transcripts.
    pub cleanup_url: Option<String>,
    /// Model name sent to `cleanup_url`.
    pub cleanup_model: Option<String>,
    /// Extra instructions appended to the built-in cleanup instructions.
    pub cleanup_instructions: Option<String>,
    /// Spoken -> written map from older versions, folded into `terms` when loaded.
    #[serde(skip_serializing)]
    #[ts(skip)]
    pub replacements: BTreeMap<String, String>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            model_id: None,
            language: None,
            terms: Vec::new(),
            developer_terms: true,
            remove_fillers: false,
            endpoint_url: None,
            endpoint_model: None,
            cleanup_url: None,
            cleanup_model: None,
            cleanup_instructions: None,
            replacements: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VoiceModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    #[ts(type = "number")]
    pub download_bytes: u64,
    pub installed: bool,
    #[ts(type = "number")]
    pub installed_bytes: u64,
    pub active: bool,
    pub native_punctuation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VoiceStatus {
    pub supported: bool,
    pub installed: bool,
    pub installing: bool,
    pub ready: bool,
    /// `local`, `endpoint`, or `uninstalled`.
    pub mode: String,
    pub model_name: String,
    #[ts(type = "number")]
    pub download_bytes: u64,
    #[ts(type = "number")]
    pub installed_bytes: u64,
    pub error: Option<String>,
    pub active_model_id: String,
    pub models: Vec<VoiceModelInfo>,
    /// The active engine accepts `VoiceSettings.language`; otherwise it always detects the language.
    pub language_hint: bool,
    /// Transcripts go through `voice.cleanup` before they are inserted.
    pub cleanup: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct VoiceModelParams {
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct VoiceTranscribeParams {
    /// Base64-encoded 16 kHz mono 16-bit PCM WAV audio.
    pub audio_base64: String,
    /// Optional language hint (`auto`, `zh`, `en`, `ja`, `ko`, `yue`).
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VoiceTranscribeResult {
    pub text: String,
    #[ts(type = "number")]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VoiceCleanupParams {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VoiceCleanupResult {
    pub text: String,
}

/// How far agents go with child sessions before the user has to step in, for each conversation that
/// starts some. 0 sets no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ChildLimits {
    /// How many of its children work at the same time. Each one spends the user's plan.
    #[serde(deserialize_with = "nearest_limit")]
    pub working: u32,
    /// How often its children wake it before the user writes again.
    #[serde(deserialize_with = "nearest_limit")]
    pub wakes: u32,
    /// How many of its children are not archived.
    #[serde(deserialize_with = "nearest_limit")]
    pub open: u32,
}

impl ChildLimits {
    pub const MOST: u32 = 999;

    /// Whether `count` is as much as a limit allows.
    pub fn reached(limit: u32, count: usize) -> bool {
        limit != 0 && count >= limit as usize
    }
}

impl Default for ChildLimits {
    fn default() -> Self {
        Self {
            working: 8,
            wakes: 20,
            open: 0,
        }
    }
}

/// An odd number in the file must not keep Arco from starting. It counts as the nearest one that
/// can be chosen, and one below 0 never as no limit at all.
fn nearest_limit<'de, D: serde::Deserializer<'de>>(limit: D) -> Result<u32, D::Error> {
    let limit = f64::deserialize(limit)?;
    if limit == 0. {
        return Ok(0);
    }
    Ok(limit.clamp(1., ChildLimits::MOST.into()).round() as u32)
}

#[test]
fn child_limits_are_within_reach_whatever_the_file_says() {
    let read = |limits: Value| -> Settings {
        serde_json::from_value(serde_json::json!({"childLimits": limits})).unwrap()
    };
    // A file from before there was this choice.
    let old: Settings = serde_json::from_value(serde_json::json!({"childSessions": true})).unwrap();
    assert!(old.computer_use);
    assert_eq!(old.child_limits, ChildLimits::default());
    let limits = |limits: ChildLimits| (limits.working, limits.wakes, limits.open);
    assert_eq!(limits(old.child_limits), (8, 20, 0));
    let some = read(serde_json::json!({"working": 0, "open": 12}));
    assert_eq!(limits(some.child_limits), (0, 20, 12));
    let odd = read(serde_json::json!({"working": -3, "wakes": 1e12, "open": 0.4}));
    assert_eq!(limits(odd.child_limits), (1, 999, 1));
    assert!(!ChildLimits::reached(0, 5000));
    assert!(!ChildLimits::reached(8, 7) && ChildLimits::reached(8, 8));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Settings {
    /// Keyed by agent id. Missing entries mean defaults (enabled, auto-detected binary).
    pub agents: BTreeMap<String, AgentSettings>,
    pub custom_acp_agents: Vec<CustomAcpAgent>,
    /// Stop an idle agent process after this many minutes; the session is resumed on demand. 0 disables.
    pub idle_release_minutes: u32,
    /// Whether agents may give tasks to child sessions of other agents, in conversations for which
    /// the user has not chosen it.
    pub child_sessions: bool,
    pub child_limits: ChildLimits,
    /// Keep running in the tray when the window is closed.
    pub close_to_tray: bool,
    /// Fixed port for the local server. 0 picks a free port.
    pub port: u16,
    /// Turn remote access back on at launch when it was on as Arco last quit.
    pub remote_resume: bool,
    /// Resume an explicitly connected relay. Older profiles inherit remoteResume until Connect.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_resume: Option<bool>,
    /// Preferred external editor (`auto` / None, `cursor`, `code`, `zed`, `system`, or a command).
    pub external_editor: Option<String>,
    /// Show native desktop notifications when background threads need input or finish.
    pub notifications_enabled: bool,
    pub notifications: NotificationSettings,
    pub voice: VoiceSettings,
    pub computer_use: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            agents: BTreeMap::new(),
            custom_acp_agents: Vec::new(),
            idle_release_minutes: 30,
            child_sessions: true,
            child_limits: ChildLimits::default(),
            close_to_tray: false,
            port: 0,
            remote_resume: false,
            relay_resume: None,
            external_editor: None,
            notifications_enabled: true,
            notifications: NotificationSettings::default(),
            voice: VoiceSettings::default(),
            computer_use: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SettingsUpdateParams {
    /// JSON merge patch (RFC 7386) applied to [`Settings`].
    pub patch: Value,
}

// --- remote access -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TailscaleStatus {
    pub installed: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_error: Option<String>,
    /// This machine's MagicDNS name, e.g. `host.tailnet.ts.net`.
    pub dns_name: Option<String>,
    /// The tailnet has MagicDNS and HTTPS certificates turned on, which Serve needs.
    pub https_ready: bool,
    /// The `https://` address when `tailscale serve` is forwarding to Arco.
    pub serve_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteDevice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    pub id: String,
    pub name: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub last_seen_at: Option<i64>,
    /// The device making this request.
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_saved_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_pairing: Option<RelayPairing>,
    #[serde(default)]
    pub relay_online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_registration_ms: Option<u32>,
    /// Paired devices may connect. The server listens on loopback, plus this computer's
    /// local network address while LAN access is on.
    pub enabled: bool,
    pub port: u16,
    pub tailscale: TailscaleStatus,
    #[serde(default)]
    pub external_url: Option<String>,
    /// Plain-HTTP address on the local network while LAN access is on.
    #[serde(default)]
    pub lan_url: Option<String>,
    /// Why turning remote access back on at launch failed.
    #[serde(default)]
    pub resume_error: Option<String>,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub pairing_expires_at: Option<i64>,
    pub devices: Vec<RemoteDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relay_profile_id: Option<String>,
    pub enabled: bool,
    /// Also start or stop `tailscale serve` for Arco's port.
    #[serde(default)]
    pub tailscale_serve: bool,
    #[serde(default)]
    #[ts(optional)]
    pub external_url: Option<String>,
    /// Listen on this computer's local network address over plain HTTP.
    #[serde(default)]
    pub lan: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Pairing {
    /// Short one-time code the user types on the new device.
    pub code: String,
    /// Link that opens Arco on the new device with the code filled in, when a remote URL is known.
    pub url: Option<String>,
    #[ts(type = "number")]
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteRevokeParams {
    pub device_id: String,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct ConfigureRelayParams {
    pub profile_id: String,
    pub origin: String,
    pub slot: String,
    pub secret: String,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct RelayProfile {
    pub profile_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayPairing {
    pub invitation_id: String,
    pub fingerprint: String,
    #[ts(type = "number")]
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayInvitation {
    pub url: String,
    #[ts(type = "number")]
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(export)]
pub struct AnswerRelayPairingParams {
    pub invitation_id: String,
    pub allow: bool,
}
