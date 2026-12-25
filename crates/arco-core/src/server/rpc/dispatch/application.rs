use super::*;
impl RpcCall<'_> {
    pub(super) async fn application(self) -> Result<Output> {
        let Self { state, .. } = self;
        let core = &state.core;
        match self.method {
            "app.hello" => self.application_hello(),
            "app.ping" => empty(),
            "app.notify" => self.application_notify(),
            "app.setBadge" => self.application_set_badge(),
            "app.checkUpdate" => output(core.check_update().await?),
            "app.launchAtLogin" => output(core.launch_at_login(parse(self.params)?).await?),
            "app.installUpdate" => self.application_install_update().await,
            "settings.get" => self.settings_get(),
            "prefs.get" => self.preferences_get(),
            "prefs.set" => self.preferences_set().await,
            "app.presence" => self.application_presence(),
            "settings.update" => self.settings_update().await,
            _ => unknown(self.method),
        }
    }
    fn application_hello(self) -> Result<Output> {
        let Self {
            state,
            client,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        if connection.hello {
            return Err(bad_request("app.hello already completed"));
        }
        let params: HelloParams = parse(params)?;
        if params.protocol_version != PROTOCOL_VERSION {
            return Err(bad_request(format!(
                "Expected protocol version {PROTOCOL_VERSION}"
            )));
        }
        if client.remote() {
            connection.device = auth::DeviceInfo::from_hello(&params);
        }
        connection.hello = true;
        let relay = matches!(client, Client::Relay(_));
        connection.deflate = relay && params.deflate == Some(true);
        connection.tool_summaries = relay && params.tool_summaries == Some(true);
        connection.old_events = relay && params.new_events != Some(true);
        connection.content_only = params.content_only == Some(true);
        let mut info = core.app_info(client.remote());
        info.relay_actions_v1 = relay;
        output(info)
    }

    fn application_notify(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        core.notify(parse(params)?);
        empty()
    }

    fn application_set_badge(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let params: BadgeParams = parse(params)?;
        core.set_badge(params.count);
        empty()
    }

    async fn application_install_update(self) -> Result<Output> {
        let (core, elsewhere) = (self.state.core.clone(), self.client.remote());
        let params = parse(self.params)?;
        output(finish(async move { core.install_update(params, elsewhere).await }).await?)
    }

    fn settings_get(self) -> Result<Output> {
        let Self { state, .. } = self;
        let core = &state.core;

        output(core.home.settings())
    }

    fn preferences_get(self) -> Result<Output> {
        let Self { state, client, .. } = self;
        let core = &state.core;
        output(Prefs {
            prefs: core.home.prefs(client.device_key()),
        })
    }

    async fn preferences_set(self) -> Result<Output> {
        let Self {
            state,
            client,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: Prefs = parse(params)?;
        let device = client.device_key().to_owned();
        off_runtime(core, move |core| core.prefs_set(&device, params.prefs)).await?;
        empty()
    }

    fn application_presence(self) -> Result<Output> {
        let Self {
            state,
            connection,
            params,
            ..
        } = self;
        let core = &state.core;

        let params: PresenceParams = parse(params)?;
        if let Some(id) = connection.presence {
            core.set_presence(id, params.visible);
        }
        empty()
    }

    async fn settings_update(self) -> Result<Output> {
        let Self { state, params, .. } = self;
        let core = &state.core;

        let (core, params) = (core.clone(), parse(params)?);
        output(finish(async move { core.update_settings(params).await }).await?)
    }
}
