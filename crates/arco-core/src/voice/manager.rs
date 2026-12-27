use super::*;

impl VoiceManager {
    pub(crate) fn status(&self, root: &Path, settings: &VoiceSettings) -> VoiceStatus {
        let runtime = find_runtime(root);
        let runtime_download = runtime_asset();
        let active = active_preset(settings);
        let models: Vec<_> = MODELS
            .iter()
            .map(|model| {
                let dir = model.dir(root);
                VoiceModelInfo {
                    id: model.id.into(),
                    name: model.name.into(),
                    description: model.description.into(),
                    download_bytes: model.download_bytes(),
                    installed: find_model(&dir, model.kind).is_some()
                        && (model.punctuation.is_none() || find_punctuation_model(&dir).is_some()),
                    installed_bytes: dir_size(&dir),
                    active: model.id == active.id,
                    native_punctuation: model.punctuation.is_none(),
                }
            })
            .collect();
        let installed = models.iter().any(|model| model.active && model.installed);
        let ready = runtime.is_some() && installed;
        let endpoint = non_empty(&settings.endpoint_url);
        let mode = if endpoint.is_some() {
            "endpoint"
        } else if ready {
            "local"
        } else {
            "uninstalled"
        };
        VoiceStatus {
            supported: runtime_download.is_some(),
            installed,
            installing: self.installing.load(Ordering::Acquire),
            ready: endpoint.is_some() || ready,
            mode: mode.into(),
            model_name: active.name.into(),
            download_bytes: active.download_bytes()
                + if runtime.is_none() {
                    runtime_download.as_ref().map_or(0, |asset| asset.bytes)
                } else {
                    0
                },
            installed_bytes: dir_size(root),
            error: self.last_error.lock().unwrap().clone(),
            active_model_id: active.id.into(),
            models,
            language_hint: endpoint.is_some() || active.language_hint,
            cleanup: non_empty(&settings.cleanup_url).is_some(),
        }
    }

    pub(crate) async fn install<F>(
        &self,
        root: PathBuf,
        settings: &VoiceSettings,
        model_id: Option<&str>,
        publish: F,
    ) -> Result<VoiceStatus>
    where
        F: Fn(ServerEvent) + Send + Sync + 'static,
    {
        let runtime = runtime_asset().ok_or_else(|| {
            bad_request("Automatic local voice installation is not available for this platform")
        })?;
        let model = match model_id {
            Some(id) => model_preset(Some(id))?,
            None => active_preset(settings),
        };
        let _guard = self.assets.try_write().map_err(|_| assets_busy())?;
        self.unload().await;
        cleanup_stale_temp(&root, None);
        self.installing.store(true, Ordering::Release);
        let progress = InstallProgress(&self.installing);
        *self.last_error.lock().unwrap() = None;
        let result = self.install_inner(&root, &runtime, model, &publish).await;
        drop(progress);
        match result {
            Ok(total_bytes) => {
                publish(ServerEvent::VoiceProgress {
                    stage: "ready".into(),
                    downloaded_bytes: total_bytes,
                    total_bytes,
                    done: true,
                    error: None,
                });
                Ok(self.status(&root, settings))
            }
            Err(error) => {
                *self.last_error.lock().unwrap() = Some(error.message.clone());
                publish(ServerEvent::VoiceProgress {
                    stage: "error".into(),
                    downloaded_bytes: 0,
                    total_bytes: 0,
                    done: true,
                    error: Some(error.message.clone()),
                });
                Err(error)
            }
        }
    }

    pub(super) async fn install_inner<F>(
        &self,
        root: &Path,
        runtime: &Asset,
        model: &ModelPreset,
        publish: &F,
    ) -> Result<u64>
    where
        F: Fn(ServerEvent) + Send + Sync,
    {
        fs::create_dir_all(root).map_err(internal)?;
        check_subdir(root, Path::new("models"))?;
        let dir = model.dir(root);
        check_subdir(root, &Path::new("models").join(model.id))?;
        let mut downloads = Vec::new();
        if find_runtime(root).is_none() {
            downloads.push((runtime, root.join("runtime")));
        }
        let needs_model = find_model(&dir, model.kind).is_none();
        if needs_model {
            downloads.push((&model.asr, dir.clone()));
        }
        if let Some(punctuation) = &model.punctuation
            && (needs_model || find_punctuation_model(&dir).is_none())
        {
            downloads.push((punctuation, dir.join("punct")));
        }
        let total_bytes = downloads.iter().map(|(asset, _)| asset.bytes).sum();
        let client = reqwest::Client::builder()
            .user_agent(format!("arco/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(internal)?;

        let mut base_offset = 0;
        for (asset, dest) in downloads {
            download_and_extract(
                &client,
                root,
                &dest,
                asset,
                base_offset,
                total_bytes,
                publish,
            )
            .await?;
            base_offset += asset.bytes;
        }

        if find_runtime(root).is_none()
            || find_model(&dir, model.kind).is_none()
            || (model.punctuation.is_some() && find_punctuation_model(&dir).is_none())
        {
            return Err(internal(
                "Downloaded voice archives did not contain the expected binary and model files",
            ));
        }
        Ok(total_bytes)
    }

    pub(crate) async fn uninstall(
        &self,
        root: &Path,
        settings: &VoiceSettings,
        model_id: Option<&str>,
    ) -> Result<VoiceStatus> {
        let _guard = self.assets.try_write().map_err(|_| assets_busy())?;
        let model = model_id.map(|id| model_preset(Some(id))).transpose()?;
        self.unload().await;
        *self.last_error.lock().unwrap() = None;
        if let Some(model) = model {
            check_subdir(root, Path::new("models"))?;
            remove_dir(&model.dir(root)).map_err(internal)?;
            if !MODELS.iter().any(|model| model.dir(root).is_dir()) {
                remove_dir(&root.join("runtime")).map_err(internal)?;
            }
        } else {
            remove_dir(root).map_err(internal)?;
        }
        Ok(self.status(root, settings))
    }

    pub(crate) async fn unload(&self) {
        *self.warm.lock().await = None;
    }

    pub(crate) async fn evict_idle(&self, max_idle: Duration) {
        if let Ok(mut warm) = self.warm.try_lock()
            && warm
                .as_ref()
                .is_some_and(|engine| engine.last_used.elapsed() >= max_idle)
        {
            *warm = None;
        }
    }

    pub(crate) fn warmup(&self, root: PathBuf, settings: VoiceSettings) {
        if non_empty(&settings.endpoint_url).is_some() {
            return;
        }
        let Ok(asset_guard) = Arc::clone(&self.assets).try_read_owned() else {
            return;
        };
        let language = normalize_language(settings.language.as_deref());
        let Some((key, files)) = warm_key(&root, &settings, language) else {
            return;
        };
        if let Ok(mut guard) = self.warm.try_lock()
            && let Some(existing) = guard.as_mut()
            && existing.key == key
        {
            existing.last_used = Instant::now();
            return;
        }
        let warm = Arc::clone(&self.warm);
        let asset_guard = Arc::new(asset_guard);
        tokio::spawn(async move {
            let mut guard = warm.lock_owned().await;
            if let Some(existing) = guard.as_mut()
                && existing.key == key
            {
                existing.last_used = Instant::now();
                return;
            }
            *guard = None;
            let guard_ref = Arc::clone(&asset_guard);
            let loaded = tokio::task::spawn_blocking(move || {
                let _asset_guard = guard_ref;
                native::NativeEngine::load(
                    &key.lib_path,
                    &files,
                    key.punct_model.as_deref(),
                    key.language,
                    &key.hotwords,
                    key.threads,
                )
                .map(|engine| WarmEngine {
                    key,
                    engine,
                    last_used: Instant::now(),
                })
            })
            .await;
            if let Ok(Ok(engine)) = loaded {
                *guard = Some(engine);
            }
        });
    }

    pub(crate) async fn transcribe(
        &self,
        root: &Path,
        settings: &VoiceSettings,
        params: VoiceTranscribeParams,
    ) -> Result<VoiceTranscribeResult> {
        let started = Instant::now();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(params.audio_base64.trim())
            .map_err(|error| bad_request(format!("Invalid base64 audio payload: {error}")))?;
        validate_wav(&bytes)?;

        let language =
            normalize_language(params.language.as_deref().or(settings.language.as_deref()));
        let raw_text = if let Some(endpoint) = non_empty(&settings.endpoint_url) {
            transcribe_endpoint(
                &endpoint,
                settings.endpoint_model.as_deref(),
                language,
                bytes,
            )
            .await?
        } else {
            self.recognize_clip(root, settings, language, bytes).await?
        };

        let mut text = join_spelled_letters(&strip_sensevoice_tags(&raw_text));
        if settings.remove_fillers {
            text = remove_fillers(&text);
        }
        Ok(VoiceTranscribeResult {
            text: apply_replacements(&text, &Terms::parse(&settings.terms).replacements),
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }

    async fn recognize_clip(
        &self,
        root: &Path,
        settings: &VoiceSettings,
        language: Option<&'static str>,
        bytes: Vec<u8>,
    ) -> Result<String> {
        let asset_guard = Arc::new(
            Arc::clone(&self.assets)
                .try_read_owned()
                .map_err(|_| assets_busy())?,
        );
        let model = active_preset(settings);
        let dir = model.dir(root);
        let unavailable = || {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                "Local voice model is not installed",
            )
        };
        let runtime = find_runtime(root).ok_or_else(unavailable)?;
        let files = find_model(&dir, model.kind).ok_or_else(unavailable)?;
        let audio = Arc::new(bytes);
        if let Some(lib_path) = native::find_c_api_lib(&runtime) {
            let punct_model = matches!(files, ModelFiles::SenseVoice { .. })
                .then(|| find_punctuation_model(&dir))
                .flatten();
            let key = WarmKey {
                lib_path,
                model_id: model.id,
                files: files.paths(),
                punct_model,
                language,
                hotwords: model_hotwords(&files, settings),
                threads: default_threads(),
            };
            match self
                .transcribe_native(
                    Arc::clone(&asset_guard),
                    key,
                    files.clone(),
                    Arc::clone(&audio),
                )
                .await
            {
                Ok(text) => return Ok(text),
                Err(error) if error.code == ErrorCode::BadRequest => return Err(error),
                Err(_) => {}
            }
        }
        let text = transcribe_local(root, &runtime, &files, settings, language, &audio).await?;
        if matches!(files, ModelFiles::SenseVoice { .. }) {
            Ok(punctuate(root, &runtime, &dir, strip_sensevoice_tags(&text)).await)
        } else {
            Ok(text)
        }
    }

    /// Asks the configured local model to tidy a transcript. Falls back to the transcript when the
    /// reply does not look like a corrected copy of it.
    pub(crate) async fn cleanup(
        &self,
        settings: &VoiceSettings,
        text: String,
    ) -> Result<VoiceCleanupResult> {
        let Some(url) = non_empty(&settings.cleanup_url) else {
            return Ok(VoiceCleanupResult { text });
        };
        if text.trim().is_empty() {
            return Ok(VoiceCleanupResult { text });
        }
        let terms = Terms::parse(&settings.terms);
        let reply =
            request_cleanup(&url, settings, &cleanup_prompt(settings, &terms), &text).await?;
        let text = match plausible_cleanup(&text, &reply) {
            Some(cleaned) => apply_replacements(cleaned, &terms.replacements),
            None => text,
        };
        Ok(VoiceCleanupResult { text })
    }

    pub(super) async fn transcribe_native(
        &self,
        asset_guard: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
        key: WarmKey,
        files: ModelFiles,
        wav_bytes: Arc<Vec<u8>>,
    ) -> Result<String> {
        let mut guard = Arc::clone(&self.warm).lock_owned().await;
        if guard.as_ref().is_none_or(|warm| warm.key != key) {
            *guard = None;
            let loaded_key = key;
            let load_asset = Arc::clone(&asset_guard);
            let (out_guard, load_result) = tokio::task::spawn_blocking(move || {
                let _asset_guard = load_asset;
                let res = native::NativeEngine::load(
                    &loaded_key.lib_path,
                    &files,
                    loaded_key.punct_model.as_deref(),
                    loaded_key.language,
                    &loaded_key.hotwords,
                    loaded_key.threads,
                );
                match res {
                    Ok(engine) => {
                        *guard = Some(WarmEngine {
                            key: loaded_key,
                            engine,
                            last_used: Instant::now(),
                        });
                        (guard, Ok(()))
                    }
                    Err(error) => (guard, Err(error)),
                }
            })
            .await
            .map_err(internal)?;
            guard = out_guard;
            load_result?;
        }

        let (_guard, result) = tokio::task::spawn_blocking(move || {
            let _asset_guard = asset_guard;
            let Some(warm) = guard.as_mut() else {
                return (guard, Err(internal("Warm voice engine missing")));
            };
            let res = warm.engine.transcribe(&wav_bytes);
            warm.last_used = Instant::now();
            (guard, res)
        })
        .await
        .map_err(internal)?;
        result
    }
}
