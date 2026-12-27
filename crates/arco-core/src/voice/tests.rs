use super::*;

fn asset_file(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name.split('/').collect::<PathBuf>());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "test data").unwrap();
    path
}

#[test]
fn voice_presets_select_and_validate_model_ids() {
    assert_eq!(model_preset(None).unwrap().id, "sense-voice");
    for (id, bytes) in [
        ("sense-voice", 227_720_639),
        ("qwen3-asr", 878_702_423),
        ("funasr-nano", 841_730_611),
    ] {
        let settings = VoiceSettings {
            model_id: Some(id.into()),
            ..Default::default()
        };
        assert!(validate_settings(&VoiceSettings::default(), &settings).is_ok());
        let preset = active_preset(&settings);
        assert_eq!(preset.id, id);
        assert_eq!(preset.download_bytes(), bytes);
        for asset in std::iter::once(&preset.asr).chain(preset.punctuation.as_ref()) {
            assert_eq!(asset.sha256.len(), 64);
            assert!(asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
    }
    let settings = VoiceSettings {
        model_id: Some("../model".into()),
        ..Default::default()
    };
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
}

#[test]
fn finds_native_library_after_matching_directory() {
    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};

    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("runtime/bin");
    let lib = root.path().join("runtime/lib");
    asset_file(&bin, &executable("sherpa-onnx-offline"));
    let name = format!("{DLL_PREFIX}sherpa-onnx-c-api{DLL_SUFFIX}");
    fs::create_dir(bin.join(&name)).unwrap();
    let expected = asset_file(&lib, &name.to_ascii_uppercase());
    let runtime = find_runtime(root.path()).unwrap();
    assert_eq!(native::find_c_api_lib(&runtime), Some(expected));
}

#[test]
fn discovers_model_assets_and_constructs_native_arguments() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let sense = MODELS[0].dir(root);
    let punctuation = asset_file(&sense, "punct/archive/model.int8.onnx");
    let tokens = asset_file(&sense, "archive/tokens.txt");
    assert!(find_model(&sense, ModelKind::SenseVoice).is_none());
    let model = asset_file(&sense, "archive/model.int8.onnx");
    let mut settings = VoiceSettings {
        terms: vec![
            "Arco".into(),
            "first = arco".into(),
            "third = invalid,split".into(),
            "  Kiro  ".into(),
            String::new(),
        ],
        ..Default::default()
    };
    let sense_args = transcription_args(
        &find_model(&sense, ModelKind::SenseVoice).unwrap(),
        &settings,
        None,
    );
    assert_eq!(
        sense_args,
        [
            arg_kv("--sense-voice-model=", &model),
            arg_kv("--tokens=", &tokens),
            "--sense-voice-use-itn=true".into(),
            "--sense-voice-language=auto".into(),
        ]
    );
    assert_eq!(find_punctuation_model(&sense), Some(punctuation));

    let funasr = configure_qwen(root, &mut settings);
    let adaptor = asset_file(&funasr, "archive/encoder_adaptor.int8.onnx");
    let llm = asset_file(&funasr, "archive/llm.int8.onnx");
    let embedding = asset_file(&funasr, "archive/embedding.onnx");
    let vocab = asset_file(&funasr, "archive/Qwen3/vocab.json");
    let files = find_model(&funasr, ModelKind::FunAsrNano).unwrap();
    assert_eq!(
        transcription_args(&files, &settings, Some("en")),
        [
            arg_kv("--funasr-nano-encoder-adaptor=", &adaptor),
            arg_kv("--funasr-nano-llm=", &llm),
            arg_kv("--funasr-nano-embedding=", &embedding),
            arg_kv("--funasr-nano-tokenizer=", vocab.parent().unwrap()),
            "--funasr-nano-itn=true".into(),
            "--funasr-nano-max-new-tokens=512".into(),
            "--funasr-nano-language=en".into(),
            "--funasr-nano-hotwords=Arco,Kiro".into(),
        ]
    );
    assert_eq!(
        transcription_args(&files, &VoiceSettings::default(), None).len(),
        6
    );

    // The 48-word limit applies after filtering and before deduplication.
    settings.terms = vec!["spoken = Arco".into(); 47];
    settings
        .terms
        .extend(["drop =", "Kiro", "overflow"].map(String::from));
    assert_eq!(model_hotwords(&files, &settings), "Arco,Kiro");
}

fn configure_qwen(root: &Path, settings: &mut arco_proto::rpc::VoiceSettings) -> PathBuf {
    let qwen = MODELS[1].dir(root);
    let frontend = asset_file(&qwen, "archive/conv_frontend.onnx");
    asset_file(&qwen, "archive/encoder.onnx");
    let encoder = asset_file(&qwen, "archive/encoder.int8.onnx");
    let decoder = asset_file(&qwen, "archive/decoder.q4.onnx");
    assert!(find_model(&qwen, ModelKind::Qwen3Asr).is_none());
    let tokenizer = asset_file(&qwen, "archive/tokenizer/tokenizer.json");
    let qwen_defaults = DEVELOPER_HOTWORDS
        .iter()
        .filter(|word| !["Kiro", "Arco"].contains(word))
        .copied()
        .collect::<Vec<_>>()
        .join(",");
    settings.developer_terms = false;
    assert_eq!(
        transcription_args(
            &find_model(&qwen, ModelKind::Qwen3Asr).unwrap(),
            settings,
            None
        )
        .last(),
        Some(&"--qwen3-asr-hotwords=Arco,Kiro".into())
    );
    settings.developer_terms = true;
    let qwen_args = transcription_args(
        &find_model(&qwen, ModelKind::Qwen3Asr).unwrap(),
        settings,
        Some("zh"),
    );
    assert_eq!(
        qwen_args,
        [
            arg_kv("--qwen3-asr-conv-frontend=", &frontend),
            arg_kv("--qwen3-asr-encoder=", &encoder),
            arg_kv("--qwen3-asr-decoder=", &decoder),
            arg_kv("--qwen3-asr-tokenizer=", tokenizer.parent().unwrap()),
            "--qwen3-asr-max-new-tokens=512".into(),
            "--qwen3-asr-max-total-len=1024".into(),
            format!("--qwen3-asr-hotwords=Arco,Kiro,{qwen_defaults}").into(),
        ]
    );

    MODELS[2].dir(root)
}

#[test]
fn terms_parse_words_and_replacements_and_fold_the_legacy_map() {
    let lines = vec![
        "Tailscale".to_owned(),
        "千兆 Scale = Tailscale".into(),
        " clog = Claude ".into(),
        "drop me =".into(),
        "= ignored".into(),
    ];
    let terms = Terms::parse(&lines);
    assert_eq!(terms.words, ["Tailscale", "Tailscale", "Claude", "ignored"]);
    assert_eq!(
        terms.replacements,
        BTreeMap::from([
            ("clog".into(), "Claude".into()),
            ("drop me".into(), String::new()),
            ("千兆 Scale".into(), "Tailscale".into()),
        ])
    );

    let mut voice: VoiceSettings = serde_json::from_value(serde_json::json!({
        "terms": ["Kiro"],
        "replacements": { "维尔": "Arco" },
    }))
    .unwrap();
    assert!(voice.developer_terms);
    fold_legacy_terms(&mut voice);
    assert_eq!(voice.terms, ["Kiro", "维尔 = Arco"]);
    assert!(voice.replacements.is_empty());
    assert!(
        serde_json::to_value(&voice)
            .unwrap()
            .get("replacements")
            .is_none()
    );
}

#[test]
fn removes_only_standalone_fillers() {
    for (input, expected) in [
        ("嗯……我想想，先把这个改了吧。", "我想想，先把这个改了吧。"),
        ("好，嗯，就这样", "好，就这样"),
        ("好嗯，走吧", "好，走吧"),
        ("嗯嗯。", ""),
        ("呃 那个文件删掉", "那个文件删掉"),
        (
            "Um, I think, uh, we should ship it",
            "I think, we should ship it",
        ),
        ("so um we wait", "so we wait"),
        ("Hmm.", ""),
    ] {
        assert_eq!(remove_fillers(input), expected, "{input}");
    }
    for unchanged in [
        "那个文件",
        "额度用完了",
        "好啊",
        "umbrella",
        "uh-huh",
        "Rum",
        "唔该",
    ] {
        assert_eq!(remove_fillers(unchanged), unchanged);
    }
}

#[test]
fn cleanup_prompt_lists_spellings_and_appends_instructions() {
    let mut settings = VoiceSettings {
        terms: vec!["Arco".into(), "clog = Claude".into()],
        developer_terms: false,
        cleanup_instructions: Some("  Use simplified Chinese.  ".into()),
        ..Default::default()
    };
    let terms = Terms::parse(&settings.terms);
    let prompt = cleanup_prompt(&settings, &terms);
    assert!(prompt.starts_with(CLEANUP_PROMPT));
    assert!(!prompt.contains("hesitation"));
    settings.remove_fillers = true;
    assert!(
        cleanup_prompt(&settings, &terms)
            .contains("\nRemove hesitation sounds such as um, uh, 嗯 and 呃.\nSpell these terms")
    );
    settings.remove_fillers = false;
    assert!(
        prompt.ends_with(
            "Spell these terms exactly like this: Arco, Claude\n\nUse simplified Chinese."
        )
    );
    settings.developer_terms = true;
    settings.cleanup_instructions = None;
    assert!(cleanup_prompt(&settings, &terms)
            .ends_with("exactly like this: Arco, Claude, Claude Code, Codex, Gemini, Antigravity, Devin, Kiro, GitHub, GitHub Actions, commit, push, pull request, diff, merge, rebase, branch, README, API, API key, JSON, CLI, bug, debug, refactor, typecheck, TypeScript, JavaScript, React, useEffect, useState, hook, Rust, cargo, pnpm, npm, Node, Python, WebSocket, HTTPS, Tailscale, Tauri, Docker, SQLite, Windows, macOS, Linux"));

    assert_eq!(
        plausible_cleanup("嗯，用 P N P M 装依赖", "<think>ok</think>\n用 pnpm 装依赖"),
        Some("用 pnpm 装依赖")
    );
    assert_eq!(plausible_cleanup("fix the bug", ""), None);
    assert_eq!(
        plausible_cleanup(
            "帮我看看这个报错是什么意思",
            "这个报错的意思是：你的依赖版本冲突了，需要把 lock 文件删掉，然后重新安装一遍所有依赖，再运行测试确认问题已经解决。"
        ),
        None
    );
    assert_eq!(
        plausible_cleanup(
            "把第一段到第五段全部重写一遍，保持原来的意思，但是语气要更正式一些",
            "好"
        ),
        None
    );
}

#[tokio::test]
async fn cleanup_sends_the_transcript_to_the_local_model_and_reapplies_replacements() {
    use axum::{Json, Router, routing::post};
    let seen = Arc::new(Mutex::new(None::<serde_json::Value>));
    let captured = Arc::clone(&seen);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<serde_json::Value>| {
            let captured = Arc::clone(&captured);
            async move {
                *captured.lock().unwrap() = Some(body);
                Json(serde_json::json!({
                    "choices": [{ "message": { "content": "用 clog 改一下 README" } }]
                }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });

    let manager = VoiceManager::default();
    let mut settings = VoiceSettings {
        terms: vec!["clog = Claude".into()],
        ..Default::default()
    };
    let unchanged = manager.cleanup(&settings, "原文".into()).await.unwrap();
    assert_eq!(unchanged.text, "原文");

    settings.cleanup_url = Some(format!("http://{address}/v1/chat/completions"));
    settings.cleanup_model = Some("qwen3:4b".into());
    let result = manager
        .cleanup(&settings, "嗯用 clog 改一下 read me".into())
        .await
        .unwrap();
    assert_eq!(result.text, "用 Claude 改一下 README");
    let body = seen.lock().unwrap().take().unwrap();
    assert_eq!(body["model"], "qwen3:4b");
    assert_eq!(body["temperature"], 0);
    assert_eq!(body["messages"][1]["content"], "嗯用 clog 改一下 read me");
    assert!(
        body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Spell these terms exactly like this: Claude, Claude Code")
    );

    settings.cleanup_url = Some(format!("http://{address}/missing"));
    let error = manager.cleanup(&settings, "原文".into()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::AgentUnavailable);
    assert!(error.message.contains("HTTP 404"), "{}", error.message);
}

#[test]
fn joins_spelled_out_capitals_only() {
    assert_eq!(join_spelled_letters("用P N P M装一下"), "用PNPM装一下");
    assert_eq!(
        join_spelled_letters("检查一下T L S的H T T P S证书"),
        "检查一下TLS的HTTPS证书"
    );
    assert_eq!(join_spelled_letters("A B testing"), "AB testing");
    for unchanged in [
        "Plan A",
        "I am here",
        "Run A, then B",
        "use X Ray",
        "pnpm",
        "I/O",
    ] {
        assert_eq!(join_spelled_letters(unchanged), unchanged);
    }
}

#[test]
fn only_reads_the_punctuation_result_line() {
    let entry = |direction, text: &str| RawEntry {
        ts: 0,
        direction,
        text: text.into(),
    };
    let mut log: Vec<_> = [
        "OfflinePunctuationConfig(model=ct-transformer)",
        "Elapsed seconds: 0.567 s",
        "Input text: 你好 Arco",
        "Output text: ",
    ]
    .into_iter()
    .map(|line| entry(RawDirection::Stderr, line))
    .collect();
    assert_eq!(parse_punctuation_output(&log), None);
    log.push(entry(RawDirection::Received, "你好，Arco。"));
    assert_eq!(
        parse_punctuation_output(&log).as_deref(),
        Some("你好，Arco。")
    );
    log.push(entry(RawDirection::Received, "unexpected extra output"));
    assert_eq!(parse_punctuation_output(&log), None);
}

#[tokio::test]
async fn unknown_model_uninstall_preserves_install_error() {
    let root = tempfile::tempdir().unwrap();
    let manager = VoiceManager::default();
    let settings = VoiceSettings::default();
    *manager.last_error.lock().unwrap() = Some("Download interrupted".into());
    let error = manager
        .uninstall(root.path(), &settings, Some("unknown"))
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(
        manager.status(root.path(), &settings).error.as_deref(),
        Some("Download interrupted")
    );
}

#[tokio::test]
async fn reports_and_removes_models_independently_of_legacy_assets() {
    let root = tempfile::tempdir().unwrap();
    let voice = root.path().join("voice");
    let manager = VoiceManager::default();
    let settings = VoiceSettings::default();
    asset_file(&voice, "model/old/model.int8.onnx");
    asset_file(&voice, "model/old/tokens.txt");
    let binary = asset_file(
        &voice.join("runtime/bin"),
        &executable("sherpa-onnx-offline"),
    );
    let status = manager.status(&voice, &settings);
    assert_eq!(status.active_model_id, "sense-voice");
    assert!(!status.installed);
    assert!(!status.ready);
    assert_eq!(status.download_bytes, MODELS[0].download_bytes());
    assert_eq!(status.models.iter().filter(|model| model.active).count(), 1);

    let sense = MODELS[0].dir(&voice);
    asset_file(&sense, "model.int8.onnx");
    asset_file(&sense, "tokens.txt");
    asset_file(&sense, "punct/model.onnx");
    let qwen = MODELS[1].dir(&voice);
    for name in [
        "conv_frontend.onnx",
        "encoder.onnx",
        "decoder.onnx",
        "tokenizer/tokenizer.json",
    ] {
        asset_file(&qwen, name);
    }
    let status = manager.status(&voice, &settings);
    assert!(status.installed && status.ready);
    assert!(status.models[1].installed && status.models[1].native_punctuation);
    assert!(status.models[1].installed_bytes > 0);
    let status = manager
        .uninstall(&voice, &settings, Some("sense-voice"))
        .await
        .unwrap();
    assert!(!status.installed);
    assert!(status.models[1].installed && binary.exists());
    manager
        .uninstall(&voice, &settings, Some("qwen3-asr"))
        .await
        .unwrap();
    assert!(!binary.exists());
    assert!(voice.join("model").exists());
    manager.uninstall(&voice, &settings, None).await.unwrap();
    assert!(!voice.exists());
}

#[test]
fn validates_wav_and_strips_sensevoice_tags() {
    assert!(validate_wav(b"not a wav").is_err());
    let mut wav = vec![0u8; 44];
    wav[0..4].copy_from_slice(b"RIFF");
    wav[8..12].copy_from_slice(b"WAVE");
    assert!(validate_wav(&wav).is_ok());
    assert_eq!(
        strip_sensevoice_tags("<|zh|><|NEUTRAL|><|Speech|>你好 Arco 世界"),
        "你好 Arco 世界"
    );
}

#[test]
fn applies_deterministic_replacements_without_corrupting_words() {
    let rules = BTreeMap::from([
        ("claude code".into(), "Claude Code".into()),
        ("ai".into(), "AI".into()),
        ("维尔".into(), "Arco".into()),
    ]);
    assert_eq!(
        apply_replacements("在维尔里用 claude code 改 main 里的 ai 配置", &rules),
        "在Arco里用 Claude Code 改 main 里的 AI 配置"
    );
}

#[test]
fn parses_sherpa_json_from_either_stdout_or_stderr() {
    let lines = [
        "Loading model...",
        r#"{"lang":"<|zh|>","text":"<|zh|>测试语音输入"}"#,
    ];
    let text = parse_sherpa_lines(lines.into_iter());
    assert_eq!(strip_sensevoice_tags(&text), "测试语音输入");
}

#[test]
fn validates_voice_endpoint_url_and_rejects_credentials() {
    let mut settings = VoiceSettings::default();
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_ok());
    settings.endpoint_url = Some("http://127.0.0.1:8080/v1/audio/transcriptions".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_ok());
    settings.endpoint_url = Some("http://user:pass@127.0.0.1:8080/v1/audio/transcriptions".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
    settings.endpoint_url = Some("file:///etc/passwd".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
    settings.endpoint_url = None;
    settings.cleanup_url = Some("http://user:pass@127.0.0.1:11434/v1/chat/completions".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
    settings.cleanup_url = Some("http://127.0.0.1:11434/v1/chat/completions".into());
    settings.language = Some("zh".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_ok());
    settings.language = Some("klingon".into());
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
    settings.language = None;
    settings.terms = vec![String::new(); MAX_TERMS + 1];
    assert!(validate_settings(&VoiceSettings::default(), &settings).is_err());
    assert!(validate_settings(&settings.clone(), &settings).is_ok());
}

#[test]
fn cleans_stale_tmp_entries_inside_voice_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tmp_dir = root.join(".tmpLeftover");
    fs::create_dir_all(&tmp_dir).unwrap();
    fs::write(tmp_dir.join("part"), b"123").unwrap();
    let tmp_file = root.join(".tmpFile");
    fs::write(&tmp_file, b"456").unwrap();
    let keep = root.join("models");
    fs::create_dir_all(&keep).unwrap();

    // With 30m threshold, freshly created temp entries stay untouched.
    cleanup_stale_temp(root, Some(Duration::from_secs(1800)));
    assert!(tmp_dir.exists() && tmp_file.exists());

    // With no age limit (before install), stale temp entries are cleared while models stay.
    cleanup_stale_temp(root, None);
    assert!(!tmp_dir.exists() && !tmp_file.exists());
    assert!(keep.exists());
}

#[tokio::test]
#[ignore = "uses locally installed sherpa-onnx runtime and voice models under ~/.arco/voice"]
async fn warm_native_voice_engine_benchmarks_qwen3_and_funasr() {
    let voice_root = std::env::home_dir().unwrap().join(".arco/voice");
    let manager = VoiceManager::default();
    for model_id in ["qwen3-asr", "funasr-nano"] {
        let wav_path = files_in(&voice_root.join("models").join(model_id))
            .into_iter()
            .find(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
            })
            .expect("sample wav");
        let wav_b64 =
            base64::engine::general_purpose::STANDARD.encode(fs::read(&wav_path).unwrap());
        let settings = VoiceSettings {
            model_id: Some(model_id.into()),
            ..Default::default()
        };
        let cold = manager
            .transcribe(
                &voice_root,
                &settings,
                VoiceTranscribeParams {
                    audio_base64: wav_b64.clone(),
                    language: None,
                },
            )
            .await
            .unwrap();
        let warm = manager
            .transcribe(
                &voice_root,
                &settings,
                VoiceTranscribeParams {
                    audio_base64: wav_b64,
                    language: None,
                },
            )
            .await
            .unwrap();
        assert!(
            !warm.text.trim().is_empty(),
            "{model_id} produced empty output"
        );
        eprintln!(
            "{model_id}: cold={}ms, warm={}ms, text={:?}",
            cold.duration_ms, warm.duration_ms, warm.text
        );
        assert!(
            warm.duration_ms < cold.duration_ms,
            "{model_id}: expected warm ({}) < cold ({})",
            warm.duration_ms,
            cold.duration_ms
        );
    }
    manager.unload().await;
}
