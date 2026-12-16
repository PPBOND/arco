use super::*;

pub(super) async fn transcribe_endpoint(
    endpoint: &str,
    model: Option<&str>,
    language: Option<&str>,
    wav_bytes: Vec<u8>,
) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(TRANSCRIBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(internal)?;
    let part = reqwest::multipart::Part::bytes(wav_bytes)
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(internal)?;
    let mut form = reqwest::multipart::Form::new().part("file", part).text(
        "model",
        model
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("whisper-1")
            .to_owned(),
    );
    if let Some(language) = language {
        form = form.text("language", language.to_owned());
    }
    let response = client
        .post(endpoint)
        .multipart(form)
        .send()
        .await
        .map_err(|error| {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("Voice endpoint request failed: {error}"),
            )
        })?;
    let status = response.status();
    let body = response.text().await.map_err(internal)?;
    if !status.is_success() {
        return Err(AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("Voice endpoint returned HTTP {status}: {}", body.trim()),
        ));
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(text) = value["text"].as_str()
    {
        return Ok(text.to_owned());
    }
    Ok(body)
}

pub(super) async fn transcribe_local(
    root: &Path,
    runtime: &Runtime,
    files: &ModelFiles,
    settings: &VoiceSettings,
    language: Option<&str>,
    wav_bytes: &[u8],
) -> Result<String> {
    let mut wav = tempfile::Builder::new()
        .prefix("clip-")
        .suffix(".wav")
        .tempfile_in(root)
        .map_err(internal)?;
    wav.as_file_mut().write_all(wav_bytes).map_err(internal)?;
    wav.as_file().flush().map_err(internal)?;
    let wav_path = wav.path().to_path_buf();

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(2);
    let mut spec = engine_spec(&runtime.binary, runtime);
    spec.args = transcription_args(files, settings, language);
    spec.args.push(format!("--num-threads={threads}").into());
    spec.args.push(wav_path.as_os_str().to_os_string());
    let log = run_engine(spec).await?;
    Ok(parse_sherpa_output(&log))
}

pub(super) fn transcription_args(
    files: &ModelFiles,
    settings: &VoiceSettings,
    language: Option<&str>,
) -> Vec<OsString> {
    let (mut args, hotwords_flag) = match files {
        ModelFiles::SenseVoice { model, tokens } => (
            vec![
                arg_kv("--sense-voice-model=", model),
                arg_kv("--tokens=", tokens),
                "--sense-voice-use-itn=true".into(),
                format!("--sense-voice-language={}", language.unwrap_or("auto")).into(),
            ],
            None,
        ),
        ModelFiles::Qwen3Asr {
            frontend,
            encoder,
            decoder,
            tokenizer,
        } => (
            vec![
                arg_kv("--qwen3-asr-conv-frontend=", frontend),
                arg_kv("--qwen3-asr-encoder=", encoder),
                arg_kv("--qwen3-asr-decoder=", decoder),
                arg_kv("--qwen3-asr-tokenizer=", tokenizer),
                "--qwen3-asr-max-new-tokens=512".into(),
                "--qwen3-asr-max-total-len=1024".into(),
            ],
            Some("--qwen3-asr-hotwords"),
        ),
        ModelFiles::FunAsrNano {
            encoder_adaptor,
            llm,
            embedding,
            tokenizer,
        } => {
            let mut args = vec![
                arg_kv("--funasr-nano-encoder-adaptor=", encoder_adaptor),
                arg_kv("--funasr-nano-llm=", llm),
                arg_kv("--funasr-nano-embedding=", embedding),
                arg_kv("--funasr-nano-tokenizer=", tokenizer),
                "--funasr-nano-itn=true".into(),
                "--funasr-nano-max-new-tokens=512".into(),
            ];
            if let Some(language) = language {
                args.push(format!("--funasr-nano-language={language}").into());
            }
            (args, Some("--funasr-nano-hotwords"))
        }
    };
    if let Some(flag) = hotwords_flag {
        let words = model_hotwords(files, settings);
        if !words.is_empty() {
            args.push(format!("{flag}={words}").into());
        }
    }
    args
}
