use super::*;
impl RpcCall<'_> {
    pub(super) async fn conversations(self) -> Result<Box<RawValue>> {
        match self.method {
            "conversations.capabilities" | "conversations.recoveryOptions" => {
                self.conversation_capabilities().await
            }
            "conversations.recover" => self.conversation_recover().await,
            "conversations.closeEstimate" => self.conversation_close_estimate().await,
            "conversations.setModelBudget" => self.conversation_set_model_budget().await,
            "conversations.setBudget" => self.conversation_set_budget().await,
            "conversations.resumeTakeover" => self.conversation_resume_takeover().await,
            "conversations.recoverEntry" => self.conversation_recover_entry().await,
            "conversations.resume" => self.conversation_resume().await,
            "conversations.cachedCommands" => self.conversation_cached_commands(),
            "conversations.targets" => self.conversation_targets(),
            "conversations.bindings" => self.conversation_bindings().await,
            "conversations.timeline" => self.conversation_timeline().await,
            "conversations.activeMember" => self.conversation_active_member().await,
            "conversations.status" => self.conversation_status(),
            "conversations.cancel" => self.conversation_cancel(),
            "conversations.chooseRoute" => self.conversation_choose_route().await,
            "conversations.prepareResend" => self.conversation_prepare_resend().await,
            "conversations.acknowledgeUnknown" => self.conversation_acknowledge_unknown().await,
            "conversations.page" => self.conversation_page().await,
            "conversations.usage" => self.conversation_usage().await,
            "conversations.preview" => self.conversation_preview().await,
            "conversations.submit" => self.conversation_submit().await,
            _ => unknown(self.method),
        }
    }
    async fn conversation_capabilities(self) -> Result<Box<RawValue>> {
        let Self { state, client, .. } = self;
        let core = &state.core;

        client.desktop()?;
        core.ledger_ready().await;
        output(off_runtime(core, |core| Ok(core.conversation_health())).await?)
    }

    async fn conversation_recover(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        if params["confirmed"] != true || params["decision"] != "reset" {
            return Err(bad_request("Explicit reset decision required"));
        }
        let challenge = params["challenge"]
            .as_str()
            .ok_or_else(|| bad_request("Missing recovery challenge"))?;
        core.recover_ledger(challenge.to_owned()).await?;
        output(off_runtime(core, |core| Ok(core.conversation_health())).await?)
    }

    async fn conversation_close_estimate(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let thread = params["threadId"]
            .as_str()
            .ok_or_else(|| bad_request("Missing member"))?
            .to_owned();
        let seq = params["seq"]
            .as_i64()
            .ok_or_else(|| bad_request("Missing operation"))?;
        let cost = params["expected"]
            .as_u64()
            .ok_or_else(|| bad_request("Missing estimated amount"))?;
        if params["confirmed"] != true {
            return Err(bad_request("Review the unmeasured charge first"));
        }
        core.close_estimate(thread.clone(), seq, cost).await?;
        output(core.conversation_usage(thread).await?)
    }

    async fn conversation_set_model_budget(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let thread = params["threadId"]
            .as_str()
            .ok_or_else(|| bad_request("Missing thread"))?
            .to_owned();
        core.check_thread_visible(&thread)?;
        core.set_model_policy(parse(params)?).await?;
        output(core.conversation_usage(thread).await?)
    }

    async fn conversation_set_budget(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let policy: arco_proto::conversation::Policy = parse(params)?;
        let id = policy.thread_id.clone();
        core.set_policy(policy).await?;
        output(core.conversation_usage(id).await?)
    }

    async fn conversation_resume_takeover(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        core.thread(&params.thread_id)
            .await?
            .resume_takeover()
            .await?;
        empty()
    }

    async fn conversation_recover_entry(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let seq = params["seq"]
            .as_i64()
            .ok_or_else(|| bad_request("Missing held entry"))?;
        let discard = params["discard"] == true;
        let params: ThreadIdParams = parse(params)?;
        let blocks = core.recover_entry(params.thread_id, seq, discard).await?;
        output(core.recovery_payload(seq, blocks).await?)
    }

    async fn conversation_resume(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        core.thread(&params.thread_id)
            .await?
            .resume_stopped()
            .await?;
        empty()
    }

    fn conversation_cached_commands(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.composer_catalogue(parse(params)?)?)
    }

    fn conversation_targets(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let cwd = params["cwd"]
            .as_str()
            .ok_or_else(|| bad_request("Missing workspace"))?;
        output(core.targets(cwd))
    }

    async fn conversation_bindings(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadLookupParams = parse(params)?;
        output(core.bindings(params.thread_ids).await?)
    }

    async fn conversation_timeline(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.timeline_page(parse(params)?).await?)
    }

    async fn conversation_active_member(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        output(core.active_member(params.thread_id).await?)
    }

    fn conversation_status(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        core.check_thread_visible(&params.thread_id)?;
        use arco_proto::conversation::{Phase, ReservationStatus};
        let thread = core
            .sessions
            .get(&params.thread_id)
            .ok_or_else(|| bad_request("Thread no longer open"))?;
        let phase = match thread
            .reservation
            .load(std::sync::atomic::Ordering::Acquire)
        {
            1 => Some(Phase::Queued),
            2 => Some(Phase::Held),
            3 => Some(Phase::Dispatching),
            4 => Some(Phase::Possible),
            5 => Some(Phase::Cancelled),
            _ => None,
        };
        output(ReservationStatus {
            thread_id: params.thread_id,
            phase,
        })
    }

    fn conversation_cancel(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        let thread = core
            .sessions
            .get(&params.thread_id)
            .ok_or_else(|| bad_request("Thread no longer open"))?;
        if !thread.cancel_takeover() {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Switch already dispatched. Interrupt requested, delivery is possible.",
            ));
        }
        empty()
    }

    async fn conversation_choose_route(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let expected = params["expectedActive"]
            .as_str()
            .ok_or_else(|| bad_request("Expected active member required"))?
            .to_owned();
        let params: ThreadIdParams = parse(params)?;
        core.choose_route(params.thread_id, expected).await?;
        empty()
    }

    async fn conversation_prepare_resend(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        if params["duplicateRiskAccepted"] != true
            || params["checkedHistory"] != true
            || params["chosenThreadId"] != params["threadId"]
        {
            return Err(bad_request(
                "Review native history and explicitly choose the retry member",
            ));
        }
        let seq = params["seq"]
            .as_i64()
            .ok_or_else(|| bad_request("Missing operation"))?;
        let p: ThreadIdParams = parse(params)?;
        let blocks = core
            .acknowledge_unknown(p.thread_id.clone(), seq, p.thread_id, true)
            .await?;
        output(core.recovery_payload(seq, blocks).await?)
    }

    async fn conversation_acknowledge_unknown(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let seq = params["seq"]
            .as_i64()
            .ok_or_else(|| bad_request("Missing operation"))?;
        if params["checkedHistory"] != true {
            return Err(bad_request("Check native history first"));
        }
        let chosen = params["chosenThreadId"]
            .as_str()
            .ok_or_else(|| bad_request("Choose a route explicitly"))?
            .to_owned();
        let params: ThreadIdParams = parse(params)?;
        core.acknowledge_unknown(params.thread_id, seq, chosen, false)
            .await?;
        empty()
    }

    async fn conversation_page(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.conversation_page(parse(params)?).await?)
    }

    async fn conversation_usage(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params: ThreadIdParams = parse(params)?;
        output(core.conversation_usage(params.thread_id).await?)
    }

    async fn conversation_preview(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let core = core.clone();
        let intent = parse(params)?;
        output(
            tokio::spawn(async move { core.preview(intent).await })
                .await
                .map_err(internal)??,
        )
    }

    async fn conversation_submit(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let core = core.clone();
        let intent: arco_proto::conversation::Intent = parse(params)?;
        let key = intent.client_message_id.clone();
        let thread = tokio::spawn(async move { core.takeover(intent).await })
            .await
            .map_err(internal)??;
        output(state.core.receipt(key, thread).await)
    }
}
