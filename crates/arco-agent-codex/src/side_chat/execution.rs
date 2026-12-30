use super::*;

#[async_trait]
impl SideChat for Side {
    fn model(&self) -> &str {
        &self.model
    }
    fn reasoning_effort(&self) -> Option<&str> {
        self.effort.as_deref()
    }
    fn service_tier(&self) -> Option<&str> {
        (!self.known_tier.is_empty()).then_some(self.known_tier.as_str())
    }

    fn account(&self) -> &SideChatAccount {
        &self.account
    }

    fn can_continue(&self) -> bool {
        self.app.check_side_account(self.account.revision).is_ok() && {
            let state = self.state.lock().unwrap();
            !state.closed && state.turn.is_none()
        }
    }

    async fn control(&self, action: &arco_proto::rpc::SideChatAction) -> Result<()> {
        use arco_proto::rpc::SideChatAction;
        self.app.check_side_account(self.account.revision)?;
        let turn = {
            let state = self.state.lock().unwrap();
            state
                .turn
                .as_ref()
                .filter(|t| !state.closed && t.answer.is_some())
                .and_then(|t| t.id.clone())
                .ok_or_else(|| {
                    AgentError::new(ErrorCode::Busy, "The side turn is not running yet")
                })?
        };
        let _slot = self.app.side_request_slot()?;
        match action {
            SideChatAction::Steer { text } => {
                self.app
                    .call(
                        "turn/steer",
                        json!({
                            "threadId": self.id, "expectedTurnId": turn,
                            "input": [{"type":"text", "text":text, "text_elements":[]}]
                        }),
                    )
                    .await?;
            }
            SideChatAction::Interrupt => {
                self.app
                    .call("turn/interrupt", json!({"threadId":self.id,"turnId":turn}))
                    .await?;
            }
        }
        Ok(())
    }

    async fn ask(
        &self,
        question: &str,
        reference: &str,
        inference: &SideChatOptions,
    ) -> Result<String> {
        self.app.check_side_account(self.account.revision)?;
        let effort = inference.effort.as_deref().or(self.effort.as_deref());
        let tier = inference
            .service_tier
            .as_deref()
            .unwrap_or(&self.known_tier);
        let slot = self.app.side_request_slot()?;
        let (started, mut response, completed) = self.reserve_turn(inference, effort)?;
        let params = self.turn_params(question, reference, effort, tier);
        let submitted = self.submit_turn(params, slot, started, completed);
        tokio::pin!(submitted);
        // Completion or thread closure can arrive before the turn/start acknowledgement.
        let answer = tokio::select! {
            biased;
            answer = &mut response => match answer {
                Ok(answer) => Ok(answer),
                Err(error) => {
                    submitted.await?;
                    Err(error)
                }
            },
            result = &mut submitted => {
                match result {
                    Ok(()) => response.await,
                    Err(error) => match response.try_recv() {
                        Ok(answer) => Ok(answer),
                        Err(_) => return Err(error),
                    },
                }
            }
        }
        .map_err(|_| unavailable("Codex closed the side chat turn"))??;
        self.app.check_side_answer(self.account.revision)?;
        Ok(answer)
    }
}

type TurnChannels = (
    oneshot::Sender<String>,
    oneshot::Receiver<Result<String>>,
    oneshot::Receiver<()>,
);

impl Side {
    // Reserve all channels under one state transition. No request goes on
    // the wire until the side thread owns its expected inference settings.
    fn reserve_turn(
        &self,
        inference: &SideChatOptions,
        effort: Option<&str>,
    ) -> Result<TurnChannels> {
        let (answer, response) = oneshot::channel();
        let (started, receipt) = oneshot::channel();
        let (pending, completed) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap();
            if state.closed || state.turn.is_some() {
                return Err(unavailable(
                    "The Codex side chat is closed or still answering",
                ));
            }
            if effort.is_none() && state.expected.effort.is_some() {
                return Err(bad_request(
                    "Cannot restore unknown parent reasoning effort",
                ));
            }
            state.expected.clone_from(inference);
            state.turn = Some(Turn {
                id: None,
                started: receipt,
                pending,
                trace: arco_agent_api::SUBMISSION_TRACE.try_with(Arc::clone).ok(),
                answer: Some(answer),
                messages: Vec::new(),
            });
        }
        Ok((started, response, completed))
    }
    fn turn_params(
        &self,
        question: &str,
        reference: &str,
        effort: Option<&str>,
        tier: &str,
    ) -> Value {
        let mut input = Vec::with_capacity(2);
        if !reference.is_empty() {
            input.push(json!({"type": "text", "text": reference, "text_elements": []}));
        }
        input.push(json!({"type": "text", "text": question, "text_elements": []}));
        let mut params = json!({
            "threadId": self.id,

            "model": self.model,
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "sandboxPolicy": {"type": "readOnly", "networkAccess": false},
        });
        params["input"] = Value::Array(input);
        if let Some(effort) = effort {
            params["effort"] = json!(effort);
        }
        // Both options are sticky on turn/start, including after returning to
        // Follow. Always restore the confirmed parent tier on the child only.
        params["serviceTier"] = json!(tier);
        params
    }
    async fn submit_turn(
        &self,
        params: Value,
        slot: OwnedSemaphorePermit,
        started: oneshot::Sender<String>,
        completed: oneshot::Receiver<()>,
    ) -> Result<()> {
        let side = self
            .app
            .state
            .lock()
            .unwrap()
            .side_threads
            .get(&self.id)
            .cloned();
        let app = Arc::downgrade(&self.app);
        let id = self.id.clone();
        let owner = self.app.clone();
        // The request must outlive a cancelled caller until native release is confirmed.
        let start = tokio::spawn(async move {
            let request = owner
                .peer
                .request_with("turn/start", Some(params), move |reply| {
                    let _slot = slot;
                    let Ok(reply) = reply else { return };
                    let Some(turn_id) = nonempty(&reply["turn"]["id"]) else {
                        return;
                    };
                    if let Some(side) = side.and_then(|side| side.upgrade()) {
                        side.acknowledge(turn_id);
                        let _ = started.send(turn_id.into());
                    } else if let Err(turn_id) = started.send(turn_id.into())
                        && let Some(app) = app.upgrade()
                    {
                        release(app, id, Some(turn_id), None, None);
                    }
                });
            tokio::select! {
                biased;
                _ = completed => Err(Error::Unconfirmed),
                result = request => result,
            }
        });
        arco_agent_api::writing_prompt(None);
        let started = match start
            .await
            .map_err(|_| unavailable("Codex side chat request stopped"))?
        {
            Ok(started) => started,
            Err(error) => {
                if matches!(&error, Error::Remote(rejection) if rejection.code == -32602) {
                    let mut state = self.state.lock().unwrap();
                    if state.turn.as_ref().is_some_and(|turn| turn.id.is_none()) {
                        state.turn = None;
                    }
                }
                return Err(transport_error(error));
            }
        };
        let turn_id = nonempty(&started["turn"]["id"])
            .ok_or_else(|| unavailable("Codex returned a side chat turn without an ID"))?;
        arco_agent_api::writing_prompt(Some(turn_id));
        Ok(())
    }
    pub(super) fn acknowledge(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        if state.finished.iter().any(|known| known == id) {
            return;
        }
        if let Some(turn) = &mut state.turn {
            turn.identify(id);
        }
    }

    pub(crate) fn closed(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        if let Some(mut turn) = state.turn.take() {
            turn.fail(unavailable(
                error.unwrap_or_else(|| "Codex closed the side chat".into()),
            ));
        }
    }

    pub(crate) fn notification(&self, method: &str, params: &Value) {
        if method == "thread/closed"
            || (method == "thread/status/changed" && params["status"]["type"] == "notLoaded")
        {
            self.closed(None);
            return;
        }
        if method == "thread/settings/updated" {
            self.validate_thread(params);
            return;
        }
        if !matches!(
            method,
            "turn/started"
                | "turn/completed"
                | "item/started"
                | "item/completed"
                | "item/agentMessage/delta"
                | "model/rerouted"
                | "error"
        ) {
            return;
        }
        let id = params["turnId"]
            .as_str()
            .or_else(|| params["turn"]["id"].as_str());
        let Some(id) = id else { return };
        let mut state = self.state.lock().unwrap();
        if state.finished.iter().any(|known| known == id) {
            return;
        }
        let Some(turn) = &mut state.turn else { return };
        if !turn.identify(id) {
            return;
        }
        match method {
            "item/agentMessage/delta" => {
                if let (Some(item), Some(delta)) =
                    (nonempty(&params["itemId"]), params["delta"].as_str())
                {
                    turn.text(item, delta, false);
                }
            }
            "item/started" | "item/completed" => {
                if Self::update_side_item(params, method, turn) {
                    state.closed = true;
                }
            }
            "model/rerouted" => {
                turn.fail(bad_request("Codex rerouted the side chat to another model"));
                state.closed = true;
            }
            "error" if params["willRetry"] == false => {
                turn.fail(unavailable(
                    nonempty(&params["error"]["message"]).unwrap_or("Codex side chat failed"),
                ));
                // The turn may still be active. Close its handle and explicitly unload it.
                state.closed = true;
            }
            "turn/completed" => {
                Self::finish_side_turn(&mut state, id, params);
            }
            _ => {}
        }
    }

    fn finish_side_turn(state: &mut State, id: &str, params: &Value) {
        let mut turn = state.turn.take().unwrap();
        if state.finished.len() == 16 {
            state.finished.pop_front();
        }
        state.finished.push_back(id.into());
        if turn.answer.is_some() {
            let turn_info = &params["turn"];
            if let Some(items) = turn_info["items"].as_array() {
                for item in items.iter().filter(|item| item["type"] == "agentMessage") {
                    if let (Some(id), Some(text)) = (nonempty(&item["id"]), item["text"].as_str()) {
                        turn.text(id, text, true);
                    }
                }
            }
            let answer = turn.answer.take().unwrap();
            let result = if turn_info["status"] == "completed" {
                turn.answer_text()
            } else if turn_info["status"] == "interrupted" {
                Err(AgentError::new(
                    ErrorCode::Busy,
                    arco_proto::rpc::SIDE_INTERRUPTED,
                ))
            } else {
                Err(unavailable(
                    nonempty(&turn_info["error"]["message"])
                        .unwrap_or("Codex did not complete the side chat turn"),
                ))
            };
            let _ = answer.send(result);
        }
    }

    fn validate_thread(&self, params: &Value) {
        let settings = &params["threadSettings"];
        let mut state = self.state.lock().unwrap();
        let expected_tier = state
            .expected
            .service_tier
            .as_deref()
            .unwrap_or(&self.known_tier);
        let expected_effort = state.expected.effort.as_deref().or(self.effort.as_deref());
        let changed = nonempty(&settings["model"]).is_some_and(|model| model != self.model)
            || native_tier(settings.get("serviceTier")).is_some_and(|tier| tier != expected_tier)
            || expected_effort
                .is_some_and(|effort| settings.get("effort").is_some_and(|known| known != effort));
        if changed {
            state.closed = true;
            if let Some(turn) = &mut state.turn {
                turn.fail(bad_request(
                    "Codex changed the side chat inference settings",
                ));
            }
        }
    }

    fn update_side_item(params: &Value, method: &str, turn: &mut Turn) -> bool {
        let item = &params["item"];
        match item["type"].as_str() {
            Some("agentMessage") if method == "item/completed" => {
                if let (Some(id), Some(text)) = (nonempty(&item["id"]), item["text"].as_str()) {
                    turn.text(id, text, true);
                }
            }
            // Arco hosts dynamic tools and refuses every call (`deny_side_request`), so
            // the call never runs and the model can still answer without it.
            Some("dynamicToolCall") => {}
            // Codex reports its own resource listings as MCP items even when the
            // fork disables every configured server. Ignore only those notices.
            // Resource reads and calls on external servers still end the chat.
            Some("mcpToolCall") if codex_listing(item) => {}
            Some(
                kind @ ("commandExecution"
                | "fileChange"
                | "mcpToolCall"
                | "collabAgentToolCall"
                | "webSearch"
                | "imageGeneration"),
            ) => {
                turn.fail(bad_request(format!(
                    "Codex attempted a disabled tool in the side chat ({})",
                    tool_label(kind, item)
                )));
                return true;
            }
            _ => {}
        }
        false
    }
}

// This classifies notifications only. Never infer a trusted server from
// the formatted error label or from a suffix on an external tool name.
fn codex_listing(item: &Value) -> bool {
    let Some(tool) = item["tool"].as_str() else {
        return false;
    };
    match item.get("server") {
        Some(Value::String(server)) if server == "codex" => {
            matches!(tool, "list_mcp_resources" | "list_mcp_resource_templates")
        }
        None | Some(Value::Null) => matches!(
            tool,
            "codex.list_mcp_resources" | "codex.list_mcp_resource_templates"
        ),
        _ => false,
    }
}

/// Names a blocked item by its type and tool. Arguments, commands, queries and paths can
/// hold private data, so they stay out of the message. A server or tool name advertised by
/// an MCP server can be anything, so only a short plain identifier is shown.
fn tool_label(kind: &str, item: &Value) -> String {
    let name = [&item["server"], &item["tool"]]
        .into_iter()
        .filter_map(nonempty)
        .filter(|name| {
            name.len() <= 64
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-.:".contains(&byte))
        })
        .collect::<Vec<_>>()
        .join(".");
    if name.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} {name}")
    }
}

#[cfg(test)]
#[path = "execution_tests.rs"]
mod tests;
