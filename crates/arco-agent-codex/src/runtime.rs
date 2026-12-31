use super::*;
use arco_agent_api::children::ToolServer;
mod children;
pub(crate) use children::{
    Child, agent_path, child_input, reported_effort, reported_status, task_name,
};

impl App {
    pub(super) async fn start(mut spawn: SpawnSpec) -> Result<Arc<Self>> {
        // This per-agent override belongs to Arco. Do not pass it to the CLI.
        let manual_models = spawn
            .env
            .remove(std::ffi::OsStr::new("ARCO_CODEX_MODELS"))
            .and_then(|v| v.into_string().ok())
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| valid_model_id(s))
            .take(32)
            .map(str::to_owned)
            .collect();
        spawn.args.insert(0, "app-server".into());
        // Arco owns desktop and browser control. Keep these overrides local to its app-server.
        for key in [
            "features.computer_use",
            "features.browser_use",
            "plugins.computer-use@openai-bundled.enabled",
            "plugins.unified-computer-use@openai-bundled.enabled",
            "plugins.browser@openai-bundled.enabled",
            "plugins.chrome@openai-bundled.enabled",
        ] {
            spawn
                .args
                .extend(["-c".into(), format!("{key}=false").into()]);
        }
        let log = WireLog::default().multiplexed().with_filter(|text| {
            if !text.contains("\"userCode\"") && !text.contains("\"authUrl\"") {
                return true;
            }
            let login_response = serde_json::from_str::<Value>(text)
                .ok()
                .is_some_and(|message| {
                    let result = &message["result"];
                    result.get("authUrl").is_some() || result.get("userCode").is_some()
                });
            !login_response
        });
        let (process, stdout) = Process::start(spawn, Arc::new(log))
            .await
            .map_err(|error| unavailable(format!("Could not start Codex: {error}")))?;
        let (peer, incoming) = Peer::new_ordered(process, stdout, Version::Bare);
        static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(1);
        let app = Arc::new(Self {
            runtime_id: NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed),
            peer,
            manual_models,
            prepared_models: AsyncMutex::default(),
            version: OnceLock::new(),
            state: Mutex::default(),
            side_requests: Arc::new(tokio::sync::Semaphore::new(16)),
        });
        tokio::spawn(Self::dispatch(Arc::downgrade(&app), incoming));
        Self::initialize_app(app).await
    }

    async fn initialize_app(app: Arc<App>) -> Result<Arc<Self>> {
        let result = app.call("initialize", json!({
            "clientInfo": {"name": "arco", "title": "Arco", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true},
        })).await;
        let result = match result {
            Ok(result) => result,
            Err(mut error) => {
                error.message.push_str(&app.peer.exit_detail().await);
                return Err(error);
            }
        };
        if let Err(error) = app.peer.notify("initialized", None).await {
            let mut error = transport_error(error);
            error.message.push_str(&app.peer.exit_detail().await);
            return Err(error);
        }
        let version = result["userAgent"]
            .as_str()
            .and_then(|agent| agent.split_whitespace().next()?.split_once('/'))
            .map(|(_, version)| version.to_owned());
        if let Some(version) = version {
            let _ = app.version.set(version);
        }
        Ok(app)
    }

    pub(super) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        call(&self.peer, method, params).await
    }

    pub(super) async fn resume(&self, thread_id: &str, restore_archived: bool) -> Result<Value> {
        let mut params = json!({
            "threadId": thread_id,
            "excludeTurns": true,
            "initialTurnsPage": {"limit": 1, "itemsView": "notLoaded"}
        });
        offer_tools(&mut params);
        let resume = || self.call("thread/resume", params.clone());
        match resume().await {
            Err(error)
                if restore_archived
                    && error
                        .message
                        .strip_prefix("JSON-RPC error -32600: session ")
                        .and_then(|message| message.split_once(" is archived."))
                        .is_some_and(|(id, _)| id == thread_id) =>
            {
                self.call("thread/unarchive", json!({"threadId": thread_id}))
                    .await
                    .map_err(|restore_error| AgentError::new(error.code, restore_error.message))?;
                resume().await
            }
            result => result,
        }
    }

    pub(super) async fn call_ordered(
        &self,
        method: &str,
        params: Value,
        receive: impl FnOnce(&std::result::Result<Value, jsonrpc::Error>) + Send + 'static,
    ) -> Result<Value> {
        let unconfirmed = || {
            AgentError::new(
                ErrorCode::DeliveryUnknown,
                format!(
                    "Codex did not confirm {method}. Check the thread history before sending again."
                ),
            )
        };
        tokio::time::timeout(
            TIMEOUT,
            self.peer.request_with(method, Some(params), receive),
        )
        .await
        .map_err(|_| unconfirmed())?
        .map_err(|error| match error {
            jsonrpc::Error::Unconfirmed => unconfirmed(),
            error => transport_error(error),
        })
    }

    pub(super) fn live(&self, id: &str) -> Option<Arc<Live>> {
        self.state
            .lock()
            .unwrap()
            .threads
            .get(id)
            .and_then(Weak::upgrade)
    }

    /// Without a turnId Codex pages across the conversation. Stop as soon as the
    /// last user item is found, even when the last turn only contains tool output.
    pub(super) async fn latest_user_message(&self, thread_id: &str) -> Result<Option<String>> {
        let mut params =
            json!({"threadId":thread_id,"sortDirection":"desc","limit":32,"deferImages":true});
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = match self.call("thread/items/list", params.clone()).await {
                Ok(page) => page,
                Err(error)
                    if matches!(error.code, ErrorCode::BadRequest | ErrorCode::NotResumable) =>
                {
                    // Older servers require a turn ID. Never relax the freshness check.
                    return Ok(self
                        .transcript(thread_id)
                        .await?
                        .items
                        .into_iter()
                        .rev()
                        .find(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
                        .map(|item| item.id));
                }
                Err(error) => return Err(error),
            };
            if let Some(id) = newest_user_on_page(&page)? {
                return Ok(Some(id.to_owned()));
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                return Ok(None);
            };
            if cursor.is_empty() || !seen.insert(cursor.to_owned()) {
                return Err(unavailable("Codex repeated its history cursor"));
            }
            params["cursor"] = json!(cursor);
        }
    }

    pub(super) async fn transcript(&self, thread_id: &str) -> Result<Transcript> {
        let turns = catalog::pages(self, "thread/turns/list", json!({
            "threadId": thread_id, "itemsView": "notLoaded", "sortDirection": "asc", "limit": 64,
        })).await?;
        let mut transcript = Transcript::default();
        // A single stream of pages preserves the recorded times while avoiding
        // one RPC per turn. Keep the original per-turn path for older servers.
        let mut grouped = if turns.len() > 1 {
            match self.thread_items(thread_id, &turns).await {
                Ok(items) => Some(items),
                Err(e) if e.code == ErrorCode::BadRequest => None,
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        for turn in turns {
            let Some(turn_id) = turn["id"].as_str() else {
                continue;
            };
            if let Some(by_turn) = &mut grouped {
                if let Some(items) = by_turn.remove(turn_id) {
                    transcript.items.extend(items);
                }
            } else {
                let entries = catalog::pages(
                self,
                "thread/items/list",
                json!({
                    "threadId": thread_id, "turnId": turn_id, "sortDirection": "asc", "limit": 100,
                }),
            )
            .await?;
                for entry in entries {
                    if let Some(item) = listed_item(&entry, turn_id) {
                        transcript.items.push(item);
                    }
                }
            }
            if let Some(end) = mapping::turn_end(&turn, None) {
                transcript.items.push(end);
            }
        }
        Ok(transcript)
    }

    async fn thread_items(
        &self,
        thread_id: &str,
        turns: &[Value],
    ) -> Result<HashMap<String, Vec<arco_agent_api::ItemDraft>>> {
        let mut items: HashMap<_, Vec<_>> = turns
            .iter()
            .filter_map(|t| t["id"].as_str())
            .map(|id| (id.to_owned(), Vec::new()))
            .collect();
        let mut params = json!({"threadId":thread_id,"sortDirection":"asc","limit":100});
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = self.call("thread/items/list", params.clone()).await?;
            for entry in page["data"]
                .as_array()
                .ok_or_else(|| unavailable("Missing Codex history items"))?
            {
                let id = entry["turnId"]
                    .as_str()
                    .ok_or_else(|| bad_request("Missing turn ID"))?;
                let turn = items
                    .get_mut(id)
                    .ok_or_else(|| bad_request("History changed while loading items"))?;
                if let Some(item) = listed_item(entry, id) {
                    turn.push(item);
                }
            }
            let Some(cursor) = page["nextCursor"].as_str() else {
                return Ok(items);
            };
            if cursor.is_empty() || !seen.insert(cursor.to_owned()) {
                return Err(unavailable("Codex repeated its history cursor"));
            }
            params["cursor"] = json!(cursor);
        }
    }

    pub(super) async fn requirements(&self) -> Value {
        self.call("configRequirements/read", json!({}))
            .await
            .map(|mut response| response["requirements"].take())
            .unwrap_or_default()
    }

    pub(super) async fn refresh_limits(&self) -> Option<(Vec<RateLimit>, i64)> {
        let revision = self.state.lock().unwrap().limits_revision;
        let mut response = self.call("account/rateLimits/read", json!({})).await.ok()?;
        let response = response.as_object_mut()?;
        let buckets = match response.remove("rateLimitsByLimitId") {
            Some(Value::Object(buckets)) if !buckets.is_empty() => buckets.into_iter().collect(),
            _ => {
                let bucket = response.remove("rateLimits")?;
                [(mapping::limit_id(&bucket), bucket)].into()
            }
        };
        let limits = mapping::rate_limits(&buckets);
        let mut state = self.state.lock().unwrap();
        if limits.is_empty() || state.closed || state.limits_revision != revision {
            return None;
        }
        let observed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        state.limits = buckets;
        Self::publish_limits(&state, &limits);
        Some((limits, observed_at))
    }

    pub(super) fn publish_limits(state: &AppState, limits: &[RateLimit]) {
        for live in state.threads.values().filter_map(Weak::upgrade) {
            live.limits(limits);
        }
    }

    pub(super) fn close(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.logins.clear();
        for live in state.threads.drain().filter_map(|(_, live)| live.upgrade()) {
            live.close(error.clone());
        }
        for (_, child) in state.children.drain() {
            child.stream.close(error.clone());
        }
        let sides = std::mem::take(&mut state.side_threads);
        for (_, release) in state.side_closures.drain() {
            release.closed.send_replace(true);
        }
        drop(state);
        for side in sides.values().filter_map(Weak::upgrade) {
            side.closed(error.clone());
        }
    }

    pub(super) async fn dispatch(app: Weak<Self>, mut incoming: jsonrpc::IncomingMessages) {
        while let Some(message) = incoming.recv().await {
            let Some(app) = app.upgrade() else { return };
            match message {
                Incoming::Response { id, envelope } => app.peer.complete(id, envelope),
                Incoming::Notification { method, .. } if method == "thread/reverted" => {}
                Incoming::Notification { method, params } => {
                    if let Some(flow) = app.notification(method, params.unwrap_or_default()) {
                        // No session or registry lock is held across this wait.
                        flow.wait_for_room().await;
                    }
                }
                Incoming::Request { id, method, params } => {
                    let params = params.unwrap_or_default();
                    if Self::dispatch_request(&app, params, id, method).await {
                        continue;
                    }
                }
            }
        }
        Self::close_sessions(app).await
    }

    fn notification(
        self: &Arc<Self>,
        method: String,
        params: Value,
    ) -> Option<Arc<arco_agent_api::EventFlow>> {
        let mut state = self.state.lock().unwrap();
        if (method == "thread/closed"
            || (method == "thread/status/changed" && params["status"]["type"] == "notLoaded"))
            && let Some(id) = params["threadId"].as_str()
            && let Some(release) = state.side_closures.remove(id)
        {
            release.closed.send_replace(true);
        } else if method == "turn/completed"
            && let Some(id) = params["threadId"].as_str()
            && let Some(release) = state.side_closures.get_mut(id)
        {
            release.pending.take();
            if release.closed.receiver_count() == 0 {
                state.side_closures.remove(id);
            }
        }
        if let Some(side) = params["threadId"]
            .as_str()
            .and_then(|id| state.side_threads.get(id).and_then(Weak::upgrade))
        {
            drop(state);
            side.notification(&method, &params);
            return None;
        }
        state.observe_child(&method, &params);
        if method == "account/rateLimits/updated" {
            Self::update_limits(&params, &mut state);
        } else if method == "account/login/completed" {
            state.login_ended(&params);
        } else if method == "account/updated" {
            if !params["threadId"].is_null() {
                return None;
            }
            state.account_revision += 1;
            state.limits_revision += 1;
            state.limits.clear();
            Self::publish_limits(&state, &[]);
            let app = Arc::clone(self);
            tokio::spawn(async move {
                let _ = app.refresh_limits().await;
            });
        } else if let Some(id) = params["threadId"].as_str() {
            let live = state.threads.get(id).and_then(Weak::upgrade);
            if method == "thread/closed"
                || (method == "thread/status/changed" && params["status"]["type"] == "notLoaded")
            {
                if live.as_ref().is_some_and(|live| live.resuming()) {
                    return None;
                }
                state.threads.remove(id);
                if let Some(live) = live {
                    live.close(Some(
                        "Codex unloaded the thread. Check its last result before continuing."
                            .into(),
                    ));
                }
            } else if let Some(live) = live {
                live.notification(&method, &params);
                return live.congested();
            } else if let Some(child) = state.child_stream(id, &method) {
                child.notification(&method, &params);
                return child.congested();
            }
        } else if mapping::global_notice(&method) {
            for live in state.threads.values().filter_map(Weak::upgrade) {
                live.notification(&method, &params);
            }
        }
        None
    }

    async fn dispatch_request(
        app: &Arc<App>,
        params: Value,
        id: arco_agent_api::jsonrpc::Id,
        method: String,
    ) -> bool {
        let (side, live, child) = {
            let state = app.state.lock().unwrap();
            params["threadId"]
                .as_str()
                .map_or((false, None, None), |thread_id| {
                    (
                        state.side_threads.contains_key(thread_id),
                        state.threads.get(thread_id).and_then(Weak::upgrade),
                        state.asking_child(thread_id),
                    )
                })
        };
        if side {
            app.deny_side_request(id, &method).await;
            return true;
        }
        let supported = match (live, child) {
            (Some(live), _) => live.request(id.clone(), &method, &params).await,
            (None, Some(child)) => app.ask(&child, id.clone(), &method, &params).await,
            (None, None) => false,
        };
        if !supported {
            app.refuse(id).await;
        }
        false
    }

    pub(crate) async fn refuse(&self, id: arco_agent_api::jsonrpc::Id) {
        let error = RemoteError {
            code: -32601,
            message: "Unsupported Codex server request or unattached thread".into(),
            data: None,
        };
        let _ = self.peer.respond(id, Err(error)).await;
    }

    async fn close_sessions(app: Weak<Self>) {
        if let Some(app) = app.upgrade() {
            app.peer.finish_incoming();
            let status = tokio::time::timeout(Duration::from_millis(300), app.peer.wait()).await;
            app.close(Some(match status {
                Ok(Ok(status)) => format!("Codex app-server exited ({status})"),
                _ => "Codex app-server connection closed".into(),
            }));
            let _ = app.peer.kill().await;
        }
    }

    fn update_limits(params: &Value, state: &mut AppState) -> bool {
        if !params["threadId"].is_null() {
            return true;
        }
        state.limits_revision += 1;
        let new = &params["rateLimits"];
        let bucket = state
            .limits
            .entry(mapping::limit_id(new))
            .or_insert_with(|| json!({}));
        if let Some(fields) = new.as_object() {
            for (key, value) in fields.iter().filter(|(_, value)| !value.is_null()) {
                bucket[key] = value.clone();
            }
        }
        Self::publish_limits(state, &mapping::rate_limits(&state.limits));
        false
    }
}

fn listed_item(entry: &Value, turn_id: &str) -> Option<arco_agent_api::ItemDraft> {
    let mut item = mapping::item(&entry["item"], Some(turn_id), false)?;
    item.ts = entry["startedAtMs"]
        .as_i64()
        .or_else(|| entry["completedAtMs"].as_i64())
        .or(item.ts);
    Some(item)
}

fn newest_user_on_page(page: &Value) -> Result<Option<&str>> {
    for entry in page["data"]
        .as_array()
        .ok_or_else(|| unavailable("Missing Codex history page"))?
    {
        let item = &entry["item"];
        let kind = item["type"]
            .as_str()
            .ok_or_else(|| unavailable("Missing Codex item type"))?;
        if kind == "userMessage" {
            let id = item["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| unavailable("Missing Codex user message ID"))?;
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[test]
fn rollback_stops_at_the_newest_user_and_rejects_incomplete_pages() {
    let tool = json!({"turnId":"t","item":{"type":"commandExecution","id":"tool"}});
    let user = json!({"turnId":"t","item":{"type":"userMessage","id":"new","content":[]}});
    let older = json!({"item":{"type":"userMessage","id":"old"}});
    assert_eq!(
        newest_user_on_page(&json!({"data":[tool],"nextCursor":"more"})).unwrap(),
        None
    );
    assert_eq!(
        newest_user_on_page(&json!({"data":[tool,user,older]})).unwrap(),
        Some("new")
    );
    assert!(newest_user_on_page(&json!({"data":[{"item":{"type":"userMessage"}},older]})).is_err());
    assert!(newest_user_on_page(&json!({})).is_err());
    let entry = json!({"item":user["item"],"completedAtMs":7});
    let item = listed_item(&entry, "t").unwrap();
    assert_eq!(
        (item.id.as_str(), item.ts, item.turn_id.as_deref()),
        ("new", Some(7), Some("t"))
    );
}

pub(super) async fn call(peer: &Peer, method: &str, params: Value) -> Result<Value> {
    tokio::time::timeout(TIMEOUT, peer.request(method, Some(params)))
        .await
        .map_err(|_| unavailable(format!("Codex {method} timed out")))?
        .map_err(transport_error)
}

/// Per-thread configuration keeps desktop credentials out of the shared app-server.
pub(super) fn offer_computer(params: &mut Value) {
    if let Some(server) = ToolServer::computer() {
        let name = format!("mcp_servers.{}", ToolServer::COMPUTER_NAME);
        params["config"][name] =
            json!({"url":server.url,"http_headers":{"Authorization":server.authorization()}});
    }
}

/// Resumed conversations without native child tools get them over MCP.
pub(super) fn offer_tools(params: &mut Value) {
    if let Some(server) = ToolServer::offered() {
        let name = format!("mcp_servers.{}", ToolServer::NAME);
        params["config"] = json!({name: {
            "url": server.url,
            "http_headers": {"Authorization": server.authorization()},
            "default_tools_approval_mode": "approve",
        }});
    }
    offer_computer(params);
}

#[tokio::test]
async fn computer_access_is_separate_from_child_tools_and_home_settings() {
    let server = ToolServer {
        url: "http://127.0.0.1:4777/api/computer-tools".into(),
        token: "sample".into(),
    };
    ToolServer::with_computer(
        Some(arco_agent_api::children::ComputerServer::new(
            server,
            Arc::new(()),
        )),
        async {
            let mut params = json!({"threadId":"resumed"});
            offer_tools(&mut params);
            assert_eq!(
                params["config"]["mcp_servers.arco-computer"]["http_headers"]["Authorization"],
                "Bearer sample"
            );
            assert!(params["config"].get("mcp_servers.arco").is_none());
            let child = ToolServer {
                url: "http://127.0.0.1:4777/api/child-tools".into(),
                token: "separate".into(),
            };
            ToolServer::offer(Some(child), async {
                offer_tools(&mut params);
                assert_eq!(
                    params["config"]["mcp_servers.arco"]["http_headers"]["Authorization"],
                    "Bearer separate"
                );
                assert_eq!(
                    params["config"]["mcp_servers.arco-computer"]["http_headers"]["Authorization"],
                    "Bearer sample"
                );
            })
            .await;
        },
    )
    .await;
}
