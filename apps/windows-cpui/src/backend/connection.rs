use super::*;

pub(super) async fn run(
    target: Target,
    mut commands: queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    mut stopping: oneshot::Receiver<()>,
    visible: bool,
) -> Result<()> {
    match target {
        Target::Local => {}
        #[cfg(windows)]
        Target::Computer(computer) => {
            return run_computer(&computer, &mut commands, mailbox, &mut stopping).await;
        }
    }
    #[cfg(windows)]
    if let Some(target) = crate::remote_project::link::target() {
        return run_ssh(target, &mut commands, mailbox, &mut stopping).await;
    }
    let trace = std::env::var_os("CPUI_TRACE").is_some();
    let core_started = Instant::now();
    let handle = crate::core_host::start().await?;
    trace_lifecycle(trace, "core-started", Some(core_started));
    // Start the single draft owner as soon as the embedded home is known,
    // in parallel with the handshake and native window creation.
    let drafts = handle.embedded_core.upgrade().map(|core| {
        Box::new(crate::drafts::Worker::start(
            core.home.root().join("native-drafts-v1"),
            mailbox.waker.clone(),
        ))
    });
    mailbox
        .post(Update::Core(
            handle.embedded_core,
            tokio::runtime::Handle::current(),
            drafts,
        ))
        .await;
    let url = handle.url;
    let desktop_connector = handle
        .desktop_connector
        .filter(|_| std::env::var("CPUI_DIAGNOSTIC_TRANSPORT").as_deref() != Ok("websocket"));
    let mut shutdown = handle.shutdown;
    let mut badge = handle.badge_rx;
    let mut language = handle.language_rx;
    let mut notifications = handle.notify_rx;
    drop(handle.theme_rx);
    post_initial_status(mailbox, &badge, &language).await;
    let work = connect_local(
        desktop_connector,
        &url,
        &mut commands,
        mailbox,
        visible,
        trace,
    );
    let completion = wait_for_shutdown(shutdown.as_mut());
    let desktop = forward_notifications(mailbox, &mut badge, &mut language, &mut notifications);
    let result = tokio::select! {
        result=work=>result,
        _=&mut stopping=>{
            trace_lifecycle(trace, "backend-stop-received", None);
            Ok(())
        },
        _=completion=>Err(anyhow::anyhow!("Core stopped")),
        _=desktop=>unreachable!(),
    };
    if let Some(shutdown) = shutdown {
        let stopping = Instant::now();
        trace_lifecycle(trace, "backend-core-stop-begin", None);
        shutdown.stop().await;
        trace_lifecycle(trace, "backend-core-stop-end", Some(stopping));
    }
    result
}

#[cfg(windows)]
async fn run_ssh(
    target: &crate::remote_project::link::Target,
    commands: &mut queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    stopping: &mut oneshot::Receiver<()>,
) -> Result<()> {
    use crate::remote_project::link::Link;
    let (link, session) = tokio::select! {
        r=Link::connect(target)=>r?,
        _=&mut *stopping=>return Ok(()),
    };
    let mut client = Client::new(Socket::Ssh(Box::new(link)), mailbox);
    let work = async {
        let info = client
            .call(
                "app.hello",
                json!({"clientName":"Arco SSH","protocolVersion":1,"session":session}),
            )
            .await?;
        // Connected publishes the current presence; do not wait for another SSH round trip.
        client.remote_history = true;
        mailbox.post(Update::Connected(info.result()?)).await;
        client.serve(commands).await
    };
    let result = tokio::select! {r=work=>r,_=stopping=>Ok(())};
    if let Socket::Ssh(link) = client.socket {
        link.close().await
    }
    result
}

/// Serves a paired computer over the relay with the same requests as the local core. A dropped
/// circuit reconnects with jittered backoff and the view keeps its last snapshot. A failed identity
/// check, a missing card or an incompatible host stops until the user reconnects.
#[cfg(windows)]
async fn run_computer(
    computer: &crate::relay::Computer,
    commands: &mut queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    stopping: &mut oneshot::Receiver<()>,
) -> Result<()> {
    use arco_mobile::Failure;
    let mut failures = 0u32;
    loop {
        computer.latency.clear();
        let setup = tokio::select! {
            result = open_computer(computer, mailbox) => result,
            _ = &mut *stopping => return Ok(()),
        };
        let failure = match setup {
            Ok((mut client, info)) => {
                if failures != 0 {
                    mailbox.tx.wait_for_disconnect().await;
                    reject_queued(commands, mailbox).await;
                }
                failures = 0;
                let mut reads = info
                    .content_connections
                    .then(|| content::Reads::attach(&mut client));
                mailbox.post(Update::Connected(info)).await;
                let content = async {
                    if let Some(reads) = &mut reads {
                        reads
                            .serve(async || open_content(computer, mailbox).await)
                            .await;
                    }
                    std::future::pending::<()>().await;
                };
                let served = tokio::select! {
                    result = client.serve(commands) => result,
                    _ = content => unreachable!(),
                    _ = &mut *stopping => return Ok(()),
                };
                let Err(error) = served else {
                    return Ok(());
                };
                let reason = format!("{error:#}");
                if let Some(reads) = reads {
                    reads.reject(mailbox, &reason).await;
                }
                computer.latency.clear();
                mailbox.post(Update::Disconnected(reason)).await;
                Failure::TransportClosed
            }
            Err(failure) => failure,
        };
        reject_queued(commands, mailbox).await;
        mailbox.post(Update::Computer(failure)).await;
        if matches!(
            failure,
            Failure::UntrustedKey | Failure::Locked | Failure::UnsupportedVersion
        ) {
            bail!("The paired computer cannot be used: {failure:?}");
        }
        // 0.5 s doubling to 16 s, plus up to half again so hosts are not dialed in step.
        let base = 500u64 << failures.min(5);
        failures = failures.saturating_add(1);
        let delay = base + (uuid::Uuid::new_v4().as_u128() as u64) % (base / 2 + 1);
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(delay)) => {}
            _ = &mut *stopping => return Ok(()),
        }
    }
}

/// Verifies the circuit and the host before the view sends anything else. The relay
/// authenticated this device, so hello carries no local session. Presence follows from the view
/// with its first requests, so connecting waits for one round trip less.
#[cfg(windows)]
async fn open_computer<'a>(
    computer: &crate::relay::Computer,
    mailbox: &'a Mailbox,
) -> std::result::Result<(Client<'a>, arco_proto::rpc::AppInfo), arco_mobile::Failure> {
    use arco_mobile::Failure;
    let paired = computer.connect().await?;
    let device = paired.connection.device_id().to_owned();
    let mut client = Client::new(Socket::Relay(Box::new(paired.connection)), mailbox);
    let mut relay = relay_guards::Relay::new(device);
    relay.latency = computer.latency.clone();
    client.relay = Some(Box::new(relay));
    let started = Instant::now();
    let hello = client
        .call(
            "app.hello",
            json!({"clientName":"Arco","devicePlatform":"windows","deflate":true,"newEvents":true,
                "protocolVersion":arco_proto::PROTOCOL_VERSION}),
        )
        .await
        .map_err(|_| Failure::HostUnavailable)?;
    let info: arco_proto::rpc::AppInfo = hello.result().map_err(|_| Failure::UnsupportedVersion)?;
    if !info.remote_client
        || info.protocol_version != arco_proto::PROTOCOL_VERSION
        || !info.relay_actions_v1
    {
        return Err(Failure::UnsupportedVersion);
    }
    computer.latency.record(started.elapsed());
    Ok((client, info))
}

/// The second circuit of a computer that [`open_computer`] verified.
#[cfg(windows)]
async fn open_content<'a>(
    computer: &crate::relay::Computer,
    mailbox: &'a Mailbox,
) -> Result<Client<'a>> {
    let paired = computer
        .connect()
        .await
        .map_err(|failure| anyhow::anyhow!("{failure:?}"))?;
    let mut client = Client::new(Socket::Relay(Box::new(paired.connection)), mailbox);
    client.remote_history = true;
    client
        .call(
            "app.hello",
            json!({"clientName":"Arco","devicePlatform":"windows","deflate":true,"contentOnly":true,
                "protocolVersion":arco_proto::PROTOCOL_VERSION}),
        )
        .await?;
    Ok(client)
}

async fn wait_for_shutdown(shutdown: Option<&mut crate::core_host::ShutdownHandle>) {
    if let Some(shutdown) = shutdown {
        shutdown.stopped().await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn connect_local(
    desktop_connector: Option<arco_core::server::DesktopConnector>,
    url: &str,
    commands: &mut queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    visible: bool,
    trace: bool,
) -> Result<()> {
    if let Some(connector) = desktop_connector {
        trace_lifecycle(trace, "transport-in-process", None);
        return connections(Endpoint::Desktop(connector), commands, mailbox, visible).await;
    }
    let (auth_url, socket_url, token) = api_urls(url)?;
    trace_lifecycle(trace, "transport-websocket", None);
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let authenticating = Instant::now();
    let auth = loop {
        let result = authenticate(&http, &auth_url, &token).await;
        match result {
            Ok(auth) => break auth,
            Err(error) => {
                mailbox
                    .post(Update::Disconnected(format!("{error:#}")))
                    .await;
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    };
    trace_lifecycle(trace, "local-http-authenticated", Some(authenticating));
    connections(
        Endpoint::Web(socket_url, json!(auth.session)),
        commands,
        mailbox,
        visible,
    )
    .await
}

async fn authenticate(
    http: &reqwest::Client,
    auth_url: &str,
    token: &str,
) -> Result<arco_proto::rpc::AuthSession> {
    let auth = http
        .post(auth_url)
        .json(&json!({"token":token}))
        .send()
        .await?
        .error_for_status()?
        .json::<arco_proto::rpc::AuthSession>()
        .await?;
    if auth.remote_client || auth.session.is_empty() || auth.session.len() > 4096 {
        bail!("The desktop requires a valid local core session");
    }
    Ok::<_, anyhow::Error>(auth)
}

type Badge = Option<watch::Receiver<u32>>;
type Language = Option<watch::Receiver<Option<String>>>;
async fn post_initial_status(mailbox: &Mailbox, badge: &Badge, language: &Language) {
    if let Some(badge) = badge {
        let count = *badge.borrow();
        mailbox.post(Update::Badge(count)).await;
    }
    if let Some(language) = language {
        let locale = language.borrow().clone();
        mailbox.post(Update::Language(locale)).await;
    }
}

async fn forward_notifications(
    mailbox: &Mailbox,
    badge: &mut Badge,
    language: &mut Language,
    notifications: &mut Option<tokio::sync::broadcast::Receiver<arco_proto::rpc::NotifyParams>>,
) {
    loop {
        tokio::select! {
            count = watch_change(badge) => mailbox.post(Update::Badge(count)).await,
            locale = watch_change(language) => mailbox.post(Update::Language(locale)).await,
            notification = next_notification(notifications) => mailbox.post(Update::Notify(notification)).await,
        }
    }
}

pub(super) async fn watch_change<T: Clone>(rx: &mut Option<tokio::sync::watch::Receiver<T>>) -> T {
    loop {
        if let Some(receiver) = rx {
            if receiver.changed().await.is_ok() {
                return receiver.borrow_and_update().clone();
            }
            *rx = None;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

pub(super) async fn next_notification(
    rx: &mut Option<tokio::sync::broadcast::Receiver<arco_proto::rpc::NotifyParams>>,
) -> arco_proto::rpc::NotifyParams {
    loop {
        if let Some(receiver) = rx {
            match receiver.recv().await {
                Ok(notification) => return notification,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => *rx = None,
            }
        } else {
            std::future::pending::<()>().await;
        }
    }
}

pub(super) fn api_urls(input: &str) -> Result<(String, String, String)> {
    let url = reqwest::Url::parse(input).context("Invalid desktop core URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("Desktop core URL must use HTTP or HTTPS");
    }
    let token = url
        .fragment()
        .and_then(|s| s.strip_prefix("token="))
        .filter(|s| !s.is_empty())
        .context("Missing local launch token")?
        .to_owned();
    let origin = url.origin().ascii_serialization();
    let socket = origin.replacen("http", "ws", 1);
    Ok((
        format!("{origin}/api/auth/local"),
        format!("{socket}/api/ws"),
        token,
    ))
}

pub(super) async fn connections(
    endpoint: Endpoint,
    commands: &mut queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    visible: bool,
) -> Result<()> {
    let mut first_desktop = matches!(endpoint, Endpoint::Desktop(_));
    let mut reconnecting = false;
    loop {
        if commands.is_closed() && commands.is_empty() {
            return Ok(());
        }
        let connecting = Instant::now();
        let result = async {
            let (socket, session) = endpoint.connect().await?;
            let mut client = Client::new(socket, mailbox);
            let info = client
                .call(
                    "app.hello",
                    json!({"clientName":"Arco","devicePlatform":std::env::consts::OS,"protocolVersion":1,"session":session}),
                )
                .await?;
            client
                .call("app.presence", json!({"visible":visible}))
                .await?;
            trace_lifecycle(
                std::env::var_os("CPUI_TRACE").is_some(),
                "endpoint-hello-complete",
                Some(connecting),
            );
            let info: arco_proto::rpc::AppInfo = info.result()?;
            client.remote_history = info.remote_client;
            // Use the authenticated in-process stream while the first window
            // is being built. Never serialize another RTT on network paths.
            let ready = if std::mem::take(&mut first_desktop) && !info.remote_client {
                let prefs = client.call("prefs.get", json!({})).await?.result::<Value>()?;
                Update::DesktopReady(info, prefs)
            } else {
                Update::Connected(info)
            };
            if reconnecting {
                mailbox.tx.wait_for_disconnect().await;
                reject_queued(commands, mailbox).await;
            }
            mailbox.post(ready).await;
            client.serve(commands).await
        }
        .await;
        if result.is_ok() {
            return result;
        }
        mailbox
            .post(Update::Disconnected(format!("{}", result.unwrap_err())))
            .await;
        reconnecting = true;
        reject_queued(commands, mailbox).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

const NOT_SENT: &str = "The connection closed before this request was sent.";

// Client::serve settles in-flight requests as uncertain. Anything left in the queue, including
// commands handed over during backoff or the next handshake, never reached the transport.
async fn reject_queued(commands: &mut queue::UnboundedReceiver<Command>, mailbox: &Mailbox) {
    while let Ok(command) = commands.try_recv() {
        reject(mailbox, &command, "not_sent", NOT_SENT).await;
    }
}

pub(super) async fn reject(mailbox: &Mailbox, command: &Command, code: &str, message: &str) {
    match *command {
        Command::Subscriptions(_) => {}
        Command::Rpc(id, "threads.sideChat", _) => {
            mailbox
                .post(Update::SideChatRejected(id, code.into(), message.into()))
                .await
        }
        Command::Rpc(_, "threads.closeSideChat", _) => {}
        Command::Rpc(id, ..) | Command::Submission(id, ..) => {
            mailbox
                .post(Update::Rejected(id, code.into(), message.into()))
                .await
        }
        Command::Open(g, ..) | Command::Reopen(g, ..) | Command::Earlier(g, ..) => {
            mailbox
                .post(Update::ThreadFailed(g, code.into(), message.into()))
                .await
        }
        _ => mailbox.post(Update::Failed(message.into())).await,
    }
}
