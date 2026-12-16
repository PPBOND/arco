use super::*;

pub(super) async fn run(
    mut commands: queue::UnboundedReceiver<Command>,
    mailbox: &Mailbox,
    mut stopping: oneshot::Receiver<()>,
    visible: bool,
) -> Result<()> {
    #[cfg(windows)]
    if let Some(target) = crate::remote_project::link::target() {
        return run_ssh(target, &mut commands, mailbox, &mut stopping, visible).await;
    }
    let trace = std::env::var_os("CPUI_TRACE").is_some();
    let core_started = Instant::now();
    let handle = crate::core_host::start().await?;
    trace_lifecycle(trace, "core-started", Some(core_started));
    mailbox
        .post(Update::Core(
            handle.embedded_core,
            tokio::runtime::Handle::current(),
        ))
        .await;
    let url = handle.url;
    #[cfg(windows)]
    let desktop_connector = handle
        .desktop_connector
        .filter(|_| std::env::var("CPUI_DIAGNOSTIC_TRANSPORT").as_deref() != Ok("websocket"));
    #[cfg(not(windows))]
    let desktop_connector: Option<arco_core::server::DesktopConnector> = None;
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
    visible: bool,
) -> Result<()> {
    use crate::remote_project::link::Link;
    let (link, session) = tokio::select! {
        r=Link::connect(target)=>r?,
        _=&mut *stopping=>return Ok(()),
    };
    let mut client = Client {
        socket: Socket::Ssh(Box::new(link)),
        mailbox,
        next: 0,
        desired: Default::default(),
    };
    let work = async {
        let info = client
            .call(
                "app.hello",
                json!({"clientName":"Arco SSH","protocolVersion":1,"session":session}),
            )
            .await?;
        client
            .call("app.presence", json!({"visible":visible}))
            .await?;
        mailbox.post(Update::Connected(info.result()?)).await;
        client.serve(commands).await
    };
    let result = tokio::select! {r=work=>r,_=stopping=>Ok(())};
    if let Socket::Ssh(link) = client.socket {
        link.close().await
    }
    result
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
    loop {
        if commands.is_closed() && commands.is_empty() {
            return Ok(());
        }
        let connecting = Instant::now();
        let result = async {
            let (socket, session) = endpoint.connect().await?;
            let mut client = Client {
                socket,
                mailbox,
                next: 0,
                desired: Default::default(),
            };
            let info = client
                .call(
                    "app.hello",
                    json!({"clientName":"Arco","protocolVersion":1,"session":session}),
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
            mailbox.post(Update::Connected(info.result()?)).await;
            client.serve(commands).await
        }
        .await;
        if result.is_ok() {
            return result;
        }
        mailbox
            .post(Update::Disconnected(format!("{}", result.unwrap_err())))
            .await;
        while let Ok(command) = commands.try_recv() {
            reject(
                mailbox,
                command,
                "delivery_unknown",
                "Connection lost; check the original receipt before sending again",
            )
            .await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

pub(super) async fn reject(mailbox: &Mailbox, command: Command, code: &str, message: &str) {
    match command {
        Command::Subscriptions(_) => {}
        Command::Rpc(id, "threads.sideChat", _) => {
            mailbox
                .post(Update::SideChatRejected(id, code.into(), message.into()))
                .await
        }
        Command::Rpc(_, "threads.closeSideChat", _) => {}
        Command::Rpc(id, ..) => {
            mailbox
                .post(Update::Rejected(id, code.into(), message.into()))
                .await
        }
        Command::Open(g, ..) | Command::Earlier(g, ..) => {
            mailbox
                .post(Update::ThreadFailed(g, code.into(), message.into()))
                .await
        }
        _ => mailbox.post(Update::Failed(message.into())).await,
    }
}
