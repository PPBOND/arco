use std::{
    sync::{Arc, OnceLock, Weak},
    time::Instant,
};

use super::host_runtime::Url;
use super::host_runtime::spawn;
use anyhow::Context;
use anyhow::anyhow;
use arco_core::home::Home;
use arco_core::registry::Registry;
use arco_core::server::Server;
use arco_core::{Core, WindowTheme};
use arco_proto::rpc::NotifyParams;
use tokio::sync::{broadcast, oneshot, watch};

pub struct ShutdownHandle {
    trigger: Option<oneshot::Sender<()>>,
    done: watch::Receiver<bool>,
}

fn startup_phase(phase: &str, started: Instant) {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("CPUI_TRACE").is_some()) {
        eprintln!(
            "arco-host: startup phase={phase} elapsed_ms={:.3}",
            started.elapsed().as_secs_f64() * 1000.
        );
    }
}

impl ShutdownHandle {
    pub async fn stop(mut self) {
        if let Some(trigger) = self.trigger.take() {
            let _ = trigger.send(());
        }
        self.stopped().await;
    }

    pub async fn stopped(&mut self) {
        let _ = self.done.wait_for(|done| *done).await;
    }
}

/// Shared services for the native window and the separate browser client.
pub struct CoreHandle {
    pub url: String,
    pub embedded_core: Weak<Core>,
    pub desktop_connector: Option<arco_core::server::DesktopConnector>,
    pub theme_rx: Option<watch::Receiver<WindowTheme>>,
    pub badge_rx: Option<watch::Receiver<u32>>,
    pub language_rx: Option<watch::Receiver<Option<String>>>,
    pub notify_rx: Option<broadcast::Receiver<NotifyParams>>,
    pub shutdown: Option<ShutdownHandle>,
}

/// Starts the core inside this process and returns its loopback URL.
/// `ARCO_DESKTOP_URL` points the window at an already running core instead (development).
pub async fn start() -> anyhow::Result<CoreHandle> {
    if let Some(url) = std::env::var_os("ARCO_DESKTOP_URL") {
        return external_core(url);
    }
    let started = Instant::now();
    let home = Home::discover().map_err(|error| anyhow!("{error:?}"))?;
    startup_phase("home", started);
    let started = Instant::now();
    let settings = home.settings();
    startup_phase("settings", started);
    let started = Instant::now();
    let registry =
        Registry::from_settings(&settings, home.root()).map_err(|error| anyhow!("{error:?}"))?;
    startup_phase("registry", started);
    let started = Instant::now();
    let core = Core::new(home, registry);
    startup_phase("core", started);
    let embedded_core = Arc::downgrade(&core);
    let theme_rx = core.theme_watch();
    let badge_rx = core.badge_watch();
    let language_rx = core.language_watch();
    let notify_rx = core.notify_subscribe();
    let started = Instant::now();
    let server = Server::bind(core, None)
        .await
        .map_err(|error| anyhow!("{error:?}"))?;
    startup_phase("bind", started);
    let url = server.local_url();
    let desktop_connector = {
        let started = Instant::now();
        let connector = server
            .desktop_connector()
            .map_err(|error| anyhow!("{error:?}"))?;
        startup_phase("connector", started);
        Some(connector)
    };
    let shutdown = serve_embedded(server);
    Ok(CoreHandle {
        url,
        embedded_core,
        desktop_connector,
        theme_rx: Some(theme_rx),
        badge_rx: Some(badge_rx),
        language_rx: Some(language_rx),
        notify_rx: Some(notify_rx),
        shutdown: Some(shutdown),
    })
}

fn external_core(url: std::ffi::OsString) -> anyhow::Result<CoreHandle> {
    let url = url
        .into_string()
        .ok()
        .context("ARCO_DESKTOP_URL is not valid Unicode")?;
    let parsed = Url::parse(&url).context("ARCO_DESKTOP_URL is not a valid URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        anyhow::bail!("ARCO_DESKTOP_URL must be an http(s) URL");
    }
    Ok(CoreHandle {
        url,
        embedded_core: Weak::new(),
        desktop_connector: None,
        theme_rx: None,
        badge_rx: None,
        language_rx: None,
        notify_rx: None,
        shutdown: None,
    })
}

fn serve_embedded(server: Server) -> ShutdownHandle {
    let (trigger, stop_rx) = oneshot::channel::<()>();
    let (done_tx, done) = watch::channel(false);
    spawn(async move {
        if let Err(error) = server
            .serve(async move {
                let _ = stop_rx.await;
            })
            .await
        {
            eprintln!("arco core stopped: {error}");
        }
        let _ = done_tx.send(true);
    });
    ShutdownHandle {
        trigger: Some(trigger),
        done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_external_url_does_not_echo_launch_details() {
        for url in [
            "ws://user:password@localhost/#token=fixture",
            "http://localhost:invalid/#token=fixture",
        ] {
            let Err(error) = external_core(url.into()) else {
                panic!("accepted invalid desktop URL");
            };
            let message = format!("{error:#}");
            assert!(message.contains("ARCO_DESKTOP_URL"));
            assert!(!message.contains("password") && !message.contains("fixture"));
        }
    }

    #[tokio::test]
    async fn cancelling_a_completion_wait_does_not_skip_shutdown() {
        let (trigger, stop) = oneshot::channel();
        let (done_tx, done) = watch::channel(false);
        let mut handle = ShutdownHandle {
            trigger: Some(trigger),
            done,
        };
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), handle.stopped())
                .await
                .is_err()
        );
        let task = tokio::spawn(async move {
            stop.await.unwrap();
            let _ = done_tx.send(true);
        });
        handle.stop().await;
        task.await.unwrap();
    }
}
