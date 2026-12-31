use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};

use arco_agent_api::{
    AgentError, EventFlow, EventSink, ItemDraft, Result, Session, SessionEvent, WireLog,
    async_trait, jsonrpc::Id, output_speed,
};
use arco_proto::{
    ConfigOption, ContentBlock, ItemKind, RateLimit, RequestResolution, ThreadStatus, ThreadUsage,
    ToolContent, rpc::ErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::{
    App, bad_request,
    catalog::{Catalog, approval_value},
    interaction::{self, Pending},
    mapping::{self, array, string},
    side_chat::{InferenceSettings, canonical_tier},
    transport_error, unavailable,
};

mod children;
#[path = "recovery.rs"]
mod recovery;
pub(crate) use children::{
    child_environments, child_roots, child_tools, has_access_of, is_child_tool, launch_policy,
};

pub(crate) struct Live {
    app: Arc<App>,
    id: String,
    stream: Stream,
    operations: AsyncMutex<()>,
    responses: AsyncMutex<()>,
    log: Arc<WireLog>,
}

impl std::ops::Deref for Live {
    type Target = Stream;

    fn deref(&self) -> &Stream {
        &self.stream
    }
}

/// What a thread reports while it works, told as the events of a session. A child that Codex runs
/// inside its parent's session has one too, whether or not anybody listens to it.
pub(crate) struct Stream {
    outlet: Mutex<Outlet>,
    state: Mutex<State>,
}

struct Outlet {
    sink: EventSink,
    flow: Arc<EventFlow>,
}

#[derive(Default)]
struct State {
    catalog: Catalog,
    closed: bool,
    /// Codex has not answered yet that it loaded the thread for this session.
    resuming: bool,
    active: Option<String>,
    recovery: recovery::Recovery,
    failed: bool,
    /// Somebody stopped the turn that ended last.
    interrupted: bool,
    reported_error: Option<String>,
    child_policy: Option<Value>,
    child_edits_at_start: bool,
    last_completed: Option<String>,
    closed_turns: HashSet<String>,
    revision: u64,
    usage: ThreadUsage,
    usage_turn: Option<String>,
    output_timing: Option<TurnTiming>,
    cancelling: bool,
    selected: BTreeMap<String, String>,
    inference: InferenceSettings,
    turn_inference: Option<InferenceSettings>,
    items: HashMap<String, ItemDraft>,
    reasoning: HashMap<String, BTreeMap<(bool, u64), String>>,
    pending: HashMap<String, Pending>,
    async_questions: HashSet<String>,
    /// Acknowledged without an echo. A later steer can still have one.
    pending_start: Option<PendingStart>,
    pending_users: VecDeque<String>,
    /// Those of `pending_users` that Codex accepted for the running turn.
    steered: Vec<String>,
    user_aliases: HashMap<String, String>,
    /// The thread is a child in the session of its parent, and its turns take no input from here.
    led: bool,
}

struct PendingStart {
    id: String,
    turn: String,
    text: Option<String>,
}

fn plain_input(kind: &ItemKind) -> Option<&str> {
    if let ItemKind::UserMessage { content, .. } = kind
        && let [ContentBlock::Text { text }] = content.as_slice()
    {
        return Some(text);
    }
    None
}

struct TurnTiming {
    id: Option<String>,
    started_at: Instant,
    baseline: Option<u64>,
    latest: Option<u64>,
    // Without a pre-turn baseline, only the interval between two reports is known.
    first_report: Option<(u64, Instant)>,
    window: Option<arco_proto::OutputSpeed>,
    ended_at: Option<Instant>,
    valid: bool,
}
impl TurnTiming {
    fn observe(&mut self, total: u64, now: Instant) {
        let previous = self.latest.or(self.baseline);
        if previous.is_some_and(|count| total < count) {
            self.valid = false;
        }
        self.latest = Some(total);
        if !self.valid || self.ended_at.is_some() || previous == Some(total) {
            return;
        }
        let (start, at) = self
            .baseline
            .map(|count| (count, self.started_at))
            .unwrap_or_else(|| *self.first_report.get_or_insert((total, now)));
        self.window = output_speed::sample_delta(
            start,
            total,
            at,
            now,
            arco_proto::OutputSpeedBasis::CounterWindow,
        );
    }

    fn sample(&self) -> Option<arco_proto::OutputSpeed> {
        if !self.valid {
            return None;
        }
        if self.ended_at.is_none() || self.baseline.is_none() {
            return self.window;
        }
        output_speed::sample_delta(
            self.baseline?,
            self.latest?,
            self.started_at,
            self.ended_at?,
            arco_proto::OutputSpeedBasis::TurnAverage,
        )
    }
}
impl State {
    fn options(&self) -> Vec<ConfigOption> {
        let mut options = self.catalog.live_options(&self.selected);
        // Arco's core knows which of the two holds.
        options.push(arco_agent_api::children::option(false));
        options
    }

    fn side_inference(&self) -> (&InferenceSettings, bool) {
        match (&self.active, &self.turn_inference) {
            (Some(_), Some(turn)) => (turn, true),
            _ => (&self.inference, false),
        }
    }

    fn begin_output(&mut self, now: Instant, fresh_thread: bool) {
        self.failed = false;
        self.reported_error = None;
        self.recovery.progress(now);
        self.usage.output_speed = None;
        self.output_timing = Some(TurnTiming {
            id: None,
            started_at: now,
            // Only thread/start establishes zero. Resumed and forked threads may
            // have prior output even if no counters have arrived in this session.
            baseline: self
                .usage
                .total
                .as_ref()
                .and_then(|usage| usage.output)
                .or(fresh_thread.then_some(0)),
            first_report: None,
            window: None,
            latest: None,
            ended_at: None,
            valid: true,
        });
    }
    fn time_output(&mut self, method: &str, params: &Value, now: Instant) -> bool {
        match method {
            "turn/started" => {
                let Some(id) = params["turn"]["id"].as_str() else {
                    return true;
                };
                if self.closed_turns.contains(id) || self.last_completed.as_deref() == Some(id) {
                    return false;
                }
                self.begin_turn(id, now);
            }
            "thread/tokenUsage/updated" => {
                let turn = params["turnId"].as_str();
                if let Some(timing) = &mut self.output_timing {
                    if turn.is_none() || turn != timing.id.as_deref() {
                        timing.valid = false;
                        self.usage.output_speed = None;
                        return false;
                    }
                    if let Some(total) = params["tokenUsage"]["total"]["outputTokens"].as_u64() {
                        timing.observe(total, now);
                    } else {
                        timing.valid = false;
                    }
                    self.usage.output_speed = timing.sample();
                }
                let usage = &params["tokenUsage"];
                let window = usage["modelContextWindow"].as_u64();
                self.usage.last_turn = mapping::tokens(&usage["last"], window);
                self.usage.total = mapping::tokens(&usage["total"], window);
                self.usage_turn = turn.map(str::to_owned);
            }
            "turn/completed" => {
                let Some(id) = params["turn"]["id"].as_str() else {
                    return true;
                };
                if !self.closed_turns.insert(id.into()) {
                    return false;
                }
                let Some(timing) = &mut self.output_timing else {
                    return true;
                };
                if timing.id.as_deref() != Some(id) {
                    return true;
                }
                timing.ended_at.get_or_insert(now);
                if self.cancelling || params["turn"]["status"] != "completed" {
                    timing.valid = false;
                }
                self.usage.output_speed = timing.sample();
            }
            _ => {}
        }
        true
    }

    fn begin_turn(&mut self, id: &str, now: Instant) {
        if self
            .output_timing
            .as_ref()
            .is_none_or(|timing| timing.id.as_deref().is_some_and(|previous| previous != id))
        {
            self.begin_output(now, false);
        }
        if let Some(timing) = &mut self.output_timing {
            timing.id = Some(id.into());
        }
    }
}

/// Start and resume are snapshots. Settings notifications can update just one dimension.
fn update_access(selected: &mut BTreeMap<String, String>, response: &Value, sandbox_key: &str) {
    let snapshot = sandbox_key == "sandbox";
    if snapshot || response.get("approvalPolicy").is_some() {
        selected.remove("approvalPolicy");
        if let Some(policy) = crate::catalog::choice_id(&response["approvalPolicy"]) {
            selected.insert("approvalPolicy".into(), policy);
        }
    }
    let profile = response.get("activePermissionProfile");
    let sandbox = response.get(sandbox_key);
    if !snapshot && profile.is_none() && sandbox.is_none() {
        return;
    }
    // A requested profile must never hide a sandbox the server actually returned.
    selected.remove("permissions");
    selected.remove("sandbox");
    let mode = match sandbox.and_then(|s| s["type"].as_str()) {
        Some("readOnly") => Some("read-only"),
        Some("workspaceWrite") => Some("workspace-write"),
        Some("dangerFullAccess") => Some("danger-full-access"),
        _ => None,
    };
    if let Some(profile) = profile.filter(|p| !p.is_null()) {
        let Some(id) = profile["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        // An inconsistent built-in profile cannot prove either scope. Custom profiles
        // keep their own identity even when their legacy sandbox projection is coarser.
        if matches!(id, ":read-only" | ":workspace" | ":danger-full-access")
            && sandbox.is_some()
            && mode.and_then(crate::catalog::profile_for_sandbox) != Some(id)
        {
            return;
        }
        selected.insert("permissions".into(), id.into());
    } else if let Some(mode) = mode {
        selected.insert("sandbox".into(), mode.into());
    }
}

fn status(state: &State, native: &Value) -> ThreadStatus {
    if !state.pending.is_empty() || !array(&native["activeFlags"]).is_empty() {
        ThreadStatus::AwaitingInput
    } else if state.failed || native["type"] == "systemError" {
        ThreadStatus::Error
    } else if state.active.is_some() || native["type"] == "active" {
        ThreadStatus::Running
    } else {
        ThreadStatus::Idle
    }
}

fn check_open(state: &State) -> Result<()> {
    if state.closed {
        Err(unavailable("Codex session is closed"))
    } else {
        Ok(())
    }
}

fn draft(id: &str, turn: Option<&str>, kind: ItemKind) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: turn.map(str::to_owned),
        kind,
    }
}

fn reconcile(item: &mut ItemDraft, previous: ItemDraft) {
    item.ts = item.ts.or(previous.ts);
    let same_turn = item.turn_id == previous.turn_id;
    item.turn_id = item.turn_id.take().or(previous.turn_id);
    match (&mut item.kind, previous.kind) {
        (ItemKind::AgentMessage { text, .. }, ItemKind::AgentMessage { text: previous, .. })
        | (ItemKind::Reasoning { text, .. }, ItemKind::Reasoning { text: previous, .. })
            if text.is_empty() =>
        {
            *text = previous;
        }
        (ItemKind::Plan { entries }, ItemKind::Plan { entries: previous })
            if entries.is_empty() =>
        {
            *entries = previous;
        }
        (ItemKind::ToolCall(tool), ItemKind::ToolCall(previous)) => {
            if same_turn
                && tool.kind == arco_proto::ToolKind::Agent
                && previous.kind == tool.kind
                && tool.name.as_deref() == Some("spawnAgent")
                && previous.name == tool.name
                && tool.input.is_none()
                && previous.input.as_ref().is_some_and(Value::is_string)
            {
                tool.input = previous.input;
            }
            if let (
                Some(ToolContent::Terminal { output, .. }),
                Some(ToolContent::Terminal {
                    output: previous, ..
                }),
            ) = (tool.content.first_mut(), previous.content.first())
            {
                if output.is_empty() {
                    output.clone_from(previous);
                }
            } else {
                if tool.content.is_empty() {
                    tool.content = previous.content;
                }
                if tool.locations.is_empty() {
                    tool.locations = previous.locations;
                }
            }
        }
        _ => {}
    }
}

#[path = "session/output_timing_tests.rs"]
#[cfg(test)]
mod output_timing_tests;

#[path = "session/notifications.rs"]
mod notifications;
#[path = "session/provider.rs"]
mod provider;
#[path = "session/registration.rs"]
mod registration;
#[path = "session/stream.rs"]
mod stream;

#[cfg(test)]
mod access_tests {
    use super::*;

    fn requested() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("permissions".into(), ":read-only".into()),
            ("approvalPolicy".into(), "never".into()),
        ])
    }

    #[test]
    fn a_legacy_start_reply_overrides_requested_permissions_even_without_a_profile_field() {
        for profile in [None, Some(Value::Null)] {
            let mut selected = requested();
            let mut reply = json!({"sandbox":{"type":"dangerFullAccess"},"approvalPolicy":"never"});
            if let Some(profile) = profile {
                reply["activePermissionProfile"] = profile;
            }
            update_access(&mut selected, &reply, "sandbox");
            assert!(!selected.contains_key("permissions"));
            assert_eq!(selected["sandbox"], "danger-full-access");
            assert_eq!(selected["approvalPolicy"], "never");
        }
    }

    #[test]
    fn conflicting_or_missing_access_is_not_inherited_from_the_request() {
        for reply in [
            json!({}),
            json!({"activePermissionProfile":{"id":":read-only"},
                   "sandbox":{"type":"workspaceWrite"}}),
            json!({"sandbox":{"type":"unknown"}}),
        ] {
            let mut selected = requested();
            update_access(&mut selected, &reply, "sandbox");
            assert!(selected.is_empty());
        }
    }

    #[test]
    fn partial_settings_reports_replace_only_the_access_they_describe() {
        let mut selected = requested();
        update_access(
            &mut selected,
            &json!({"approvalPolicy":"on-request"}),
            "sandboxPolicy",
        );
        assert_eq!(selected["permissions"], ":read-only");
        update_access(
            &mut selected,
            &json!({"sandboxPolicy":{"type":"workspaceWrite"}}),
            "sandboxPolicy",
        );
        assert_eq!(selected["sandbox"], "workspace-write");
        assert!(!selected.contains_key("permissions"));
        update_access(
            &mut selected,
            &json!({"activePermissionProfile":{"id":"read-only"}}),
            "sandboxPolicy",
        );
        assert!(!selected.contains_key("sandbox"));
        assert_eq!(selected["permissions"], "read-only");
        assert_eq!(selected["approvalPolicy"], "on-request");
    }
}
