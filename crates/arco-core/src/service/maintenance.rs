use super::{
    AgentError, Arc, Core, ErrorCode, Result, UpdateCheckResult, UpdateDriver, UpdateInstallParams,
    UpdateInstallResult, VoiceCleanupParams, VoiceCleanupResult, VoiceModelParams, VoiceStatus,
    VoiceTranscribeParams, VoiceTranscribeResult,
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

    pub(crate) async fn check_update(&self, remote_client: bool) -> Result<UpdateCheckResult> {
        let driver = self.updater.read().unwrap().clone();
        let mut result = driver.check().await?;
        if remote_client {
            result.can_auto_install = false;
        }
        Ok(result)
    }

    pub(crate) async fn install_update(
        self: &Arc<Self>,
        params: UpdateInstallParams,
    ) -> Result<UpdateInstallResult> {
        if !params.force.unwrap_or(false) && self.sessions.has_active_work() {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Active sessions or background processes are still running",
            ));
        }
        let driver = self.updater.read().unwrap().clone();
        let core = Arc::clone(self);
        driver
            .install(Arc::new(move |event| core.publish(event)))
            .await
    }
}
