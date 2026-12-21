use super::*;

impl App {
    pub(crate) async fn fork_side_chat(
        self: &Arc<Self>,
        source: SideChatSource<'_>,
        inference: InferenceSettings,
        active: bool,
    ) -> Result<Arc<dyn SideChat>> {
        if !self
            .version
            .get()
            .is_some_and(|version| supports_side_chat(version))
        {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Isolated side chat requires Codex app-server 0.177.4 or later",
            ));
        }
        let account_revision = self.state.lock().unwrap().account_revision;
        let (params, expected, provider) = self.prepare_fork(&source, inference, active).await?;
        self.check_side_account(account_revision)?;
        let slot = self.side_request_slot()?;
        let (send, created) = oneshot::channel();
        let app = Arc::downgrade(self);
        let parent = source.native_id.to_owned();
        // The ordered callback owns the lease even if the socket closes while the fork is on the
        // wire. A reply that nobody can receive drops the lease and unloads the returned child.
        let fork = self
            .peer
            .request_with_late_reply("thread/fork", Some(params), move |reply| {
                let _slot = slot;
                if let (Ok(reply), Some(app)) = (reply, app.upgrade()) {
                    let result = Self::register_side(
                        app,
                        reply,
                        &parent,
                        expected,
                        &provider,
                        account_revision,
                    );
                    let _ = send.send(result);
                }
            });
        fork.await.map_err(transport_error)?;
        let side = created
            .await
            .map_err(|_| unavailable("Codex side chat closed before opening"))??;
        Ok(side)
    }

    async fn side_read(&self, method: &str, params: Value) -> Result<Value> {
        self.peer
            .request(method, Some(params))
            .await
            .map_err(transport_error)
    }

    async fn prepare_fork(
        &self,
        source: &SideChatSource<'_>,
        inference: InferenceSettings,
        active: bool,
    ) -> Result<(Value, InferenceSettings, String)> {
        let parent = self
            .side_read(
                "thread/read",
                json!({
                    "threadId": source.native_id, "includeTurns": false,
                }),
            )
            .await?;
        let parent = &parent["thread"];
        if parent["id"] != source.native_id {
            return Err(bad_request(
                "Codex side chat could not verify its source thread",
            ));
        }
        let model = effective_value(
            inference.model.as_deref(),
            nonempty(&parent["model"]),
            active,
        )
        .ok_or_else(|| bad_request("Codex side chat could not verify the source model"))?;
        let provider = nonempty(&parent["modelProvider"])
            .ok_or_else(|| bad_request("Codex side chat could not verify the source provider"))?;
        let effort = effective_value(
            inference.effort.as_deref(),
            nonempty(&parent["reasoningEffort"]),
            active,
        );
        let service_tier = inference.service_tier;
        let cwd = nonempty(&parent["cwd"])
            .map(std::path::Path::new)
            .or(source.cwd)
            .ok_or_else(|| bad_request("Codex side chat could not verify the source folder"))?;
        let params = self
            .fork_params(
                source,
                cwd,
                provider,
                model,
                effort,
                service_tier.as_deref(),
            )
            .await?;
        let expected = InferenceSettings {
            model: Some(model.to_owned()),
            effort: effort.map(str::to_owned),
            service_tier,
        };
        Ok((params, expected, provider.to_owned()))
    }
    async fn fork_params(
        &self,
        source: &SideChatSource<'_>,
        cwd: &std::path::Path,
        provider: &str,
        model: &str,
        effort: Option<&str>,
        service_tier: Option<&str>,
    ) -> Result<Value> {
        let (configuration, requirements) = tokio::try_join!(
            self.side_read("config/read", json!({"cwd": cwd, "includeLayers": false})),
            self.side_read("configRequirements/read", json!({})),
        )?;
        let config = side_config(
            &configuration["config"],
            &requirements["requirements"],
            effort,
        )?;
        let mut params = json!({
            "threadId": source.native_id,
            "ephemeral": true,
            "excludeTurns": true,
            "sandbox": "read-only",
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "model": model,
            "modelProvider": provider,
            "developerInstructions": INSTRUCTIONS,

        });
        params["config"] = config;
        if let Some(turn) = source.last_turn_id {
            params["lastTurnId"] = json!(turn);
        }
        if let Some(tier) = service_tier {
            params["serviceTier"] = json!(tier);
        }
        Ok(params)
    }

    pub(super) fn register_side(
        app: Arc<Self>,
        reply: &Value,
        parent: &str,
        expected: InferenceSettings,
        provider: &str,
        account_revision: u64,
    ) -> Result<Arc<Side>> {
        let thread = &reply["thread"];
        let id = nonempty(&thread["id"])
            .filter(|id| *id != parent)
            .ok_or_else(|| bad_request("Codex returned an invalid side chat ID"))?;
        let actual_tier = native_tier(reply.get("serviceTier"));
        let side = {
            let mut state = app.state.lock().unwrap();
            if state.closed {
                return Err(unavailable(
                    "Codex app-server closed during the side chat fork",
                ));
            }
            if state.threads.contains_key(id) || state.side_threads.contains_key(id) {
                return Err(bad_request("Codex reused a thread ID for the side chat"));
            }
            let side = Self::initialize_side(
                &app,
                id,
                expected.model,
                expected.effort,
                actual_tier,
                account_revision,
                provider,
            );
            state
                .side_threads
                .insert(id.to_owned(), Arc::downgrade(&side));
            side
        };
        Self::verify_fork(reply, &side, parent, provider)?;
        Self::verify_registration(
            expected.service_tier.as_deref(),
            actual_tier,
            app,
            account_revision,
            side,
        )
    }

    fn verify_fork(reply: &Value, side: &Side, parent: &str, provider: &str) -> Result<()> {
        let thread = &reply["thread"];
        if thread["ephemeral"] != true
            || thread["forkedFromId"] != parent
            || !thread["path"].is_null()
            || reply["approvalPolicy"] != "never"
            || reply["sandbox"]["type"] != "readOnly"
            || reply["sandbox"]["networkAccess"] == true
            || thread["status"]["type"] == "active"
        {
            return Err(bad_request(
                "Codex did not confirm an idle, read-only, ephemeral side chat",
            ));
        }
        if reply["model"] != side.model
            || reply["modelProvider"] != provider
            || side
                .effort
                .as_deref()
                .is_some_and(|effort| reply["reasoningEffort"] != effort)
        {
            return Err(bad_request(
                "Codex changed the side chat model, provider, or reasoning effort",
            ));
        }
        Ok(())
    }

    fn verify_registration(
        expected_tier: Option<&str>,
        actual_tier: Option<&str>,
        app: Arc<Self>,
        account_revision: u64,
        side: Arc<Side>,
    ) -> Result<Arc<Side>> {
        if !verified_side_tier(expected_tier, actual_tier) {
            return Err(bad_request(
                "Codex could not preserve the source speed tier for the side chat",
            ));
        }
        app.check_side_account(account_revision)?;
        Ok(side)
    }

    fn initialize_side(
        app: &Arc<Self>,
        id: &str,
        model: Option<String>,
        effort: Option<String>,
        actual_tier: Option<&str>,
        account_revision: u64,
        provider: &str,
    ) -> Arc<crate::side_chat::Side> {
        Arc::new(Side {
            app: app.clone(),
            id: id.to_owned(),
            model: model.expect("the parent model was checked"),
            effort,
            known_tier: actual_tier.unwrap_or_default().into(),
            account: SideChatAccount {
                runtime: app.runtime_id,
                revision: account_revision,
                provider: provider.into(),
            },
            state: Mutex::default(),
        })
    }

    pub(super) fn check_side_account(&self, revision: u64) -> Result<()> {
        self.check_side_answer(revision)?;
        if self.state.lock().unwrap().closed {
            return Err(unavailable("Codex app-server closed"));
        }
        Ok(())
    }

    // A confirmed answer survives EOF; reusing the handle still requires a live runtime.
    pub(super) fn check_side_answer(&self, revision: u64) -> Result<()> {
        if self.state.lock().unwrap().account_revision != revision {
            Err(AgentError::new(
                ErrorCode::AuthRequired,
                "The Codex account changed. Reopen the side chat to continue.",
            ))
        } else {
            Ok(())
        }
    }

    pub(super) fn side_request_slot(&self) -> Result<OwnedSemaphorePermit> {
        self.side_requests.clone().try_acquire_owned().map_err(|_| {
            AgentError::new(
                ErrorCode::Busy,
                "Codex has too many unconfirmed side requests",
            )
        })
    }

    pub(crate) async fn deny_side_request(&self, id: Id, method: &str) {
        let reply = match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                Ok(json!({"decision": "decline"}))
            }
            "item/permissions/requestApproval" => Ok(json!({"permissions": {}, "scope": "turn"})),
            "mcpServer/elicitation/request" => Ok(json!({"action": "decline"})),
            // Codex returns this result to the model as the tool output, so the turn can
            // finish with an answer. An RPC error would reach it only as a generic failure.
            "item/tool/call" => Ok(json!({
                "contentItems": [{"type": "inputText", "text": TOOL_REFUSAL}],
                "success": false,
            })),
            _ => Err(RemoteError {
                code: -32601,
                message: "Host interactions are disabled in Codex side chat".into(),
                data: None,
            }),
        };
        let _ = self.peer.respond(id, reply).await;
    }
}

pub(super) fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| !value.is_empty())
}
