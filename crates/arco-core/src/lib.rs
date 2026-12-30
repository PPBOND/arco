use std::time::{SystemTime, UNIX_EPOCH};

use arco_agent_api::AgentError;
use arco_proto::rpc::ErrorCode;

mod access;
pub mod computer;
mod conversation;
pub mod files;
mod git;
mod harness;
mod history;
pub mod home;
mod links;
mod live_index;
pub mod mcp;
mod presence;
mod rate_limits;
mod redaction;
pub mod registry;
pub mod server;
pub mod service;
#[cfg(any(feature = "claude", feature = "codex", feature = "pi"))]
mod service_keys;
mod sessions;
#[cfg(windows)]
pub mod ssh_projects;
pub mod storage;
mod transcript;
pub mod updater;
mod usage;
mod voice;
mod workflows;
pub mod workspace;

#[cfg(feature = "codex")]
pub use arco_agent_codex::supports_side_chat as codex_supports_side_chat;
pub use service::{Core, LoginItem, WindowTheme, callback_port};
pub use sessions::ExitWork;
pub use sessions::side_chat::SIDE_CHAT_LIMIT;

/// Lowercase SHA-256 used by persisted file names and content fingerprints.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    faster_hex::hex_string(&Sha256::digest(bytes))
}

fn internal(error: impl std::fmt::Display) -> AgentError {
    AgentError::new(ErrorCode::Internal, error.to_string())
}

fn bad_request(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, message)
}

fn not_found(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::NotFound, message)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn page_limit(limit: Option<u32>, default: u32, max: u32) -> usize {
    limit.unwrap_or(default).clamp(1, max) as usize
}
