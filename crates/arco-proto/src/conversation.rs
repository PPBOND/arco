//! Local desktop extension. Existing native RPC payloads stay unchanged.
use crate::ContentBlock;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub agent_id: String,
    pub account: Option<String>,
    pub option_id: String,
    pub model: String,
    pub label: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub inference: std::collections::BTreeMap<String, String>,
    /// Explicit destination permission choice, bound to the preview digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
}

/// Display metadata is not part of a saved selection or its approval digest.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelTarget {
    #[serde(flatten)]
    pub target: Target,
    pub description: Option<String>,
    pub settings: Option<Vec<crate::ConfigOption>>,
    #[serde(
        default,
        rename = "accessMode",
        skip_serializing_if = "Option::is_none"
    )]
    pub access_mode: Option<crate::ConfigOption>,
    #[serde(default)]
    pub active: bool,
}

impl Target {
    pub fn same_model(&self, other: &Self) -> bool {
        self.agent_id == other.agent_id
            && self.account == other.account
            && self.version == other.version
            && self.option_id == other.option_id
            && self.model == other.model
            && self.label == other.label
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Intent {
    pub thread_id: String,
    pub target: Target,
    #[serde(default)]
    pub client_message_id: String,
    #[serde(default)]
    pub allow_access_change: bool,
    #[serde(default)]
    pub allow_transfer: bool,
    #[serde(default)]
    pub approved_sources: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current_source_only: bool,
    pub content: Vec<ContentBlock>,
    #[serde(default)]
    pub budget: Option<u64>,
    #[serde(default)]
    pub model_budget: Option<u64>,
    #[serde(default)]
    pub warning: Option<u64>,
    #[serde(default)]
    pub allowance: Option<u64>,
    #[serde(default)]
    pub history_pages: u8,
    #[serde(default)]
    pub handoff: Option<String>,
    #[serde(default)]
    pub approval: Option<String>,
    #[serde(default)]
    pub recover_only: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub source: String,
    pub destination: String,
    pub digest: String,
    pub text: String,
    pub tokens: u64,
    pub available: u64,
    /// Provider-reported room before user content and work allowance.
    #[serde(default)]
    pub window_remaining: Option<u64>,
    #[serde(default)]
    pub work_reserve: u64,
    pub spent: u64,
    pub warning: bool,
    #[serde(default)]
    pub warning_at: Option<u64>,
    pub truncated: bool,
    pub resume: bool,
    pub access: Vec<String>,
    pub requires_access: bool,
    #[serde(default)]
    pub enrolls: bool,
    pub omissions: Vec<String>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRequest {
    pub thread_id: String,
    pub segment: i64,
    pub before: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Queued,
    Held,
    Dispatching,
    Confirmed,
    Unknown,
    Possible,
    Settled,
    Rejected,
    Cancelled,
    Superseded,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Op {
    pub operation_id: String,
    pub conversation_id: String,
    pub revision: u64,
    pub phase: Phase,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub thread: crate::ThreadSummary,
    pub op: Op,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Section {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub occurrence: usize,
    #[serde(default)]
    pub evidence: String,
    pub kind: String,
    pub text: String,
    pub ordinal: u64,
    /// Core-only origin and full-text evidence for a shortened quotation.
    #[serde(skip)]
    pub member_rank: usize,
    #[serde(skip)]
    pub excerpt_key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub status: String,
    pub affected: usize,
    pub challenge: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub role: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub thread_id: String,
    pub segment: i64,
    pub before: Option<u64>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub seq: i64,
    pub thread_id: String,
    pub first: u64,
    pub last: Option<u64>,
    pub model: Option<String>,
    pub created: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Amounts {
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnUsage {
    pub thread_id: String,
    pub turn: String,
    pub model: Option<String>,
    pub source: String,
    #[serde(flatten)]
    pub amounts: Amounts,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub thread_id: String,
    pub limit: Option<u64>,
    pub warning: Option<u64>,
    #[serde(default)]
    pub reset: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPolicy {
    pub agent: String,
    pub model: String,
    pub limit: Option<u64>,
    pub warning: Option<u64>,
    #[serde(default)]
    pub reset: bool,
    #[serde(default)]
    pub spent: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub policies: Vec<ModelPolicy>,
    #[serde(default)]
    pub visible_roots: u64,
    #[serde(default)]
    pub managed_roots: u64,
    #[serde(default)]
    pub managed: bool,
    pub unallocated: Amounts,
    pub gaps: u64,
    pub partial: u64,
    pub closable: Option<(i64, u64)>,
    pub side_estimated: u64,
    pub context_unknown: bool,
    pub carried: u64,
    pub conversation_id: String,
    pub active: String,
    pub exposure: u64,
    pub limit: Option<u64>,
    pub warning: Option<u64>,
    pub unknown: Option<i64>,
    pub unknown_target: Option<String>,
    pub recovery: Vec<i64>,
    pub reservation_active: bool,
    pub segments: Vec<Segment>,
    pub turns: Vec<TurnUsage>,
    pub measured: Amounts,
    pub models: std::collections::BTreeMap<String, Amounts>,
    pub estimated: u64,
    pub reserved: u64,
    pub stopped: bool,
    pub warn_now: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReservationStatus {
    pub thread_id: String,
    pub phase: Option<Phase>,
}

pub fn estimate(text: &str) -> u64 {
    let ascii = text.bytes().filter(u8::is_ascii).count();
    (ascii.div_ceil(3) + (text.len() - ascii).div_ceil(2)) as u64
}

pub const SHORT_CONTEXT: u64 = 32_000;
pub const COMPLEX_CONTEXT: u64 = 196_000;
pub const HANDOFF_MAX_BYTES: usize = 640 * 1024;

pub const HANDOFF_HEADER: &str =
    "Arco handoff · quoted history · oldest first within each source, current source last\n";
const OLD_HEADER: &str = "Arco handoff · quoted history\n";
pub fn has_header(text: &str) -> bool {
    text.starts_with(HANDOFF_HEADER) || text.starts_with(OLD_HEADER)
}

/// The first empty line terminates the JSON-lines envelope, even when ACP
/// concatenates it with the exact body. JSON escapes embedded line breaks.
pub fn split_handoff(text: &str) -> Option<(&str, &str)> {
    let quoted = text
        .strip_prefix(HANDOFF_HEADER)
        .or_else(|| text.strip_prefix(OLD_HEADER))?;
    let (rows, body) = quoted.split_once("\n\n")?;
    if rows.is_empty()
        || rows.len() > HANDOFF_MAX_BYTES
        || !rows
            .lines()
            .all(|row| serde_json::from_str::<[String; 3]>(row).is_ok())
    {
        return None;
    }
    Some((rows, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_is_not_unknown_delivery() {
        let status = ReservationStatus {
            thread_id: "a".into(),
            phase: None,
        };
        assert!(serde_json::to_value(status).unwrap()["phase"].is_null());
    }
    #[test]
    fn phase_tokens_are_closed() {
        assert!(serde_json::from_str::<Phase>(r#""accepted""#).is_err());
        for token in [
            "queued",
            "held",
            "dispatching",
            "confirmed",
            "unknown",
            "possible",
            "settled",
            "rejected",
            "cancelled",
            "superseded",
        ] {
            let wire = format!("\"{token}\"");
            let phase: Phase = serde_json::from_str(&wire).unwrap();
            assert_eq!(serde_json::to_string(&phase).unwrap(), wire);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Binding {
    pub root: String,
    pub active: String,
    pub revision: u64,
    pub members: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRequest {
    pub thread_id: String,
    pub revision: Option<u64>,
    pub segment: Option<i64>,
    pub before: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimelinePage {
    pub root: String,
    pub revision: u64,
    pub first: u64,
    pub model: Option<String>,
    pub next: Option<i64>,
    pub page: Page,
}
