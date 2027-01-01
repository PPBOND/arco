use super::*;

impl Auth {
    pub(crate) fn new() -> Self {
        let tailscale = OnceLock::new();
        if let Some(found) = Tailscale::find() {
            let _ = tailscale.set(found);
        }
        Self {
            relay: Default::default(),
            remote: RwLock::new(Remote {
                tailscale: TailscaleStatus {
                    installed: tailscale.get().is_some(),
                    running: false,
                    status_error: None,
                    dns_name: None,
                    https_ready: false,
                    serve_url: None,
                },
                external: None,
                lan: None,
                resume_error: None,
                pairing: None,
                attempts: VecDeque::new(),
                peer_attempts: HashMap::new(),
            }),
            tailscale,
            serve: AsyncMutex::new(None),
            lan: AsyncMutex::new(None),
            transition: AsyncMutex::new(()),
            changes: watch::channel(()).0,
        }
    }

    /// Tailscale may be installed while Arco runs, so a miss is looked up again.
    pub(super) fn tailscale(&self) -> Option<&Tailscale> {
        if self.tailscale.get().is_none()
            && let Some(found) = Tailscale::find()
        {
            let _ = self.tailscale.set(found);
        }
        self.tailscale.get()
    }

    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    pub(crate) fn allows(&self, host: &Authority, lan: bool) -> bool {
        self.remote.read().unwrap().allows(host, lan)
    }

    pub(crate) fn enable_remote_proxy(&self, origin: &str) -> Result<()> {
        let origin = ExternalOrigin::parse(origin)?;
        let mut remote = self.remote.write().unwrap();
        remote.external = Some(origin);
        Ok(())
    }

    pub(crate) async fn watch_serve(&self, state: &HttpState) {
        let mut changes = self.changes();
        loop {
            let exited = self
                .serve
                .lock()
                .await
                .as_ref()
                .map(|entry| entry.process.wait());
            if let Some(exited) = exited {
                tokio::select! {
                    _ = exited => {
                        let mut serve = self.serve.lock().await;
                        self.reap_serve(state, &mut serve);
                    }
                    _ = changes.changed() => {}
                }
            } else if changes.changed().await.is_err() {
                return;
            }
        }
    }

    pub(super) fn reap_serve(&self, state: &HttpState, serve: &mut Option<Serve>) {
        if !serve
            .as_ref()
            .is_some_and(|entry| entry.process.has_exited())
        {
            return;
        }
        serve.take();
        {
            let mut remote = self.remote.write().unwrap();
            remote.tailscale.serve_url = None;
            remote.pairing = None;
            self.changes.send_replace(());
        }
        state.core.publish(ServerEvent::RemoteUpdated {
            status: status(state, None),
        });
    }

    pub(crate) async fn refresh(&self, state: &HttpState) {
        let mut serve = self.serve.lock().await;
        if let Some(tailscale) = self.tailscale() {
            let mut status = tailscale.status().await;
            self.reap_serve(state, &mut serve);
            if let Some(entry) = serve.as_ref().filter(|_| status.running) {
                status.serve_url = Some(entry.url.clone());
            }
            let mut remote = self.remote.write().unwrap();
            if remote.tailscale.serve_url != status.serve_url {
                remote.pairing = None;
                self.changes.send_replace(());
            }
            remote.tailscale = status;
        }
    }

    /// Applies a remote access change the user made and remembers it for the next launch.
    pub(crate) async fn change(&self, state: &HttpState, params: RemoteSetParams) -> Result<()> {
        let _transition = self.transition.lock().await;
        self.set(state, params.clone(), None).await?;
        let relay = params.enabled && params.relay_profile_id.is_some();
        let lan_address = self
            .remote
            .read()
            .unwrap()
            .lan
            .as_ref()
            .map(|authority| authority.host().to_owned());
        state.core.home.change_state(|home| {
            if let Some(id) = params.relay_profile_id.as_ref().filter(|_| params.enabled) {
                home.saved_relay = Some(id.clone());
            } else if home.saved_relay.is_none() {
                home.saved_relay = home
                    .remote
                    .as_ref()
                    .and_then(|p| p.relay_profile_id.clone());
            }
            home.remote = params.enabled.then_some(params);
            home.lan_address = lan_address;
        })?;
        if relay {
            let home = &state.core.home;
            let settings = home.settings_snapshot();
            // Only a successful Connect opts in. A saved key alone is not consent.
            if settings.relay_resume.is_none() {
                let mut next = (*settings).clone();
                next.relay_resume = Some(true);
                home.commit_settings(&settings, &next)?;
            }
        }
        Ok(())
    }

    /// `lan_address` pins local network access to the address it was turned on at.
    pub(super) async fn set(
        &self,
        state: &HttpState,
        params: RemoteSetParams,
        lan_address: Option<Ipv4Addr>,
    ) -> Result<()> {
        let external = Self::external_origin(&params)?;
        let keep_serve = params.enabled && params.tailscale_serve;
        let keep_lan = params.enabled && params.lan;
        let mut serve = self.serve.lock().await;
        let mut lan = self.lan.lock().await;
        self.reap_serve(state, &mut serve);
        let tailscale = self.tailscale();
        let mut status = match tailscale {
            Some(tailscale) => tailscale.status().await,
            None => self.remote.read().unwrap().tailscale.clone(),
        };
        // Bring the chosen method up before taking the others down, so a failure changes nothing.
        if keep_lan && lan.is_none() {
            let router = state
                .lan_router
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| bad_request("Arco is not serving"))?;
            *lan = Some(LanServer::start(router, state.address.port(), lan_address).await?);
        }
        if keep_serve {
            let tailscale = tailscale.ok_or_else(|| bad_request("Tailscale CLI not found"))?;
            let dns = status
                .dns_name
                .as_deref()
                .filter(|_| status.running)
                .ok_or_else(|| bad_request("Tailscale is not running or has no DNS name"))?;
            self.reap_serve(state, &mut serve);
            if serve.is_none() {
                *serve = Some(tailscale.start(dns, state.address).await?);
            }
        }
        status.serve_url = serve
            .as_ref()
            .filter(|_| keep_serve)
            .map(|entry| entry.url.clone());
        let lan_authority = lan
            .as_ref()
            .filter(|_| keep_lan)
            .map(|server| server.authority.clone());
        self.relay.activate(
            state,
            params
                .relay_profile_id
                .as_deref()
                .filter(|_| params.enabled),
        )?;
        self.publish_remote(status, external, lan_authority);
        // Clients of the methods that went away are already rejected; now stop serving them.
        if !keep_lan && let Some(owned) = lan.take() {
            owned.stop().await;
        }
        if !keep_serve && let Some(owned) = serve.take() {
            owned.process.kill().await.map_err(crate::internal)?;
        }
        Ok(())
    }

    fn external_origin(params: &RemoteSetParams) -> Result<Option<ExternalOrigin>> {
        let methods = [
            params.relay_profile_id.is_some(),
            params.tailscale_serve,
            params.external_url.is_some(),
            params.lan,
        ];
        if params.enabled && methods.into_iter().filter(|&chosen| chosen).count() != 1 {
            return Err(bad_request("Choose one remote connection method"));
        }
        let external = match params.external_url.as_deref().filter(|_| params.enabled) {
            Some(url) => Some(ExternalOrigin::parse(url)?),
            None => None,
        };
        Ok(external)
    }

    fn publish_remote(
        &self,
        status: TailscaleStatus,
        external: Option<ExternalOrigin>,
        lan_authority: Option<Authority>,
    ) {
        let mut remote = self.remote.write().unwrap();
        if remote.tailscale.serve_url != status.serve_url
            || remote.external.as_ref().map(|origin| &origin.url)
                != external.as_ref().map(|origin| &origin.url)
            || remote.lan != lan_authority
        {
            remote.pairing = None;
        }
        remote.tailscale = status;
        remote.external = external;
        remote.lan = lan_authority;
        remote.resume_error = None;
        self.changes.send_replace(());
    }

    /// Turns remote access back on the way it was when Arco last quit, if the user asked for that.
    /// Tailscale or the network may still be coming up right after sign-in, so this retries briefly.
    pub(crate) async fn resume(&self, state: &HttpState) {
        let home = &state.core.home;
        let returns = home.read_state(|home| home.remote_returns);
        if returns && let Err(error) = home.change_state(|home| home.remote_returns = false) {
            home.log(&format!(
                "Could not note that remote access came back: {error}"
            ));
        }
        let mut failure = None;
        for attempt in 0..RESUME_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(RESUME_RETRY).await;
            }
            let _transition = self.transition.lock().await;
            let (params, lan_address) = state
                .core
                .home
                .read_state(|home| (home.remote.clone(), home.lan_address.clone()));
            let Some(params) = params else {
                return;
            };
            let settings = home.settings_snapshot();
            let resume = if params.relay_profile_id.is_some() {
                settings.relay_resume.unwrap_or(settings.remote_resume)
            } else {
                settings.remote_resume
            };
            if !returns && !resume {
                return;
            }
            if self.remote.read().unwrap().enabled() || self.relay.active() {
                return;
            }
            let lan_address = lan_address.and_then(|address| address.parse().ok());
            if params.lan && lan_address.is_none() {
                failure = Some("Turn local network access on again in Settings".to_owned());
                break;
            }
            match self.set(state, params, lan_address).await {
                Ok(()) => {
                    state.core.publish(ServerEvent::RemoteUpdated {
                        status: status(state, None),
                    });
                    return;
                }
                Err(error) => failure = Some(error.message),
            }
        }
        let Some(failure) = failure else { return };
        state
            .core
            .home
            .log(&format!("Could not turn remote access back on: {failure}"));
        self.remote.write().unwrap().resume_error = Some(failure);
        state.core.publish(ServerEvent::RemoteUpdated {
            status: status(state, None),
        });
    }

    pub(crate) async fn stop(&self) {
        if let Some(owned) = self.serve.lock().await.take() {
            let _ = owned.process.kill().await;
        }
        if let Some(owned) = self.lan.lock().await.take() {
            owned.stop().await;
        }
    }

    pub(crate) fn client(
        &self,
        state: &HttpState,
        token: &str,
        host: &RequestHost,
    ) -> Option<Client> {
        let client = match host {
            RequestHost::Local => Client::Local {
                token_hash: device_token_hash(token),
            },
            RequestHost::Remote(authority) | RequestHost::Lan(authority) => {
                let (id, token) = token.split_once('.')?;
                Client::Remote {
                    id: id.into(),
                    token_hash: device_token_hash(token),
                    authority: authority.clone(),
                    lan: matches!(host, RequestHost::Lan(_)),
                }
            }
        };
        client.valid(state).then_some(client)
    }

    pub(crate) fn create_pairing(&self) -> Result<Pairing> {
        let mut remote = self.remote.write().unwrap();
        let address = remote
            .external
            .as_ref()
            .map(|origin| origin.url.clone())
            .or_else(|| remote.tailscale.serve_url.clone())
            .or_else(|| remote.lan_url())
            .ok_or_else(|| bad_request("Start a remote connection before pairing a device"))?;
        let code = secret(4)?;
        let pairing = Pairing {
            url: Some(format!("{address}/#pair={code}")),
            code,
            expires_at: now() + PAIR_TTL,
        };
        remote.pairing = Some(pairing.clone());
        remote.attempts.clear();
        remote.peer_attempts.clear();
        Ok(pairing)
    }

    pub(super) fn exchange(
        &self,
        home: &Home,
        request: PairRequest,
        peer: IpAddr,
        authority: &Authority,
        lan: bool,
    ) -> Result<Option<String>> {
        let name = request.device_name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return Err(bad_request("Enter a device name of up to 100 characters"));
        }
        let proposed = request
            .proposed_session
            .as_deref()
            .map(parse_proposed_session)
            .transpose()?;
        let mut remote = self.remote.write().unwrap();
        if !remote.allows(authority, lan) {
            return Err(AgentError::new(
                ErrorCode::Unauthorized,
                "Remote access is disabled",
            ));
        }
        if let Some((id, token)) = proposed {
            let hash = device_token_hash(token);
            if home.read_state(|state| {
                state
                    .devices
                    .get(id)
                    .is_some_and(|device| device.lan == lan && equal(&device.token_hash, &hash))
            }) {
                return Ok(request.proposed_session);
            }
        }
        let current = Instant::now();
        Self::expire_attempts(&mut remote, &current);
        if remote.attempts.len() >= PAIR_GLOBAL_LIMIT
            || remote.peer_attempts.get(&peer).copied().unwrap_or_default() >= PAIR_PEER_LIMIT
        {
            return Ok(None);
        }
        remote.attempts.push_back((current, peer));
        *remote.peer_attempts.entry(peer).or_default() += 1;
        let timestamp = now();
        if !remote.pairing.as_ref().is_some_and(|pairing| {
            pairing.expires_at > timestamp && equal(&pairing.code, request.code.trim())
        }) {
            return Err(AgentError::new(
                ErrorCode::Unauthorized,
                "Invalid or expired pairing code",
            ));
        }
        let (id, token) = match proposed {
            Some((id, token)) => (id.to_owned(), token.to_owned()),
            None => (secret(16)?, secret(32)?),
        };
        let device = Self::new_device(&token, lan, &id, name, timestamp);
        Self::persist_device(home, &id, device, remote, &token)
    }

    fn expire_attempts(
        remote: &mut std::sync::RwLockWriteGuard<'_, crate::server::auth::Remote>,
        current: &std::time::Instant,
    ) {
        while remote
            .attempts
            .front()
            .is_some_and(|(previous, _)| current.duration_since(*previous) >= PAIR_WINDOW)
        {
            let (_, expired_peer) = remote.attempts.pop_front().unwrap();
            let count = remote.peer_attempts.get_mut(&expired_peer).unwrap();
            *count -= 1;
            if *count == 0 {
                remote.peer_attempts.remove(&expired_peer);
            }
        }
    }

    fn persist_device(
        home: &Home,
        id: &str,
        device: crate::home::Device,
        mut remote: std::sync::RwLockWriteGuard<'_, crate::server::auth::Remote>,
        token: &str,
    ) -> Result<Option<String>> {
        let inserted = home.change_state(|state| {
            let std::collections::btree_map::Entry::Vacant(entry) =
                state.devices.entry(id.to_owned())
            else {
                return false;
            };
            entry.insert(device);
            true
        })?;
        if !inserted {
            return Err(bad_request("The proposed device ID is already in use"));
        }
        remote.pairing.take();
        Ok(Some(format!("{id}.{token}")))
    }

    fn new_device(
        token: &str,
        lan: bool,
        id: &str,
        name: &str,
        timestamp: i64,
    ) -> crate::home::Device {
        Device {
            token_hash: device_token_hash(token),
            lan,
            details: RemoteDevice {
                platform: None,
                model: None,
                id: id.to_owned(),
                name: name.into(),
                created_at: timestamp,
                last_seen_at: None,
                current: false,
            },
        }
    }
}
