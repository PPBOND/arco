use super::*;
impl RpcCall<'_> {
    pub(super) async fn services(self) -> Result<Box<RawValue>> {
        match self.method {
            "search.threads" => self.search_threads().await,
            "remote.status" => self.remote_status().await,
            "remote.set" => self.remote_set().await,
            "remote.checkRelay" => {
                self.client.desktop()?;
                output(self.state.auth.relay.check(parse(self.params)?).await?)
            }
            "remote.configureRelay" => {
                self.client.desktop()?;
                output(
                    self.state
                        .auth
                        .relay
                        .configure(self.state, parse(self.params)?)?,
                )
            }
            "remote.createRelayInvitation" => {
                self.client.desktop()?;
                output(
                    self.state
                        .auth
                        .relay
                        .invite(self.state, parse(self.params)?)?,
                )
            }
            "remote.answerRelayPairing" => {
                self.client.desktop()?;
                self.state
                    .auth
                    .relay
                    .answer(self.state, parse(self.params)?)?;
                empty()
            }
            "remote.createPairing" => self.remote_create_pairing(),
            "remote.revokeDevice" => self.remote_revoke_device(),
            "voice.status" => self.voice_status(),
            "voice.install" => self.voice_install().await,
            "voice.uninstall" => self.voice_uninstall().await,
            "voice.transcribe" => self.voice_transcribe().await,
            "voice.cleanup" => self.voice_cleanup().await,
            "voice.warmup" => self.voice_warmup(),
            _ => unknown(self.method),
        }
    }
    async fn search_threads(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        let params = parse(params)?;
        let core = core.clone();
        let worker = core.clone();
        let remote = client.remote();
        let cancel = connection.search_cancel.take().unwrap_or_default();
        let mut result = tokio::task::spawn_blocking(move || {
            cancel.scope(|| {
                arco_agent_api::blocking::check()?;
                worker.search_visible(params, None, None, remote)
            })
        })
        .await
        .map_err(internal)??;
        if client.remote() {
            result.hits.retain(|h| !core.private_summary(&h.thread));
        }
        output(result)
    }

    async fn remote_status(self) -> Result<Box<RawValue>> {
        let Self { state, client, .. } = self;

        if !client.remote() {
            state.auth.refresh(state).await;
        }
        output(auth::status(state, Some(client)))
    }

    async fn remote_set(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        state.auth.change(state, parse(params)?).await?;
        let status = auth::status(state, Some(client));
        core.publish(ServerEvent::RemoteUpdated {
            status: status.clone(),
        });
        output(status)
    }

    fn remote_create_pairing(self) -> Result<Box<RawValue>> {
        let Self { state, client, .. } = self;
        let core = &state.core;

        client.desktop()?;
        let pairing = state.auth.create_pairing()?;
        core.publish(ServerEvent::RemoteUpdated {
            status: auth::status(state, None),
        });
        output(pairing)
    }

    fn remote_revoke_device(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;

        let params: RemoteRevokeParams = parse(params)?;
        output(auth::revoke(state, client, &params.device_id)?)
    }

    async fn voice_install(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.voice_install(parse(params)?).await?)
    }

    async fn voice_uninstall(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        client.desktop()?;
        output(core.voice_uninstall(parse(params)?).await?)
    }

    fn voice_warmup(self) -> Result<Box<RawValue>> {
        let Self { state, .. } = self;
        let core = &state.core;

        core.voice_warmup();
        empty()
    }

    fn voice_status(self) -> Result<Box<RawValue>> {
        let Self { state, .. } = self;
        let core = &state.core;
        output(core.voice_status()?)
    }

    async fn voice_transcribe(self) -> Result<Box<RawValue>> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(core.voice_transcribe(parse(params)?).await?)
    }

    async fn voice_cleanup(self) -> Result<Box<RawValue>> {
        let Self { state, params, .. } = self;
        let core = &state.core;
        output(core.voice_cleanup(parse(params)?).await?)
    }
}
