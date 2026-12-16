use super::*;

pub(crate) fn cleanup_stale_temp(root: &Path, min_age: Option<Duration>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.starts_with(".tmp") {
            continue;
        }
        if let Some(min_age) = min_age {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            if now.duration_since(modified).unwrap_or_default() < min_age {
                continue;
            }
        }
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

impl ModelFiles {
    pub(super) fn paths(&self) -> Vec<PathBuf> {
        match self {
            Self::SenseVoice { model, tokens } => vec![model.clone(), tokens.clone()],
            Self::Qwen3Asr {
                frontend,
                encoder,
                decoder,
                tokenizer,
            } => vec![
                frontend.clone(),
                encoder.clone(),
                decoder.clone(),
                tokenizer.clone(),
            ],
            Self::FunAsrNano {
                encoder_adaptor,
                llm,
                embedding,
                tokenizer,
            } => vec![
                encoder_adaptor.clone(),
                llm.clone(),
                embedding.clone(),
                tokenizer.clone(),
            ],
        }
    }
}

pub(super) fn default_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4) as i32)
        .unwrap_or(2)
}

pub(super) fn warm_key(
    root: &Path,
    settings: &VoiceSettings,
    language: Option<&'static str>,
) -> Option<(WarmKey, ModelFiles)> {
    let runtime = find_runtime(root)?;
    let lib_path = native::find_c_api_lib(&runtime)?;
    let model = active_preset(settings);
    let dir = model.dir(root);
    let files = find_model(&dir, model.kind)?;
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
    Some((key, files))
}

pub(crate) fn validate_settings(previous: &VoiceSettings, voice: &VoiceSettings) -> Result<()> {
    model_preset(voice.model_id.as_deref())?;
    if let Some(language) = voice.language.as_deref()
        && normalize_language(Some(language)).is_none()
    {
        return Err(bad_request(format!(
            "Unsupported voice language: {language}"
        )));
    }
    if voice.terms != previous.terms && voice.terms.len() > MAX_TERMS {
        return Err(bad_request(format!(
            "Voice terms are limited to {MAX_TERMS} lines"
        )));
    }
    validate_url("transcription", &voice.endpoint_url)?;
    validate_url("cleanup", &voice.cleanup_url)
}

pub(super) fn validate_url(name: &str, value: &Option<String>) -> Result<()> {
    let Some(raw) = non_empty(value) else {
        return Ok(());
    };
    let url = reqwest::Url::parse(&raw)
        .map_err(|error| bad_request(format!("Invalid voice {name} URL: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(bad_request(format!(
            "Voice {name} URL must use http or https"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad_request(format!(
            "Voice {name} URL must not contain embedded credentials"
        )));
    }
    Ok(())
}

/// Moves the spoken -> written map of older versions into `terms`.
pub(crate) fn fold_legacy_terms(voice: &mut VoiceSettings) {
    for (spoken, written) in std::mem::take(&mut voice.replacements) {
        let line = format!("{} = {}", spoken.trim(), written.trim());
        if !voice.terms.contains(&line) {
            voice.terms.push(line);
        }
    }
}

/// Whether a settings change can affect the loaded recognition engine.
pub(crate) fn engine_changed(previous: &VoiceSettings, current: &VoiceSettings) -> bool {
    previous.model_id != current.model_id
        || previous.language != current.language
        || previous.terms != current.terms
        || previous.developer_terms != current.developer_terms
        || previous.endpoint_url != current.endpoint_url
}

pub(super) fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn normalize_language(language: Option<&str>) -> Option<&'static str> {
    match language.map(str::trim) {
        Some("zh") => Some("zh"),
        Some("en") => Some("en"),
        Some("ja") => Some("ja"),
        Some("ko") => Some("ko"),
        Some("yue") => Some("yue"),
        _ => None,
    }
}

pub(super) fn validate_wav(bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_AUDIO_BYTES {
        return Err(bad_request("Audio clip exceeds the 16 MB limit"));
    }
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad_request("Audio must be a 16 kHz mono PCM WAV recording"));
    }
    Ok(())
}

pub(super) fn assets_busy() -> AgentError {
    AgentError::new(ErrorCode::Busy, "Local voice files are in use")
}

pub(super) fn remove_dir(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn check_subdir(root: &Path, relative: &Path) -> Result<()> {
    match root.join(relative).canonicalize() {
        Ok(actual) if actual != root.canonicalize().map_err(internal)?.join(relative) => Err(
            internal("Arco voice subdirectory redirects outside its location"),
        ),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(internal(error)),
    }
}

pub(super) async fn download_and_extract<F>(
    client: &reqwest::Client,
    root: &Path,
    dest: &Path,
    asset: &Asset,
    base_offset: u64,
    total_bytes: u64,
    publish: &F,
) -> Result<()>
where
    F: Fn(ServerEvent) + Send + Sync,
{
    publish(ServerEvent::VoiceProgress {
        stage: format!("downloading_{}", asset.name),
        downloaded_bytes: base_offset,
        total_bytes,
        done: false,
        error: None,
    });
    let response = client.get(asset.url).send().await.map_err(|error| {
        AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("Download failed: {error}"),
        )
    })?;
    if !response.status().is_success() {
        return Err(AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("Download returned HTTP {}", response.status()),
        ));
    }

    let tmp = verified_download(root, asset, response, base_offset, total_bytes, publish).await?;

    publish(ServerEvent::VoiceProgress {
        stage: format!("extracting_{}", asset.name),
        downloaded_bytes: (base_offset + asset.bytes).min(total_bytes),
        total_bytes,
        done: false,
        error: None,
    });

    install_archive(tmp.into_temp_path(), root, dest).await?;
    Ok(())
}

async fn verified_download(
    root: &Path,
    asset: &Asset,
    response: reqwest::Response,
    base_offset: u64,
    total_bytes: u64,
    publish: &(impl Fn(ServerEvent) + Send + Sync),
) -> Result<tempfile::NamedTempFile> {
    let mut tmp = tempfile::NamedTempFile::new_in(root).map_err(internal)?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut last_emit = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("Download interrupted: {error}"),
            )
        })?;
        downloaded += chunk.len() as u64;
        if downloaded > asset.bytes {
            return Err(internal(format!("Unexpected size for {}", asset.name)));
        }
        tmp.as_file_mut().write_all(&chunk).map_err(internal)?;
        hasher.update(&chunk);
        if downloaded.saturating_sub(last_emit) >= 262_144 {
            last_emit = downloaded;
            publish(ServerEvent::VoiceProgress {
                stage: format!("downloading_{}", asset.name),
                downloaded_bytes: (base_offset + downloaded).min(total_bytes),
                total_bytes,
                done: false,
                error: None,
            });
        }
    }
    if downloaded != asset.bytes {
        return Err(internal(format!("Unexpected size for {}", asset.name)));
    }
    tmp.as_file().sync_all().map_err(internal)?;

    let digest = faster_hex::hex_string(&hasher.finalize());
    if !digest.eq_ignore_ascii_case(asset.sha256) {
        return Err(internal(format!(
            "SHA-256 verification failed for {} (expected {}, got {digest})",
            asset.name, asset.sha256
        )));
    }
    Ok(tmp)
}

async fn install_archive(archive_path: tempfile::TempPath, root: &Path, dest: &Path) -> Result<()> {
    let staging = tempfile::tempdir_in(root).map_err(internal)?;
    let staging = tokio::task::spawn_blocking(move || -> io::Result<tempfile::TempDir> {
        let extract_dir = staging.path().join("files");
        fs::create_dir(&extract_dir)?;
        let file = File::open(&archive_path)?;
        let decoder = bzip2_rs::DecoderReader::new(io::BufReader::new(file));
        let mut archive = tar::Archive::new(decoder);
        for entry in archive.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            if kind.is_symlink() || kind.is_hard_link() {
                continue;
            }
            entry.unpack_in(&extract_dir)?;
        }
        Ok(staging)
    })
    .await
    .map_err(internal)?
    .map_err(internal)?;
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(internal)?;
    }
    remove_dir(dest).map_err(internal)?;
    fs::rename(staging.path().join("files"), dest).map_err(internal)?;
    Ok(())
}
