use super::{
    AgentError, Arc, Core, ErrorCode, LaunchAtLoginParams, LaunchAtLoginResult, LoginItem, Result,
    UpdateCheckResult, UpdateDriver, UpdateInstallParams, UpdateInstallResult, VoiceCleanupParams,
    VoiceCleanupResult, VoiceModelParams, VoiceStatus, VoiceTranscribeParams,
    VoiceTranscribeResult, internal,
};

impl Core {
    pub(crate) fn voice_status(&self) -> Result<VoiceStatus> {
        let root = self.home.voice_root()?;
        let settings = self.home.settings_snapshot();
        Ok(self.voice.status(&root, &settings.voice))
    }

    pub(crate) async fn voice_install(
        self: &Arc<Self>,
        params: VoiceModelParams,
    ) -> Result<VoiceStatus> {
        let root = self.home.voice_root()?;
        let settings = self.home.settings_snapshot();
        let core = Arc::clone(self);
        self.voice
            .install(
                root,
                &settings.voice,
                params.model_id.as_deref(),
                move |event| core.publish(event),
            )
            .await
    }

    pub(crate) async fn voice_uninstall(&self, params: VoiceModelParams) -> Result<VoiceStatus> {
        let root = self.home.voice_root()?;
        let settings = self.home.settings_snapshot();
        self.voice
            .uninstall(&root, &settings.voice, params.model_id.as_deref())
            .await
    }

    pub(crate) async fn voice_transcribe(
        &self,
        params: VoiceTranscribeParams,
    ) -> Result<VoiceTranscribeResult> {
        let root = self.home.voice_root()?;
        let settings = self.home.settings_snapshot();
        self.voice.transcribe(&root, &settings.voice, params).await
    }

    pub(crate) async fn voice_cleanup(
        &self,
        params: VoiceCleanupParams,
    ) -> Result<VoiceCleanupResult> {
        let settings = self.home.settings_snapshot();
        self.voice.cleanup(&settings.voice, params.text).await
    }

    pub fn voice_warmup(&self) {
        if let Ok(root) = self.home.voice_root() {
            let settings = self.home.settings_snapshot();
            self.voice.warmup(root, settings.voice.clone());
        }
    }

    pub fn set_updater(&self, driver: Arc<dyn UpdateDriver>) {
        *self.updater.write().unwrap() = driver;
    }

    pub fn set_login_item(&self, item: Arc<LoginItem>) {
        *self.login_item.write().unwrap() = Some(item);
    }

    pub(crate) async fn launch_at_login(
        &self,
        params: LaunchAtLoginParams,
    ) -> Result<LaunchAtLoginResult> {
        let Some(item) = self.login_item.read().unwrap().clone() else {
            return Ok(LaunchAtLoginResult::default());
        };
        let enabled = tokio::task::spawn_blocking(move || item(params.enabled))
            .await
            .map_err(internal)?
            .map_err(internal)?;
        Ok(LaunchAtLoginResult {
            enabled: Some(enabled),
        })
    }

    pub(crate) async fn check_update(&self) -> Result<UpdateCheckResult> {
        let driver = self.updater.read().unwrap().clone();
        driver.check().await
    }

    /// `elsewhere` says that the client is another device. With `force`, its user has already agreed
    /// to what the window here would ask after the download.
    pub(crate) async fn install_update(
        self: &Arc<Self>,
        params: UpdateInstallParams,
        elsewhere: bool,
    ) -> Result<UpdateInstallResult> {
        let force = params.force.unwrap_or(false);
        if !force && self.sessions.has_active_work() {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Active sessions or background processes are still running",
            ));
        }
        let driver = self.updater.read().unwrap().clone();
        let core = Arc::clone(self);
        driver
            .install(
                Arc::new(move |event| core.publish(event)),
                elsewhere && force,
            )
            .await
    }

    /// The restart that a paired device asked for must not lock it out: remote access that is on
    /// now comes back once, also when it does not resume at launch.
    pub fn keep_remote_access(&self) -> Result<()> {
        self.home
            .change_state(|home| home.remote_returns = home.remote.is_some())
    }
}

impl crate::home::Home {
    /// That restart does not come, so the next launch follows the settings. The core can be gone
    /// by then.
    pub fn forget_remote_return(&self) -> Result<()> {
        self.change_state(|home| home.remote_returns = false)
    }
}
