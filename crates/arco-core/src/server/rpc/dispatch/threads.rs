use super::*;
impl RpcCall<'_> {
    pub(super) async fn threads(self) -> Result<Output> {
        match self.method {
            "threads.list" => self.thread_list().await,
            "threads.setDeleted" => self.thread_set_deleted().await,
            "threads.active" => self.thread_active().await,
            "threads.lookup" => self.thread_lookup().await,
            "threads.open" => self.thread_open().await,
            "threads.close" => self.thread_close(),
            "threads.items" => self.thread_items().await,
            "threads.readImage" => self.thread_read_image().await,
            "threads.find" => self.thread_find().await,
            "threads.start" => self.thread_start().await,
            "threads.fork" => self.thread_fork().await,
            "threads.rollback" => self.thread_rollback().await,
            "threads.rewindFiles" => self.thread_rewind_files().await,
            "threads.sideQuestion" => self.thread_side_question().await,
            "threads.closeSideChat" => self.thread_close_side_chat(),
            "threads.send" => self.thread_send().await,
            "threads.cancelQueued" | "threads.editQueued" => self.thread_cancel_queued().await,
            "threads.steerQueued" => self.thread_steer_queued().await,
            "threads.interrupt" => self.thread_interrupt().await,
            "threads.setOption" => self.thread_set_option().await,
            "threads.respond" => self.thread_respond().await,
            "threads.relayActions" if matches!(self.client, Client::Relay(_)) => {
                let params: ThreadIdParams = parse(self.params)?;
                output(
                    self.state
                        .core
                        .thread(&params.thread_id)
                        .await?
                        .relay_actions()?,
                )
            }
            "threads.update" => self.thread_update().await,
            "threads.acknowledgeFailure" => self.thread_acknowledge_failure().await,
            "threads.detach" => self.thread_detach().await,
            "threads.raw" => self.thread_raw().await,
            _ => unknown(self.method),
        }
    }
    async fn thread_list(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params = parse(params)?;
        let mut page = off_runtime(core, move |core| core.threads(params)).await?;
        if client.remote() {
            page.threads.retain(|t| !core.private_summary(t));
            if page
                .next_cursor
                .as_deref()
                .and_then(|c| serde_json::from_str::<(i64, String)>(c).ok())
                .is_some_and(|(_, id)| core.private_candidate(&id))
            {
                page.next_cursor = page
                    .threads
                    .last()
                    .map(|t| serde_json::to_string(&(t.updated_at, &t.id)))
                    .transpose()
                    .map_err(internal)?;
            }
        }
        if matches!(client, Client::Relay(_)) {
            return crate::server::relay::encoding::catalog(&page);
        }
        output(page)
    }

    async fn thread_set_deleted(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ThreadSetDeletedParams = parse(params)?;
        if params.purge == Some(true) {
            client.desktop()?;
            if !params.deleted {
                return Err(bad_request("Purge requires deleting the conversation"));
            }
            let core = core.clone();
            tokio::spawn(async move {
                let id = params.thread_id.clone();
                let summary = off_runtime(&core, move |core| core.indexed_thread(&id))
                    .await?
                    .ok_or_else(|| crate::not_found("Unknown thread"))?;
                let agent = core.registry().get(&summary.agent_id)?;
                if agent.history_edit_capabilities().delete_conversation != Some(true) {
                    return Err(bad_request(
                        "The agent cannot permanently delete conversations",
                    ));
                }
                core.thread(&params.thread_id)
                    .await?
                    .purge(params.force == Some(true))
                    .await
            })
            .await
            .map_err(internal)??;
        } else {
            let core = core.clone();
            tokio::task::spawn_blocking(move || core.set_thread_deleted(params))
                .await
                .map_err(internal)??;
        }
        empty()
    }

    async fn thread_active(self) -> Result<Output> {
        let Self { state, client, .. } = self;
        let core = &state.core;

        let mut page = off_runtime(core, |core| core.active_threads()).await?;
        if client.remote() {
            page.threads.retain(|t| !core.private_summary(t));
        }
        output(page)
    }

    async fn thread_lookup(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        let params = parse(params)?;
        output(off_runtime(core, move |core| core.lookup_threads(params)).await?)
    }

    fn thread_close(self) -> Result<Output> {
        let Self {
            connection, params, ..
        } = self;

        let params: ThreadIdParams = parse(params)?;
        connection.subscriptions.remove(&params.thread_id);
        connection.side_chat.close_thread(&params.thread_id);
        empty()
    }

    async fn thread_find(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ThreadFindParams = parse(params)?;
        if params.query.trim().is_empty() {
            output(ThreadFindResult {
                matches: Vec::new(),
            })
        } else {
            output(core.find_in_thread(params).await?)
        }
    }

    async fn thread_start(self) -> Result<Output> {
        let Self {
            state,
            client,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        let mut params: ThreadStartParams = parse(params)?;
        let recover_only = params.recover_only.unwrap_or_default();
        let key = client_message_key(client, params.client_message_id.take(), recover_only)?;
        if !recover_only && client.remote() && !params.cwd.trim().is_empty() {
            params.cwd = checked_cwd(state, &params.cwd).await?;
        }
        let (summary, thread) = if let Some(key) = key {
            let (mut receipt, sender) = state.starts.reserve(key, recover_only)?;
            if let Some(sender) = sender {
                let core = core.clone();
                let mut stopping = state.stopping.clone();
                tokio::spawn(async move {
                    let result = tokio::select! {
                        biased;
                        _ = stopping.wait_for(|stopping| *stopping) => {
                            Err(AgentError::new(ErrorCode::Busy, "Arco is shutting down"))
                        }
                        result = core.start(params) => result.map(|(summary, _)| summary.id),
                    };
                    sender.send_replace(Some(result));
                });
            }
            let outcome = receipt
                .wait_for(Option::is_some)
                .await
                .map_err(|_| delivery_unknown())?
                .clone();
            let id = outcome.ok_or_else(delivery_unknown)??;
            let thread = core.thread(&id).await?;
            (thread.snapshot(Some(1)).thread, thread)
        } else {
            core.start(params).await?
        };
        // Delegated starts return to the parent. The catalogue carries progress until opened.
        if !summary.parent.as_ref().is_some_and(|p| p.delegated) {
            connection.subscribe(summary.id.clone(), thread, 0);
        }
        output(ThreadResult { thread: summary }).map_err(|_| delivery_unknown())
    }

    async fn thread_fork(self) -> Result<Output> {
        let Self {
            state,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ThreadForkParams = parse(params)?;
        let (summary, thread) = core.fork_thread(params).await?;
        let seq = thread.snapshot(Some(1)).seq;
        connection.subscribe(summary.id.clone(), thread, seq);
        output(ThreadResult { thread: summary })
    }

    async fn thread_rollback(self) -> Result<Output> {
        let Self {
            state,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        let (snapshot, thread) = core.rollback_thread(parse(params)?).await?;
        connection.subscribe(snapshot.thread.id.clone(), thread, snapshot.seq);
        output(snapshot)
    }

    /// Closes only this connection's own handle, for the desktop and paired devices alike.
    fn thread_close_side_chat(self) -> Result<Output> {
        let Self {
            connection, params, ..
        } = self;

        connection.side_chat.close(&parse::<SideChatId>(params)?);
        empty()
    }

    async fn thread_send(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ThreadSendParams = parse(params)?;
        let recover_only = params.recover_only.unwrap_or_default();
        let key = client_message_key(client, params.client_message_id, recover_only)?;
        if recover_only {
            let thread = core
                .sessions
                .get(&params.thread_id)
                .ok_or_else(delivery_unknown)?;
            let key = key.ok_or_else(delivery_unknown)?;
            return if thread.confirm_send(&key).await {
                empty()
            } else {
                Err(delivery_unknown())
            };
        }
        let thread = core.thread(&params.thread_id).await?;
        let sent = if let Some(key) = key {
            let mut stopping = state.stopping.clone();
            tokio::spawn(async move {
                tokio::select! {
                    biased;
                    _ = stopping.wait_for(|stopping| *stopping) => {
                        Err(AgentError::new(ErrorCode::Busy, "Arco is shutting down"))
                    }
                    result = thread.send(params.content, params.mode, Some(key)) => result,
                }
            })
            .await
            .map_err(internal)??
        } else {
            thread.send(params.content, params.mode, None).await?
        };
        if sent {
            core.wake_archived_thread(&params.thread_id);
        }
        empty().map_err(|_| delivery_unknown())
    }

    async fn thread_cancel_queued(self) -> Result<Output> {
        let Self {
            state,
            client,
            method,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ThreadQueueCancelParams = parse(params)?;
        let removed = core
            .thread(&params.thread_id)
            .await?
            .cancel_queued(
                &params.queue_id,
                client.device_key(),
                method == "threads.cancelQueued",
            )
            .await?;
        if method == "threads.editQueued" && !removed {
            return Err(AgentError::new(
                ErrorCode::NotFound,
                "The message is no longer queued.",
            ));
        }
        empty()
    }

    async fn thread_steer_queued(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: ThreadSteerQueuedParams = parse(params)?;
        let stop = params.stop_and_send == Some(true);
        let guard = if stop && matches!(client, Client::Relay(_)) {
            Some(RelayInterruptParams {
                thread_id: params.thread_id.clone(),
                incarnation: params
                    .incarnation
                    .ok_or_else(|| bad_request("Session replaced"))?,
                turn_id: params.turn_id.ok_or_else(|| bad_request("Stale turn"))?,
            })
        } else {
            None
        };
        let thread = core.thread(&params.thread_id).await?;
        // Finish updating the queue even if the requesting client disconnects.
        let device = client.device_key().to_owned();
        tokio::spawn(async move {
            if stop {
                thread
                    .stop_and_send_queued(&params.queue_id, &device, guard.as_ref())
                    .await
            } else {
                thread.steer_queued(&params.queue_id, &device).await
            }
        })
        .await
        .map_err(internal)??;
        empty()
    }

    async fn thread_interrupt(self) -> Result<Output> {
        if matches!(self.client, Client::Relay(_)) {
            let params: RelayInterruptParams = parse(self.params)?;
            self.state
                .core
                .control_thread(&params.thread_id)
                .await?
                .interrupt_relay(params)
                .await?;
            return empty();
        }
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ThreadIdParams = parse(params)?;
        core.control_thread(&params.thread_id)
            .await?
            .interrupt()
            .await?;
        empty()
    }

    async fn thread_set_option(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ThreadSetOptionParams = parse(params)?;
        let thread = core.thread(&params.thread_id).await?;
        // Once sent to the agent, the change is recorded even if the requesting client leaves.
        output(
            tokio::spawn(async move { thread.set_option(params).await })
                .await
                .map_err(internal)??,
        )
    }

    async fn thread_respond(self) -> Result<Output> {
        let (params, guard) = if matches!(self.client, Client::Relay(_)) {
            let params: RelayRespondParams = parse(self.params)?;
            (
                params.response,
                Some((params.incarnation, params.action_id)),
            )
        } else {
            (parse::<ThreadRespondParams>(self.params)?, None)
        };
        let thread = self.state.core.control_thread(&params.thread_id).await?;
        thread
            .dispatch_response(params, guard, self.client.device_key().to_owned())
            .await
            .map_err(internal)??;
        empty()
    }

    async fn thread_update(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params = parse(params)?;
        let core = core.clone();
        let thread = tokio::task::spawn_blocking(move || core.update_thread(params))
            .await
            .map_err(internal)??;
        output(ThreadResult { thread })
    }

    async fn thread_acknowledge_failure(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params = parse(params)?;
        output(ThreadResult {
            thread: off_runtime(core, move |core| core.acknowledge_failure(params)).await?,
        })
    }

    async fn thread_detach(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ThreadDetachParams = parse(params)?;
        core.thread(&params.thread_id)
            .await?
            .detach(params.force.unwrap_or(false))
            .await?;
        empty()
    }

    async fn thread_raw(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: ThreadRawParams = parse(params)?;
        output(off_runtime(core, move |core| core.thread_raw(params)).await?)
    }

    async fn thread_open(self) -> Result<Output> {
        let Self {
            state,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;
        output(open_thread(core, connection, params).await?)
    }

    async fn thread_items(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(thread_items(core, params).await?)
    }

    async fn thread_read_image(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        output(state.core.read_thread_image(parse(params)?).await?)
    }

    async fn thread_rewind_files(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(core.rewind_thread_files(parse(params)?).await?)
    }

    async fn thread_side_question(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(core.side_question(parse(params)?).await?)
    }
}
