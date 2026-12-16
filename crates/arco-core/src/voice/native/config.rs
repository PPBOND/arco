use super::*;

impl NativeEngine {
    pub(super) fn check_version(lib: &Library) -> Result<()> {
        if let Ok(get_version) = symbol::<GetVersionStrFn>(lib, b"SherpaOnnxGetVersionStr\0") {
            let ptr = unsafe { get_version() };
            if !ptr.is_null() {
                let version = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                if !version.starts_with("2.0.") {
                    return Err(AgentError::new(
                        ErrorCode::AgentUnavailable,
                        format!("Unsupported sherpa-onnx C API version {version}, expected 2.0.x"),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn init_punctuation(
        &mut self,
        c_strs: &CStringArena,
        punct_path: &Path,
    ) -> Result<()> {
        let create_punct =
            symbol::<CreatePunctFn>(&self._lib, b"SherpaOnnxCreateOfflinePunctuation\0").ok();
        let destroy_punct =
            symbol::<DestroyPunctFn>(&self._lib, b"SherpaOnnxDestroyOfflinePunctuation\0").ok();
        let add_punct =
            symbol::<AddPunctFn>(&self._lib, b"SherpaOfflinePunctuationAddPunct\0").ok();
        let free_text =
            symbol::<FreeTextFn>(&self._lib, b"SherpaOfflinePunctuationFreeText\0").ok();
        if let (Some(create), Some(destroy), Some(add), Some(free)) =
            (create_punct, destroy_punct, add_punct, free_text)
        {
            let mut pcfg: OfflinePunctuationConfig = unsafe { std::mem::zeroed() };
            pcfg.model.ct_transformer = c_strs.path(punct_path)?;
            pcfg.model.num_threads = 1;
            pcfg.model.provider = c_strs.str("cpu")?;
            let handle = unsafe { create(&pcfg) };
            if !handle.is_null() {
                self.punct = handle;
                self.destroy_punct = Some(destroy);
                self.add_punct = Some(add);
                self.free_text = Some(free);
            }
        }
        Ok(())
    }
}

impl CStringArena {
    pub(super) fn recognizer_config(
        &self,
        files: &ModelFiles,
        language: Option<&str>,
        hotwords: &str,
        threads: i32,
    ) -> Result<(OfflineRecognizerConfig, bool)> {
        let mut config: OfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config.sample_rate = 16_000;
        config.feat_config.feature_dim = 80;
        config.model_config.num_threads = threads;
        config.model_config.provider = self.str("cpu")?;
        config.decoding_method = self.str("greedy_search")?;
        config.hotwords_score = 1.5;
        config.max_active_paths = 4;
        let sensevoice =
            self.configure_model(&mut config.model_config, files, language, hotwords)?;
        Ok((config, sensevoice))
    }

    fn configure_model(
        &self,
        settings: &mut OfflineModelConfig,
        files: &ModelFiles,
        language: Option<&str>,
        hotwords: &str,
    ) -> Result<bool> {
        Ok(match files {
            ModelFiles::SenseVoice { model, tokens } => {
                settings.tokens = self.path(tokens)?;
                settings.sense_voice.model = self.path(model)?;
                settings.sense_voice.language = self.str(language.unwrap_or("auto"))?;
                settings.sense_voice.use_itn = 1;
                true
            }
            ModelFiles::Qwen3Asr {
                frontend,
                encoder,
                decoder,
                tokenizer,
            } => {
                settings.qwen3_asr.conv_frontend = self.path(frontend)?;
                settings.qwen3_asr.encoder = self.path(encoder)?;
                settings.qwen3_asr.decoder = self.path(decoder)?;
                settings.qwen3_asr.tokenizer = self.path(tokenizer)?;
                settings.qwen3_asr.max_total_len = 1024;
                settings.qwen3_asr.max_new_tokens = 512;
                settings.qwen3_asr.temperature = 1e-6;
                settings.qwen3_asr.top_p = 0.8;
                settings.qwen3_asr.seed = 42;
                if !hotwords.is_empty() {
                    settings.qwen3_asr.hotwords = self.str(hotwords)?;
                }
                false
            }
            ModelFiles::FunAsrNano {
                encoder_adaptor,
                llm,
                embedding,
                tokenizer,
            } => {
                settings.funasr_nano.encoder_adaptor = self.path(encoder_adaptor)?;
                settings.funasr_nano.llm = self.path(llm)?;
                settings.funasr_nano.embedding = self.path(embedding)?;
                settings.funasr_nano.tokenizer = self.path(tokenizer)?;
                settings.funasr_nano.max_new_tokens = 512;
                settings.funasr_nano.temperature = 1e-6;
                settings.funasr_nano.top_p = 0.8;
                settings.funasr_nano.seed = 42;
                settings.funasr_nano.itn = 1;
                if let Some(language) = language {
                    settings.funasr_nano.language = self.str(language)?;
                }
                if !hotwords.is_empty() {
                    settings.funasr_nano.hotwords = self.str(hotwords)?;
                }
                false
            }
        })
    }
}
