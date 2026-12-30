use super::*;

impl Server {
    pub async fn bind(core: Arc<Core>, port: Option<u16>) -> Result<Self> {
        let configured = port.or_else(|| {
            let port = core.home.settings_snapshot().port;
            (port != 0).then_some(port)
        });
        let listener = bind_loopback(configured).await.map_err(internal)?;
        let address = listener.local_addr().map_err(internal)?;
        let (stop, stopping) = watch::channel(false);
        core.child_tools.listen(address);
        core.computer_tools.listen(address);
        let state = Arc::new(HttpState {
            core,
            auth: auth::Auth::new(),
            address,
            web_dir: std::env::var_os("ARCO_WEB_DIR").map(PathBuf::from),
            stopping,
            starts: rpc::StartReceipts::default(),
            lan_router: Mutex::new(None),
        });
        Ok(Self {
            listener,
            state,
            stop,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.state.address
    }

    pub fn local_url(&self) -> String {
        format!(
            "http://{}/#token={}",
            self.address(),
            self.state.core.home.local_token()
        )
    }

    pub fn desktop_connector(&self) -> Result<DesktopConnector> {
        DesktopConnector::new(self.state.clone())
    }

    pub fn enable_remote_proxy(&mut self, origin: &str) -> Result<()> {
        self.state.auth.enable_remote_proxy(origin)
    }

    pub async fn serve(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let core = self.state.core.clone();
        let state = self.state.clone();
        let app = Router::new()
            .route("/api/health", get(health))
            .route("/api/auth/local", post(auth::local))
            .route("/api/auth/pair", post(auth::pair))
            .route("/api/auth/session", get(auth::session))
            .route("/api/ws", get(upgrade))
            .route(crate::sessions::CHILD_TOOLS_PATH, post(child_tools))
            .route(
                crate::computer::PATH,
                post(computer_tools).layer(axum::extract::DefaultBodyLimit::max(256 * 1024)),
            )
            .fallback(static_ui)
            .layer(middleware::from_fn_with_state(state.clone(), check_origin))
            .with_state(self.state);
        *state.lan_router.lock().unwrap() =
            Some(app.clone().layer(axum::Extension(lan::LanListener)));
        let history = tokio::spawn(core.clone().history_worker());
        let relay = tokio::spawn(relay::supervise(state.clone()));
        let sessions = tokio::spawn(core.clone().session_worker());
        let rate_limits = tokio::spawn(core.clone().rate_limits_worker());
        let serve_watch = tokio::spawn({
            let state = state.clone();
            async move { state.auth.watch_serve(&state).await }
        });
        let resume = tokio::spawn({
            let state = state.clone();
            async move { state.auth.resume(&state).await }
        });
        let stopping_core = core.clone();
        let result = axum::serve(
            self.listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown.await;
            // Graceful shutdown waits for HTTP responses. Stop any approval,
            // download or driver exchange that is keeping a response open.
            stopping_core.begin_shutdown();
            self.stop.send_replace(true);
        })
        .await;
        resume.abort();
        relay.abort();
        let _ = relay.await;
        let _ = resume.await;
        serve_watch.abort();
        let _ = serve_watch.await;
        state.lan_router.lock().unwrap().take();
        state.auth.stop().await;
        history.abort();
        sessions.abort();
        rate_limits.abort();
        let _ = history.await;
        let _ = sessions.await;
        let _ = rate_limits.await;
        if tokio::time::timeout(Duration::from_secs(5), core.shutdown())
            .await
            .is_err()
        {
            core.home.log("Timed out shutting down the core and agents");
        }
        result
    }
}

pub(super) async fn bind_loopback(port: Option<u16>) -> io::Result<TcpListener> {
    if let Some(port) = port {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await;
    }
    for port in DEFAULT_PORT..=u16::MAX {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "No free Arco port",
    ))
}

pub(super) async fn health() -> Json<serde_json::Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

pub(super) async fn check_origin(
    State(state): State<Arc<HttpState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let lan = request.extensions().get::<lan::LanListener>().is_some();
    let headers = request.headers();
    let Some(host) = authority(headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let kind = if lan {
        if !state.auth.allows(&host, true) {
            return StatusCode::FORBIDDEN.into_response();
        }
        RequestHost::Lan(host.clone())
    } else if matches!(
        host.host().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    ) {
        RequestHost::Local
    } else if state.auth.allows(&host, false) {
        RequestHost::Remote(host.clone())
    } else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if let Some(origin) = headers.get(header::ORIGIN) {
        let same_origin = origin
            .to_str()
            .ok()
            .and_then(|value| value.parse::<Uri>().ok())
            .is_some_and(|origin| {
                matches!(
                    (&kind, origin.scheme_str()),
                    (RequestHost::Local, Some("http" | "https"))
                        | (RequestHost::Remote(_), Some("https"))
                        | (RequestHost::Lan(_), Some("http"))
                ) && origin
                    .path_and_query()
                    .is_none_or(|path| path.as_str() == "/")
                    && origin
                        .authority()
                        .is_some_and(|origin| origin.as_str().eq_ignore_ascii_case(host.as_str()))
            });
        if !same_origin || headers.get_all(header::ORIGIN).iter().count() != 1 {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    request.extensions_mut().insert(kind);
    next.run(request).await
}

pub(super) fn authority(headers: &HeaderMap) -> Option<Authority> {
    if headers.get_all(header::HOST).iter().count() != 1 {
        return None;
    }
    let host: Authority = headers.get(header::HOST)?.to_str().ok()?.parse().ok()?;
    (!host.as_str().contains('@')).then_some(host)
}

async fn computer_tools(
    State(state): State<Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .filter(|_| matches!(host, RequestHost::Local))
        .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
    let Some(grant) = token.and_then(|s| state.core.computer_tools.find(s)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(message) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match state.core.answer_computer(&grant, message).await {
        // Serializing a full-window PNG can monopolize a runtime worker.
        Some(result)
            if result["result"]["content"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["data"].as_str().is_some_and(|s| s.len() > 128 * 1024))
            }) =>
        {
            tokio::task::spawn_blocking(move || Json(result).into_response())
                .await
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Some(result) => Json(result).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// The child tools, for agents that Arco started on this computer.
pub(super) async fn child_tools(
    State(state): State<Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .filter(|_| matches!(host, RequestHost::Local))
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
    let Some(grant) = token.and_then(|token| state.core.child_tools.find(token)) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(message) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let core = state.core.clone();
    // Dropped with this request, which tells the call that nobody waits for its answer any more.
    let (_client, hung_up) = tokio::sync::watch::channel(());
    // A client that gives up must not leave a child that was started only halfway.
    let answer =
        tokio::spawn(async move { core.answer_child_client(&grant, message, hung_up).await });
    match answer.await {
        Ok(Some(answer)) => Json(answer).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(super) async fn upgrade(
    State(state): State<Arc<HttpState>>,
    axum::Extension(host): axum::Extension<RequestHost>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade
        .max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| websocket(Socket::Web(Box::new(socket)), state, host))
}

pub(super) async fn handshake(
    socket: &mut Socket,
    state: &Arc<HttpState>,
    host: RequestHost,
    connection: &mut rpc::Connection,
) -> Option<auth::Client> {
    loop {
        let request = match socket.recv().await?.ok()? {
            Message::Text(text) => serde_json::from_str::<RpcRequest>(&text).ok()?,
            Message::Close(_) => return None,
            _ => continue,
        };
        let client = (request.method == "app.hello")
            .then(|| serde_json::from_value::<HelloParams>(request.params.clone()).ok())
            .flatten()
            .and_then(|params| state.auth.client(state, params.session.as_deref()?, &host));
        let response = if let Some(client) = &client {
            let response = rpc::dispatch(state, client, connection, request).await;
            client.record_connection(state, connection).await;
            response
        } else {
            rpc::Response {
                id: request.id,
                error: Some(
                    arco_agent_api::AgentError::new(
                        ErrorCode::Unauthorized,
                        "Call app.hello with a valid session",
                    )
                    .into(),
                ),
                result: None,
            }
        };
        socket.send(DesktopFrame::reply(response)).await.ok()?;
        if connection.hello {
            return client;
        }
    }
}

impl InteractiveSearch {
    pub(super) fn replace(&mut self) -> arco_agent_api::blocking::Cancellation {
        self.0.cancel();
        self.0 = Default::default();
        self.0.clone()
    }
}

impl Drop for InteractiveSearch {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
