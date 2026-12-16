use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use arco_agent_api::AgentError;
use arco_core::{
    Core,
    updater::{
        GithubReleasesUpdater, RELEASES_PAGE, UPDATER_ENDPOINT, UpdateDriver, UpdateFuture,
        release_url,
    },
};
use arco_proto::rpc::{ErrorCode, ServerEvent, UpdateCheckResult, UpdateInstallResult};
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Mutex;

use crate::CoreShutdown;

const UPDATER_PUBKEY: Option<&str> = option_env!("ARCO_UPDATER_PUBKEY");

pub struct DesktopUpdater {
    app: AppHandle,
    core: Weak<Core>,
    pending: Mutex<Option<Update>>,
    installing: Arc<AtomicBool>,
    fallback: GithubReleasesUpdater,
}

impl DesktopUpdater {
    pub fn new(app: AppHandle, core: Weak<Core>) -> Self {
        Self {
            app,
            core,
            pending: Mutex::new(None),
            installing: Arc::new(AtomicBool::new(false)),
            fallback: GithubReleasesUpdater,
        }
    }

    fn configured_pubkey() -> Option<&'static str> {
        UPDATER_PUBKEY.map(str::trim).filter(|key| !key.is_empty())
    }
}

struct InstallGuard(Arc<AtomicBool>);

impl Drop for InstallGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl UpdateDriver for DesktopUpdater {
    fn check(&self) -> UpdateFuture<'_, UpdateCheckResult> {
        Box::pin(async move {
            let current = env!("CARGO_PKG_VERSION").to_owned();
            if let Some(pubkey) = Self::configured_pubkey() {
                let endpoint = Url::parse(UPDATER_ENDPOINT)
                    .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?;
                if let Ok(builder) = self
                    .app
                    .updater_builder()
                    .pubkey(pubkey)
                    .endpoints(vec![endpoint])
                    && let Ok(updater) = builder.build()
                    && let Ok(checked) = updater.check().await
                {
                    match checked {
                        Some(update) => {
                            let version = update.version.clone();
                            let notes = match update
                                .body
                                .as_deref()
                                .and_then(arco_core::updater::release_highlights)
                            {
                                Some(notes) => Some(notes),
                                None => arco_core::updater::release_notes(&version).await,
                            };
                            let published_at = update.date.map(|d| d.to_string());
                            *self.pending.lock().await = Some(update);
                            return Ok(UpdateCheckResult {
                                current_version: current,
                                latest_version: Some(version.clone()),
                                available: true,
                                can_auto_install: true,
                                release_url: Some(release_url(&version)),
                                notes,
                                published_at,
                            });
                        }
                        None => {
                            *self.pending.lock().await = None;
                            return Ok(UpdateCheckResult {
                                current_version: current.clone(),
                                latest_version: Some(current),
                                available: false,
                                can_auto_install: false,
                                release_url: Some(RELEASES_PAGE.to_owned()),
                                notes: None,
                                published_at: None,
                            });
                        }
                    }
                }
            }
            *self.pending.lock().await = None;
            self.fallback.check().await
        })
    }

    fn install(
        &self,
        publish: Arc<dyn Fn(ServerEvent) + Send + Sync>,
    ) -> UpdateFuture<'_, UpdateInstallResult> {
        Box::pin(async move {
            if self
                .installing
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "An update installation is already in progress",
                ));
            }
            let guard = InstallGuard(Arc::clone(&self.installing));
            let update = self.pending_update().await;
            if let Some(update) = update {
                publish(ServerEvent::UpdateProgress {
                    stage: "downloading".into(),
                    downloaded_bytes: 0,
                    total_bytes: None,
                    done: false,
                    error: None,
                });
                tauri::async_runtime::spawn(install_update(
                    self.app.clone(),
                    self.core.clone(),
                    update,
                    publish,
                    guard,
                ));

                return Ok(UpdateInstallResult {
                    restarting: true,
                    opened_external: false,
                });
            }

            let check = self.fallback.check().await?;
            let url = check.release_url.unwrap_or_else(|| RELEASES_PAGE.into());
            self.app
                .opener()
                .open_url(&url, None::<&str>)
                .map_err(|error| AgentError::new(ErrorCode::Internal, error.to_string()))?;
            Ok(UpdateInstallResult {
                restarting: false,
                opened_external: true,
            })
        })
    }
}
impl DesktopUpdater {
    async fn pending_update(&self) -> Option<Update> {
        let mut update = self.pending.lock().await.take();
        if update.is_none()
            && let Some(pubkey) = Self::configured_pubkey()
            && let Ok(endpoint) = Url::parse(UPDATER_ENDPOINT)
            && let Ok(builder) = self
                .app
                .updater_builder()
                .pubkey(pubkey)
                .endpoints(vec![endpoint])
            && let Ok(updater) = builder.build()
            && let Ok(fresh) = updater.check().await
        {
            update = fresh;
        }
        update
    }
}

type Publish = Arc<dyn Fn(ServerEvent) + Send + Sync>;

#[derive(Default)]
struct DownloadProgress {
    downloaded: AtomicU64,
    total: AtomicU64,
    last_emitted: AtomicU64,
}
impl DownloadProgress {
    fn chunk(&self, chunk: usize, total: Option<u64>, publish: &Publish) {
        let bytes = self.downloaded.fetch_add(chunk as u64, Ordering::AcqRel) + chunk as u64;
        if let Some(total) = total {
            self.total.store(total, Ordering::Release);
        }
        let prev = self.last_emitted.load(Ordering::Acquire);
        if bytes.saturating_sub(prev) >= 131_072 {
            self.last_emitted.store(bytes, Ordering::Release);
            publish(ServerEvent::UpdateProgress {
                stage: "downloading".into(),
                downloaded_bytes: bytes,
                total_bytes: total,
                done: false,
                error: None,
            });
        }
    }
    fn publish(&self, publish: &Publish, stage: &str, done: bool, error: Option<String>) {
        let total = self.total.load(Ordering::Acquire);
        publish(ServerEvent::UpdateProgress {
            stage: stage.into(),
            downloaded_bytes: self.downloaded.load(Ordering::Acquire),
            total_bytes: (total > 0).then_some(total),
            done,
            error,
        });
    }
}

async fn install_update(
    app: AppHandle,
    core: Weak<Core>,
    update: Update,
    publish: Publish,
    guard: InstallGuard,
) {
    let progress = Arc::new(DownloadProgress::default());
    let counter = progress.clone();
    let report = publish.clone();
    let bytes = match update
        .download(
            move |chunk, total| counter.chunk(chunk, total, &report),
            || {},
        )
        .await
    {
        Ok(bytes) => bytes,
        Err(error) => {
            progress.publish(
                &publish,
                "error",
                true,
                Some(format!("Update download failed: {error}")),
            );
            return;
        }
    };
    progress.publish(&publish, "installing", false, None);
    // Release managed child agents and native voice libraries before running the installer.
    if let Some(core) = core.upgrade() {
        let _ = tokio::time::timeout(Duration::from_secs(5), core.prepare_for_update()).await;
    }

    let install_res = tokio::task::spawn_blocking(move || update.install(&bytes)).await;
    if let Err(error) = install_res
        .map_err(|error| error.to_string())
        .and_then(|res| res.map_err(|error| error.to_string()))
    {
        progress.publish(
            &publish,
            "error",
            true,
            Some(format!("Update installation failed: {error}")),
        );
        return;
    }
    progress.publish(&publish, "restarting", true, None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    if let Some(state) = app.try_state::<CoreShutdown>() {
        let shutdown = state.0.lock().unwrap().take();
        if let Some(shutdown) = shutdown {
            let _ = tokio::time::timeout(Duration::from_secs(3), shutdown.stop()).await;
        }
    }
    std::mem::forget(guard);
    app.restart();
}
