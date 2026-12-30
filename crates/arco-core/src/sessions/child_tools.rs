//! The child tools for agents that take them from a tool server. Arco answers on this computer
//! only, and every session has a token of its own that ends with it.
use super::child_access::Caller;
use super::child_manage::Starts;
use super::hosted_children::STARTING_CHILDREN;
use super::{
    Arc, ConfigOption, Core, Duration, HashMap, HashSet, ItemKind, Mutex, Result, Thread,
    ThreadSummary, ToolStatus, Weak, bad_request,
};
use arco_agent_api::children::{self, ComputerServer, ToolServer};
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::SocketAddr, sync::OnceLock};
use tokio::sync::{Semaphore, watch};

/// The path of the tool server on Arco's own address.
pub(crate) const PATH: &str = "/api/child-tools";
/// Clients of tool servers give up on a call, many after a minute.
pub(super) const LONGEST_WAIT: Duration = Duration::from_secs(45);
/// The tool call shows up in the conversation about when its request arrives.
const ROW_WAIT: Duration = Duration::from_millis(1500);
/// The revisions of the protocol in which these few messages are the same, the newest first.
const REVISIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub(super) fn protocol_revision(params: &Value) -> &'static str {
    let asked = params["protocolVersion"].as_str().unwrap_or_default();
    REVISIONS
        .into_iter()
        .find(|revision| *revision == asked)
        .unwrap_or("2025-06-18")
}

#[derive(Default)]
pub(crate) struct ChildTools {
    address: OnceLock<SocketAddr>,
    grants: Mutex<HashMap<String, Weak<Grant>>>,
    /// By agent, for the session that it prepares while the user writes a first message.
    drafts: Mutex<HashMap<String, Arc<Grant>>>,
    /// By conversation. Codex can keep one loaded, with the server it had, after Arco let go of it.
    kept: Mutex<HashMap<String, Arc<Grant>>>,
    /// The children that have yet to start.
    pub(super) starts: Starts,
}

/// Lets the agent of one session use the tools, for as long as the session lives.
pub(crate) struct Grant {
    token: String,
    url: String,
    pub(super) thread: OnceLock<String>,
    pub(super) relay: Mutex<Option<arco_agent_api::process::RelayProcess>>,
    starting: Arc<Semaphore>,
    /// The tool calls of the conversation that a request was matched with.
    rows: Mutex<HashSet<String>>,
}

impl Grant {
    fn computer_server(self: &Arc<Self>) -> ComputerServer {
        ComputerServer::new(
            ToolServer {
                url: self.url.clone(),
                token: self.token.clone(),
            },
            self.clone(),
        )
    }

    /// Names this session among the turns that Arco remembers calls by.
    fn key(&self) -> &str {
        &self.token[..8]
    }

    /// The tool call of the conversation that made a request. The child is shown on its row.
    async fn row(&self, thread: &Thread, tool: &str, arguments: &Value) -> String {
        let until = tokio::time::Instant::now() + ROW_WAIT;
        loop {
            let last = tokio::time::Instant::now() >= until;
            if let Some(row) = thread.open_call(tool, arguments, last, &self.rows) {
                return row;
            }
            if last {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut rows = self.rows.lock().unwrap();
        let id = format!("arco:child:{}:{}", self.key(), rows.len());
        rows.insert(id.clone());
        id
    }
}

/// Whether a conversation may start child sessions, and what lets the agent of its session do so.
#[derive(Clone, Default)]
pub(super) struct Allowance {
    pub(super) allowed: bool,
    /// None also if the agent has the tools already.
    grant: Option<Arc<Grant>>,
    pub(super) computer: Option<Arc<Grant>>,
}

impl Allowance {
    pub(super) fn offer<T>(&self, future: impl Future<Output = T>) -> impl Future<Output = T> {
        ToolServer::with_computer(
            self.computer.as_ref().map(|g| g.computer_server()),
            ToolServer::offer(self.server(), future),
        )
    }

    pub(super) fn server(&self) -> Option<ToolServer> {
        self.grant.as_ref().map(|grant| ToolServer {
            url: grant.url.clone(),
            token: grant.token.clone(),
        })
    }
}

impl ChildTools {
    /// The address that Arco listens on. Without one no agent gets the tools.
    pub(crate) fn listen(&self, address: SocketAddr) {
        let _ = self.address.set(address);
    }

    fn open(&self) -> Result<Option<Arc<Grant>>> {
        self.open_at(PATH)
    }

    fn open_at(&self, path: &'static str) -> Result<Option<Arc<Grant>>> {
        let Some(address) = self.address.get() else {
            return Ok(None);
        };
        let mut token = crate::home::secret(32)?;
        if path == crate::computer::PATH {
            token.insert_str(0, ToolServer::COMPUTER_PREFIX);
        }
        let grant = Arc::new(Grant {
            token,
            url: format!("http://{address}{path}"),
            thread: OnceLock::new(),
            relay: Mutex::default(),
            starting: Arc::new(Semaphore::new(STARTING_CHILDREN)),
            rows: Mutex::default(),
        });
        let mut grants = self.grants.lock().unwrap();
        // Sweep only at growth boundaries. Keeping a large number of live
        // sessions must not make every new grant scan all previous grants.
        if grants.len() == grants.capacity() {
            grants.retain(|_, grant| grant.strong_count() > 0);
            let reserve = grants.len() / 2 + 4;
            grants.reserve(reserve);
        }
        grants.insert(grant.token.clone(), Arc::downgrade(&grant));
        Ok(Some(grant))
    }

    fn draft(&self, agent: &str) -> Result<Option<Arc<Grant>>> {
        let mut drafts = self.drafts.lock().unwrap();
        if !drafts.contains_key(agent)
            && let Some(grant) = self.open()?
        {
            drafts.insert(agent.to_owned(), grant);
        }
        Ok(drafts.get(agent).cloned())
    }

    pub(crate) fn find(&self, token: &str) -> Option<Arc<Grant>> {
        self.grants.lock().unwrap().get(token)?.upgrade()
    }
}

/// Whether a call in the timeline shows the arguments of a request. `None` if it does not say.
fn shows(input: Option<&Value>, arguments: &Value) -> Option<bool> {
    let given = arguments.as_object()?;
    let input = input?;
    // Some agents wrap them.
    let nested = ["arguments", "args", "input"].map(|key| &input[key]);
    let shown = std::iter::once(input).chain(nested).find_map(|shown| {
        let shown = shown.as_object()?;
        given
            .keys()
            .any(|key| shown.contains_key(key))
            .then_some(shown)
    })?;
    let same = |(key, value): (&String, &Value)| shown.get(key).is_none_or(|own| own == value);
    Some(given.iter().all(same))
}

impl Thread {
    /// The running call of a tool that a request belongs to, among those that no request was
    /// matched with yet. The requests of one step can arrive in another order than the calls show,
    /// and before their calls do. So one that shows other arguments is taken only at the `last` try.
    fn open_call(
        &self,
        tool: &str,
        arguments: &Value,
        last: bool,
        taken: &Mutex<HashSet<String>>,
    ) -> Option<String> {
        let state = self.state.lock().unwrap();
        let names = |name: &str| children::tool_named(name) == Some(tool);
        let mut taken = taken.lock().unwrap();
        let calls = state.items[state.turn_start()..].iter().filter_map(|item| {
            let ItemKind::ToolCall(call) = &item.kind else {
                return None;
            };
            let open = matches!(call.status, ToolStatus::Pending | ToolStatus::InProgress);
            let named = call.name.as_deref().is_some_and(names) || names(&call.title);
            (open && named && !taken.contains(&call.call_id))
                .then(|| (&call.call_id, shows(call.input.as_ref(), arguments)))
        });
        let calls: Vec<_> = calls.collect();
        let call = calls
            .iter()
            .find(|(_, own)| *own == Some(true))
            .or_else(|| calls.iter().find(|(_, own)| own.is_none()))
            .or_else(|| calls.first().filter(|_| last))?;
        let call = call.0.clone();
        taken.insert(call.clone());
        Some(call)
    }
}

impl Core {
    /// Whether a conversation may start child sessions: as the user chose for it, and otherwise as
    /// the settings say for all.
    pub(crate) fn child_sessions(&self, options: &BTreeMap<String, String>) -> Result<bool> {
        let chosen = children::chosen(options)?;
        Ok(chosen.unwrap_or_else(|| self.home.settings_snapshot().child_sessions))
    }

    pub(crate) fn computer_draft(&self, agent: &str) -> Result<Option<ComputerServer>> {
        if crate::history::is_codex(agent) {
            return Ok(None);
        }
        Ok(self.new_computer()?.map(|g| g.computer_server()))
    }

    pub(super) fn new_computer(&self) -> Result<Option<Arc<Grant>>> {
        if !self.home.settings_snapshot().computer_use {
            return Ok(None);
        }
        self.computer_tools.open_at(crate::computer::PATH)
    }

    /// Every launch attempt gets its own credential, even if authentication
    /// needs a retry. Only the process that took the prompt may bind its grant.
    pub(super) async fn launch_with_tools<T>(
        &self,
        tools: &Allowance,
        start: impl Future<Output = Result<T>>,
    ) -> Result<(T, Option<Arc<Grant>>)> {
        let fresh = self.new_computer()?.map(|g| g.computer_server());
        let (result, selected) =
            ToolServer::launch(fresh, ToolServer::offer(tools.server(), start)).await;
        let grant = selected.and_then(|s| self.computer_tools.find(&s.server.token));
        Ok((result?, grant))
    }

    /// The tools for a session that an agent prepares before there is a conversation.
    pub(crate) fn tools_for_draft(
        &self,
        agent: &str,
        options: &BTreeMap<String, String>,
    ) -> Result<Option<ToolServer>> {
        if crate::history::is_codex(agent) || !self.child_sessions(options)? {
            return Ok(None);
        }
        let grant = self.child_tools.draft(agent)?;
        Ok(Allowance {
            allowed: true,
            grant,
            computer: None,
        }
        .server())
    }

    /// The tools for a conversation that starts now. It takes over what was prepared for it, and it
    /// keeps what holds for it now, also when the settings change later.
    pub(super) fn tools_for_start(
        &self,
        agent: &str,
        options: &mut BTreeMap<String, String>,
    ) -> Result<Allowance> {
        let allowed = self.child_sessions(options)?;
        children::decide(options, allowed);
        // Codex takes them as tools of its own.
        let grant = if !allowed || crate::history::is_codex(agent) {
            None
        } else {
            let prepared = self.child_tools.drafts.lock().unwrap().remove(agent);
            prepared.map_or_else(|| self.child_tools.open(), |grant| Ok(Some(grant)))?
        };
        Ok(Allowance {
            allowed,
            grant,
            computer: None,
        })
    }

    /// The tools for a conversation that is taken up again with these options.
    pub(super) async fn tools_for_resume(
        &self,
        thread: &ThreadSummary,
        options: &BTreeMap<String, String>,
    ) -> Result<Allowance> {
        // A child leaves new tasks to its parent.
        let allowed = thread.parent.is_none() && self.child_sessions(options)?;
        let kept = self
            .child_tools
            .kept
            .lock()
            .unwrap()
            .get(&thread.id)
            .cloned();
        let grant = match kept.filter(|_| allowed) {
            Some(grant) => Some(grant),
            None if allowed => self.missing_tools(thread).await?,
            None => None,
        };
        // Each attachment receives a fresh desktop credential. A released process
        // must never regain access just because the conversation is open again.
        let computer = self.new_computer()?;
        let tools = Allowance {
            allowed,
            grant,
            computer,
        };
        self.bind_tools(&tools, thread);
        Ok(tools)
    }

    /// The tools for a copy of a conversation. What the user chose for that one holds for the copy.
    pub(super) async fn tools_for_copy(&self, source: &ThreadSummary) -> Result<Allowance> {
        let options = self.home.saved_thread_options(&source.id);
        let allowed = self.child_sessions(&options)?;
        let grant = if allowed {
            self.missing_tools(source).await?
        } else {
            None
        };
        Ok(Allowance {
            allowed,
            grant,
            computer: self.new_computer()?,
        })
    }

    async fn missing_tools(&self, thread: &ThreadSummary) -> Result<Option<Arc<Grant>>> {
        if crate::history::is_codex(&thread.agent_id)
            && self
                .has_client_tool(thread, arco_proto::START_CHILD_TOOL)
                .await
        {
            return Ok(None);
        }
        self.child_tools.open()
    }

    /// Says which conversation the session belongs to that was given the tools.
    pub(super) fn bind_tools(&self, tools: &Allowance, thread: &ThreadSummary) {
        if let Some(grant) = &tools.computer {
            let _ = grant.thread.set(thread.id.clone());
        }
        let Some(grant) = &tools.grant else {
            return;
        };
        let _ = grant.thread.set(thread.id.clone());
        if crate::history::is_codex(&thread.agent_id) {
            let mut kept = self.child_tools.kept.lock().unwrap();
            kept.insert(thread.id.clone(), grant.clone());
        }
    }

    /// Shows whether a conversation with these options may start child sessions. Agents and the
    /// options kept from an earlier look at them only know that it can be chosen.
    pub(crate) fn show_child_sessions(
        &self,
        chosen: &BTreeMap<String, String>,
        options: &mut [ConfigOption],
    ) -> Result<()> {
        children::mark(options, self.child_sessions(chosen)?);
        Ok(())
    }

    /// Answers one message of an agent's client. `None` for a message that wants no answer.
    pub(crate) async fn answer_child_client(
        self: &Arc<Self>,
        grant: &Grant,
        message: Value,
        client: watch::Receiver<()>,
    ) -> Option<Value> {
        let id = message.get("id").filter(|id| !id.is_null())?.clone();
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "protocolVersion": protocol_revision(params),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": ToolServer::NAME, "version": env!("CARGO_PKG_VERSION")},
                "instructions": children::INSTRUCTIONS,
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let agents = format!(
                    "The agent to give the task to: {}. Leave it out for another session of your own kind.",
                    self.agent_names()
                );
                let mut tools = children::definitions(&agents);
                for tool in tools.as_array_mut().into_iter().flatten() {
                    // Claude Code otherwise has the model search for a tool before it can use it.
                    tool["_meta"] = json!({"anthropic/alwaysLoad": true});
                }
                Ok(json!({"tools": tools}))
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let called = self
                    .call_child_tool(grant, name, &params["arguments"], client)
                    .await;
                let (text, failed) = match called {
                    Ok(text) => (text, false),
                    Err(error) => (error.message, true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
            }
            method => Err(json!({"code": -32601, "message": format!("Unknown method {method}")})),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        })
    }

    async fn call_child_tool(
        self: &Arc<Self>,
        grant: &Grant,
        name: &str,
        arguments: &Value,
        client: watch::Receiver<()>,
    ) -> Result<String> {
        let tool = children::tool_named(name).ok_or_else(|| bad_request("Unknown child tool"))?;
        let gone = || bad_request("This conversation is no longer open in Arco");
        let id = grant.thread.get().ok_or_else(gone)?;
        let thread = self.sessions.get(id).ok_or_else(gone)?;
        let asked = tokio::time::Instant::now();
        let caller = Caller::running(&thread, grant.key(), LONGEST_WAIT)?.over(client);
        let row = grant.row(&thread, tool, arguments).await;
        let call = children::call(tool, Some(&row), arguments)?;
        let parent = thread.state.lock().unwrap().summary.clone();
        let starting = grant.starting.clone();
        let called = self.child_call(&caller, parent, starting, call).await?;
        called.answer(&caller, asked).await
    }
}
