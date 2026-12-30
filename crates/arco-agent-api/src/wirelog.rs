use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{File, OpenOptions},
    io::{self, Write},
    mem::size_of,
    path::Path,
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use arco_proto::{RawDirection, RawEntry};
use serde_json::Value;

struct LogState {
    entries: VecDeque<RawEntry>,
    next: u64,
    bytes: usize,
    file: Option<File>,
    file_error: Option<String>,
}

pub struct WireLog {
    id: u64,
    max_bytes: usize,
    state: Mutex<LogState>,
    filter: fn(&str) -> bool,
    prefix: Vec<RawEntry>,
    routing: Option<Mutex<Routing>>,
}

pub struct WireLogPage {
    pub entries: Vec<RawEntry>,
    pub cursor: String,
    pub append: bool,
    pub retained: usize,
}

#[derive(Default)]
struct Routing {
    prefix: Vec<RawEntry>,
    sessions: HashMap<String, Weak<WireLog>>,
    unclaimed: HashMap<String, Arc<WireLog>>,
    early: VecDeque<(String, RawEntry)>,
    sent: HashMap<String, Route>,
    received: HashMap<String, Route>,
    private_config_reads: HashSet<u64>,
}

enum Route {
    Handshake,
    Create(RawEntry),
    Session(String),
}

impl Default for WireLog {
    fn default() -> Self {
        Self::new(4 * 1024 * 1024)
    }
}

impl WireLog {
    pub fn new(max_bytes: usize) -> Self {
        Self::build(max_bytes, None)
    }

    pub fn with_file(max_bytes: usize, path: impl AsRef<Path>) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self::build(max_bytes, Some(file)))
    }

    fn build(max_bytes: usize, file: Option<File>) -> Self {
        static NEXT_LOG: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT_LOG.fetch_add(1, Ordering::Relaxed),
            max_bytes,
            filter: |_| true,
            prefix: Vec::new(),
            routing: None,
            state: Mutex::new(LogState {
                entries: VecDeque::new(),
                next: 0,
                bytes: 0,
                file,
                file_error: None,
            }),
        }
    }

    pub fn with_filter(mut self, filter: fn(&str) -> bool) -> Self {
        self.filter = filter;
        self
    }

    pub fn multiplexed(mut self) -> Self {
        self.routing = Some(Mutex::new(Routing::default()));
        self
    }

    pub fn session(&self, id: &str) -> Arc<Self> {
        let routing = self.routing.as_ref().expect("multiplexed wire log");
        let mut routing = routing.lock().unwrap();
        routing.sessions.retain(|_, log| log.strong_count() > 0);
        if let Some(log) = routing.sessions.get(id).and_then(Weak::upgrade) {
            return log;
        }
        let log = routing.unclaimed.remove(id).unwrap_or_else(|| {
            Arc::new(Self {
                prefix: routing.prefix.clone(),
                ..Self::new(self.max_bytes)
            })
        });
        routing.sessions.insert(id.to_owned(), Arc::downgrade(&log));
        log
    }

    pub fn snapshot(&self) -> Vec<RawEntry> {
        let state = self.state.lock().unwrap();
        self.prefix.iter().chain(&state.entries).cloned().collect()
    }

    /// Returns an incremental page when the cursor still describes this live ring.
    pub fn read_page(&self, cursor: Option<&str>, limit: usize) -> WireLogPage {
        static EPOCH: LazyLock<u128> = LazyLock::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        });
        let key = format!("{:x}-{:x}:", *EPOCH, self.id);
        let state = self.state.lock().unwrap();
        let oldest = state.next - state.entries.len() as u64;
        let since = cursor
            .and_then(|value| value.strip_prefix(&key)?.parse::<u64>().ok())
            .filter(|&from| {
                from >= oldest && from <= state.next && state.next - from <= limit as u64
            });
        let entries = if let Some(from) = since {
            state
                .entries
                .range((from - oldest) as usize..)
                .cloned()
                .collect()
        } else {
            self.prefix.iter().chain(&state.entries).cloned().collect()
        };
        WireLogPage {
            entries,
            cursor: format!("{key}{}", state.next),
            append: since.is_some(),
            retained: self.prefix.len() + state.entries.len(),
        }
    }

    pub fn file_error(&self) -> Option<String> {
        self.state.lock().unwrap().file_error.clone()
    }

    pub fn record(&self, direction: RawDirection, text: String) {
        self.record_line(direction, text);
    }

    pub(crate) fn record_line(
        &self,
        direction: RawDirection,
        text: impl AsRef<str> + Into<String>,
    ) {
        if !(self.filter)(text.as_ref()) {
            return;
        }
        if direction == RawDirection::Received
            && text.as_ref().len().saturating_add(size_of::<RawEntry>()) > self.max_bytes
            && self.routing.is_none()
            && self.state.lock().unwrap().file.is_none()
        {
            return;
        }
        let mut text = text.into();
        text.shrink_to_fit();
        let mut entry = RawEntry {
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
            direction,
            text,
        };
        hide_tool_servers(&mut entry);
        if let Some(routing) = &self.routing {
            let mut routing = routing.lock().unwrap();
            routing.redact_config_reply(&mut entry);
            routing.record(&entry, self.max_bytes);
        }
        self.push(entry);
    }

    fn push(&self, entry: RawEntry) {
        let mut state = self.state.lock().unwrap();
        if let Some(file) = state.file.as_mut()
            && let Err(error) = append(file, &entry)
        {
            state.file_error = Some(error.to_string());
            state.file = None;
        }

        let bytes = entry_size(&entry);
        if bytes > self.max_bytes {
            return;
        }
        while state.bytes > self.max_bytes - bytes {
            let oldest = state.entries.pop_front().unwrap();
            state.bytes -= entry_size(&oldest);
        }
        state.bytes += bytes;
        state.entries.push_back(entry);
        state.next += 1;
    }
}

/// A launcher can echo its configuration in an error. Keep the JSON and IDs
/// needed for routing intact, and replace the credential in place.
pub(crate) fn redact_computer_token(text: &mut String) {
    use crate::children::ToolServer;
    const MASK: &str = "****************************************************************";
    let mut at = 0;
    while let Some(index) = text[at..].find(ToolServer::COMPUTER_PREFIX) {
        at += index + ToolServer::COMPUTER_PREFIX.len();
        let end = at + MASK.len();
        if text
            .get(at..end)
            .is_some_and(|v| v.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            text.replace_range(at..end, MASK);
            at = end;
        }
    }
}

/// Agents receive tool servers together with the tokens for them.
fn hide_tool_servers(entry: &mut RawEntry) {
    redact_computer_token(&mut entry.text);
    if entry.direction != RawDirection::Sent {
        return;
    }
    let names = |mark: &str| entry.text.contains(mark);
    if !(names("\"mcpServers\":[{") || names("\"mcp_servers.")) {
        return;
    }
    let Ok(mut message) = serde_json::from_str::<Value>(&entry.text) else {
        return;
    };
    let Some(params) = message["params"].as_object_mut() else {
        return;
    };
    let mut hidden = false;
    for key in ["mcpServers", "config"] {
        if let Some(servers) = params.get_mut(key) {
            *servers = "<redacted>".into();
            hidden = true;
        }
    }
    if hidden {
        entry.text = message.to_string();
    }
}

// Only notifications may bypass request/reply correlation. Extra fields (including
// any id), escaped identifiers and other envelope shapes take the general path.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Notification<'a> {
    #[serde(rename = "jsonrpc")]
    _version: Option<&'a str>,
    method: &'a str,
    #[serde(borrow)]
    params: NotificationTarget<'a>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationTarget<'a> {
    session_id: Option<&'a str>,
    thread_id: Option<&'a str>,
}

impl Routing {
    fn redact_config_reply(&mut self, entry: &mut RawEntry) {
        let sent = match entry.direction {
            RawDirection::Sent if entry.text.contains("\"config/read\"") => true,
            RawDirection::Received if !self.private_config_reads.is_empty() => false,
            _ => return,
        };
        let Ok(message) = serde_json::from_str::<Value>(&entry.text) else {
            return;
        };
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        if sent {
            if message["method"] == "config/read" {
                self.private_config_reads.insert(id);
            }
        } else if message.get("method").is_none() && self.private_config_reads.remove(&id) {
            entry.text = serde_json::json!({ "id": id, "redacted": true }).to_string();
        }
    }

    fn record(&mut self, entry: &RawEntry, max_bytes: usize) {
        let sent = match entry.direction {
            RawDirection::Spawn => {
                self.prefix.push(entry.clone());
                return;
            }
            RawDirection::Sent => true,
            RawDirection::Received => false,
            RawDirection::Stderr => return,
        };
        if !sent
            && let Ok(update) = serde_json::from_str::<Notification>(&entry.text)
            && matches!(
                update.method,
                "session/update"
                    | "item/agentMessage/delta"
                    | "item/reasoning/textDelta"
                    | "item/reasoning/summaryTextDelta"
                    | "item/commandExecution/outputDelta"
            )
            && let Some(id) = update.params.session_id.or(update.params.thread_id)
        {
            if !self.push(id, entry) {
                self.buffer_early(id, entry);
            }
            return;
        }
        let Ok(message) = serde_json::from_str::<Value>(&entry.text) else {
            return;
        };
        let id = message.get("id").map(Value::to_string);
        if let Some(method) = message["method"].as_str() {
            let route = self.route_request(sent, method, &message["params"], entry);
            if let (Some(id), Some(route)) = (id, route) {
                let pending = if sent {
                    &mut self.sent
                } else {
                    &mut self.received
                };
                if pending.len() < 512 {
                    pending.insert(id, route);
                }
            }
        } else if let Some(id) = id {
            let pending = if sent {
                &mut self.received
            } else {
                &mut self.sent
            };
            match pending.remove(&id) {
                Some(Route::Handshake) => self.prefix.push(entry.clone()),
                Some(Route::Session(session)) => {
                    self.push(&session, entry);
                }
                Some(Route::Create(request)) => {
                    self.attach_created_log(request, &message["result"], entry, max_bytes);
                }
                None => {}
            }
        }
    }

    fn route_request(
        &mut self,
        sent: bool,
        method: &str,
        params: &Value,
        entry: &RawEntry,
    ) -> Option<Route> {
        match method {
            "initialize" | "initialized" if sent => {
                self.prefix.push(entry.clone());
                Some(Route::Handshake)
            }
            "thread/start" | "session/new" if sent => Some(Route::Create(entry.clone())),
            // An ephemeral fork names the parent in its request and returns private child
            // metadata. Neither belongs in the parent's raw transcript.
            "thread/fork" if sent && params["ephemeral"] == true => None,
            "thread/read" | "thread/turns/list" | "thread/items/list" => None,
            _ => session_id(params).and_then(|session| {
                if self.push(session, entry) {
                    return Some(Route::Session(session.to_owned()));
                }
                if !sent {
                    self.buffer_early(session, entry);
                }
                None
            }),
        }
    }

    fn buffer_early(&mut self, session: &str, entry: &RawEntry) {
        if entry_size(entry) <= 16 * 1024
            && self
                .sent
                .values()
                .any(|route| matches!(route, Route::Create(_)))
        {
            if self.early.len() == 64 {
                self.early.pop_front();
            }
            self.early.push_back((session.to_owned(), entry.clone()));
        }
    }

    fn attach_created_log(
        &mut self,
        request: RawEntry,
        result: &Value,
        entry: &RawEntry,
        max_bytes: usize,
    ) {
        if let Some(session) = session_id(result) {
            if self.unclaimed.len() >= 8 {
                self.unclaimed.clear();
            }
            let log = Arc::new(WireLog {
                prefix: self.prefix.clone(),
                ..WireLog::new(max_bytes)
            });
            log.push(request);
            // Each buffered entry is visited once. Move matching payloads into the log.
            for _ in 0..self.early.len() {
                let (owner, early) = self.early.pop_front().unwrap();
                if owner == session {
                    log.push(early);
                } else {
                    self.early.push_back((owner, early));
                }
            }
            log.push(entry.clone());
            self.unclaimed.insert(session.to_owned(), log);
        }
        if !self
            .sent
            .values()
            .any(|route| matches!(route, Route::Create(_)))
        {
            self.early.clear();
        }
    }

    fn push(&self, id: &str, entry: &RawEntry) -> bool {
        if let Some(log) = self.sessions.get(id).and_then(Weak::upgrade) {
            log.push(entry.clone());
        } else if let Some(log) = self.unclaimed.get(id) {
            log.push(entry.clone());
        } else {
            return false;
        }
        true
    }
}

fn session_id(value: &Value) -> Option<&str> {
    value["sessionId"]
        .as_str()
        .or_else(|| value["threadId"].as_str())
        .or_else(|| value["thread"]["id"].as_str())
}

fn entry_size(entry: &RawEntry) -> usize {
    size_of::<RawEntry>() + entry.text.capacity()
}

fn append(file: &mut File, entry: &RawEntry) -> io::Result<()> {
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    file.write_all(&line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routed_deltas_keep_request_correlation_and_session_isolation() {
        let log = WireLog::default().multiplexed();
        let first = log.session("first");
        let second = log.session("second");
        let mut message = json!({"method":"session/update","params":{
            "sessionId":"first","threadId":"second","update":{"id":12,"text":"中文"}}});
        log.record(RawDirection::Received, message.to_string());
        message["id"] = json!(3);
        log.record(RawDirection::Received, message.to_string());
        log.record(RawDirection::Sent, json!({"id":3,"result":{}}).to_string());
        assert_eq!(first.snapshot(), log.snapshot());
        assert!(second.snapshot().is_empty());
        log.record(
            RawDirection::Received,
            json!({"method":"item/agentMessage/delta",
            "params":{"threadId":"second","delta":"more"}})
            .to_string(),
        );
        assert_eq!(second.snapshot().len(), 1);
        assert_eq!(first.snapshot().len(), 3);
    }

    #[test]
    fn scoped_prefix_survives_rollover_and_unrelated_calls() {
        let log = WireLog::new(512).multiplexed();
        log.record(RawDirection::Spawn, "spawn".into());
        log.record(
            RawDirection::Sent,
            json!({"id": 1, "method": "initialize"}).to_string(),
        );
        log.record(
            RawDirection::Received,
            json!({"id": 1, "result": {"protocolVersion": 1}}).to_string(),
        );
        let session = log.session("first");
        for index in 0..50 {
            log.record(
                RawDirection::Received,
                json!({
                    "method": "session/update", "params": {"sessionId": "first", "marker": index}
                })
                .to_string(),
            );
            log.record(
                RawDirection::Received,
                json!({
                    "method": "session/update", "params": {"sessionId": "second", "secret": index}
                })
                .to_string(),
            );
        }
        let entries = session.snapshot();
        assert_eq!(entries[0].direction, RawDirection::Spawn);
        assert!(entries[1].text.contains("initialize"));
        assert!(entries[2].text.contains("protocolVersion"));
        assert!(entries.last().unwrap().text.contains("\"marker\":49"));
        assert!(entries
            .iter()
            .all(|entry| !entry.text.contains("\"marker\":0") && !entry.text.contains("second")));
        assert!(
            log.snapshot()
                .iter()
                .all(|entry| entry.direction != RawDirection::Spawn)
        );
    }

    #[test]
    fn new_session_captures_early_updates_only_for_its_id() {
        let log = WireLog::default().multiplexed();
        log.record(
            RawDirection::Sent,
            json!({"id": 1, "method": "session/new"}).to_string(),
        );
        for session_id in ["other", "created"] {
            log.record(
                RawDirection::Received,
                json!({
                    "method": "session/update", "params": {"sessionId": session_id}
                })
                .to_string(),
            );
        }
        log.record(
            RawDirection::Received,
            json!({"id": 1, "result": {"sessionId": "created"}}).to_string(),
        );
        let entries = log.session("created").snapshot();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].text.contains("session/new"));
        assert!(entries[1].text.contains("session/update") && entries[1].text.contains("created"));
        assert!(entries[2].text.contains("result"));
    }

    #[test]
    fn tokens_of_tool_servers_stay_out_of_every_log() {
        let log = WireLog::default().multiplexed();
        let new = r#"{"id":1,"method":"session/new","params":{"cwd":"C:/p","mcpServers":[{"name":"arco","headers":[{"name":"Authorization","value":"Bearer private"}]}]}}"#;
        log.record(RawDirection::Sent, new.into());
        let reply = r#"{"id":1,"result":{"sessionId":"one"}}"#;
        log.record(RawDirection::Received, reply.into());
        let session = log.session("one").snapshot();
        assert_eq!(session.len(), 2);
        for entry in log.snapshot().iter().chain(&session) {
            assert!(!entry.text.contains("private"), "{}", entry.text);
        }
        assert!(session[0].text.contains("C:/p"));
        let resume = r#"{"id":3,"method":"thread/resume","params":{"threadId":"one","config":{"mcp_servers.arco":{"http_headers":{"Authorization":"Bearer private"}}}}}"#;
        log.record(RawDirection::Sent, resume.into());
        let resumed = &log.snapshot().pop().unwrap().text;
        assert!(resumed.contains("thread/resume") && !resumed.contains("private"));
        let none = r#"{"id":2,"method":"session/new","params":{"mcpServers":[]}}"#;
        log.record(RawDirection::Sent, none.into());
        assert_eq!(log.snapshot().last().unwrap().text, none);
    }

    #[test]
    fn computer_credentials_are_hidden_in_launcher_diagnostics() {
        let log = WireLog::default();
        let token = format!("arco_cu_{}", "abc0".repeat(16));
        for direction in [RawDirection::Stderr, RawDirection::Received] {
            log.record(
                direction,
                format!("Bearer {token} ARCO_COMPUTER_TOKEN={token}"),
            );
        }
        for e in log.snapshot() {
            assert!(!e.text.contains(&token));
            assert!(e.text.contains("ARCO_COMPUTER_TOKEN="));
        }
        let error = crate::AgentError::new(arco_proto::rpc::ErrorCode::Internal, token.clone());
        assert!(!error.message.contains(&token));
    }

    #[test]
    fn config_replies_are_redacted_from_the_process_log() {
        let log = WireLog::default().multiplexed();
        log.record(
            RawDirection::Sent,
            r#"{"id":5,"method":"config/read","params":{}}"#.into(),
        );
        log.record(
            RawDirection::Received,
            r#"{"id":6,"result":{"version":"safe"}}"#.into(),
        );
        log.record(
            RawDirection::Received,
            r#"{"id":5,"result":{"config":{"base_url":"https://user:secret@example.com"}}}"#.into(),
        );
        let entries = log.snapshot();
        assert!(entries[1].text.contains("safe"));
        assert_eq!(entries[2].text, r#"{"id":5,"redacted":true}"#);
    }

    #[test]
    fn raw_page_copies_only_unseen_entries_and_resets_an_evicted_cursor() {
        let log = WireLog::new((size_of::<RawEntry>() + 1) * 2);
        log.record(RawDirection::Sent, "a".into());
        let first = log.read_page(None, 2);
        assert_eq!(first.entries.len(), 1);
        assert!(!first.append);
        log.record(RawDirection::Received, "b".into());
        let next = log.read_page(Some(&first.cursor), 2);
        assert!(next.append);
        assert_eq!(
            next.entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["b"]
        );
        assert!(log.read_page(Some(&next.cursor), 2).entries.is_empty());
        log.record(RawDirection::Received, "c".into());
        let advanced = log.read_page(Some(&next.cursor), 2);
        assert_eq!(advanced.retained, 2);
        assert!(advanced.append);
        for text in ["d", "e"] {
            log.record(RawDirection::Received, text.into());
        }
        let reset = log.read_page(Some(&next.cursor), 2);
        assert!(!reset.append);
        assert_eq!(
            reset
                .entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["d", "e"]
        );
        assert!(!WireLog::new(4096).read_page(Some(&next.cursor), 2).append);
    }
}
