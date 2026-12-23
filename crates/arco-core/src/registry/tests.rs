use super::*;

#[cfg(all(feature = "acp", feature = "claude", feature = "codex"))]
#[test]
fn every_registered_agent_accepts_an_ordered_text_takeover() {
    let root = tempfile::tempdir().unwrap();
    let mut settings = Settings::default();
    let added: Vec<_> = accounts::HARNESSES
        .iter()
        .map(|harness| {
            let folder = root.path().to_str().unwrap().to_owned();
            let config = arco_proto::rpc::AgentSettings {
                env: BTreeMap::from([(harness.variable.to_owned(), folder)]),
                ..Default::default()
            };
            let id = harness.agent_id(root.path()).unwrap();
            settings.agents.insert(id.clone(), config);
            id
        })
        .collect();
    settings
        .custom_acp_agents
        .push(arco_proto::rpc::CustomAcpAgent {
            id: "custom-fixture".into(),
            name: "Custom".into(),
            command: "missing-fixture".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        });
    let registry = Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
    let content = [
        arco_proto::ContentBlock::Text {
            text: format!(
                "{}[\"Source\",\"User\",\"Context\"]\n\n",
                arco_proto::conversation::HANDOFF_HEADER
            ),
        },
        arco_proto::ContentBlock::Text {
            text: "Continue".into(),
        },
    ];
    let expected: Vec<_> = ["codex", "claude", "custom-fixture"]
        .into_iter()
        .chain(added.iter().map(String::as_str))
        .chain(cfg!(feature = "pi").then_some("pi"))
        .chain(ACP_BUILTINS.iter().map(|entry| entry.id))
        .collect();
    for id in &expected {
        registry
            .get(id)
            .unwrap()
            .validate_takeover(&content, root.path(), false)
            .unwrap_or_else(|error| panic!("{id} refused the handoff: {error:?}"));
    }
    assert_eq!(registry.all().count(), expected.len());
}

#[cfg(feature = "pi")]
#[test]
fn a_path_to_pis_old_adapter_no_longer_counts() {
    let folder = tempfile::tempdir().unwrap();
    let own = folder.path().join("my-pi.exe");
    std::fs::write(&own, "").unwrap();
    let path = |binary: &std::path::Path| {
        let mut settings = Settings::default();
        let config = arco_proto::rpc::AgentSettings {
            enabled: true,
            binary_path: Some(binary.to_str().unwrap().into()),
            ..Default::default()
        };
        settings.agents.insert("pi".into(), config);
        let registry = Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
        registry.get("pi").unwrap().snapshot().unwrap().path
    };
    assert_eq!(path(&own).as_deref(), own.to_str());
    let adapter = folder.path().join("pi-acp.cmd");
    std::fs::write(&adapter, "").unwrap();
    assert_ne!(path(&adapter).as_deref(), adapter.to_str());
}

#[cfg(all(test, feature = "acp"))]
#[test]
fn devin_respects_explicit_process_model() {
    use arco_agent_api::process::SpawnSpec;

    let devin = find_builtin("devin");
    for args in [
        vec!["--process-model", "in-process"],
        vec!["--process-model=in-process"],
    ] {
        let mut spec = SpawnSpec::new("devin");
        spec.args.extend(args.iter().map(|arg| (*arg).into()));
        acp_defaults(devin, &mut spec);
        assert_eq!(spec.args[0], "acp");
        assert_eq!(spec.args.len(), args.len() + 1);
    }
    let mut spec = SpawnSpec::new("devin");
    acp_defaults(devin, &mut spec);
    assert_eq!(spec.args, ["acp", "--process-model", "in-process"]);
}

#[cfg(all(test, feature = "acp"))]
#[test]
fn builtin_acp_presets_construct_idempotent_args_and_unique_ids() {
    use arco_agent_api::process::SpawnSpec;
    use std::collections::HashSet;

    let mut ids = HashSet::new();
    for builtin in ACP_BUILTINS {
        assert!(
            ids.insert(builtin.id),
            "duplicate builtin id {}",
            builtin.id
        );
        let mut spec = SpawnSpec::new(builtin.commands[0]);
        acp_defaults(builtin, &mut spec);
        let first = spec.args.clone();
        acp_defaults(builtin, &mut spec);
        assert_eq!(
            spec.args, first,
            "acp_defaults not idempotent for {}",
            builtin.id
        );
        let expected: Vec<std::ffi::OsString> =
            builtin.default_args.iter().map(Into::into).collect();
        assert_eq!(spec.args, expected, "unexpected args for {}", builtin.id);
    }

    let mut gemini = SpawnSpec::new("gemini");
    gemini.args = vec!["--model".into(), "pro".into()];
    acp_defaults(find_builtin("gemini"), &mut gemini);
    assert_eq!(gemini.args, ["--acp", "--model", "pro"]);

    verify_amp_arguments()
}

#[cfg(all(test, feature = "acp"))]
fn verify_amp_arguments() {
    use arco_agent_api::process::SpawnSpec;
    let mut amp = SpawnSpec::new("amp-acp");
    acp_defaults(find_builtin("amp"), &mut amp);
    assert!(amp.args.is_empty());

    let mut droid = SpawnSpec::new("droid");
    droid
        .env
        .insert("DROID_DISABLE_AUTO_UPDATE".into(), "false".into());
    acp_defaults(find_builtin("droid"), &mut droid);
    assert_eq!(droid.args, ["exec", "--output-format", "acp-daemon"]);
    assert_eq!(
        droid
            .env
            .get(std::ffi::OsStr::new("DROID_DISABLE_AUTO_UPDATE"))
            .unwrap(),
        "false"
    );
    assert_eq!(
        droid
            .env
            .get(std::ffi::OsStr::new("FACTORY_DROID_AUTO_UPDATE_ENABLED"))
            .unwrap(),
        "false"
    );

    let mut deepseek = SpawnSpec::new("dsh");
    deepseek.args = vec!["--profile=acp".into(), "--verbose".into()];
    acp_defaults(find_builtin("deepseek"), &mut deepseek);
    assert_eq!(deepseek.args, ["--profile=acp", "--verbose"]);

    let mut deepseek_after_sep = SpawnSpec::new("dsh");
    deepseek_after_sep.args = vec!["--".into(), "--profile=acp".into()];
    acp_defaults(find_builtin("deepseek"), &mut deepseek_after_sep);
    assert_eq!(
        deepseek_after_sep.args,
        ["--profile", "acp", "--", "--profile=acp"]
    );

    let mut deepseek_dangling = SpawnSpec::new("dsh");
    deepseek_dangling.args = vec!["--profile".into()];
    acp_defaults(find_builtin("deepseek"), &mut deepseek_dangling);
    assert_eq!(deepseek_dangling.args, ["--profile", "acp", "--profile"]);

    let mut codebuddy = SpawnSpec::new("codebuddy");
    acp_defaults(find_builtin("codebuddy"), &mut codebuddy);
    assert_eq!(codebuddy.args, ["--acp"]);

    let mut codebuddy_after_sep = SpawnSpec::new("codebuddy");
    codebuddy_after_sep.args = vec!["--".into(), "--acp".into()];
    acp_defaults(find_builtin("codebuddy"), &mut codebuddy_after_sep);
    assert_eq!(codebuddy_after_sep.args, ["--acp", "--", "--acp"]);
}

#[cfg(all(test, feature = "acp"))]
#[tokio::test]
async fn kiro_is_registered_once_and_uses_builtin_overrides() {
    use arco_agent_api::process::SpawnSpec;
    use arco_proto::rpc::{AgentSettings, CustomAcpAgent};

    let mut spec = SpawnSpec::new("kiro-cli");
    let kiro = find_builtin("kiro");
    acp_defaults(kiro, &mut spec);
    acp_defaults(kiro, &mut spec);
    assert_eq!(spec.args, ["acp"]);

    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing-kiro");
    let mut settings = Settings::default();
    settings.custom_acp_agents.push(CustomAcpAgent {
        id: "kiro".into(),
        name: "Legacy Kiro".into(),
        command: std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        args: Vec::new(),
        env: BTreeMap::new(),
    });
    settings.agents.insert(
        "kiro".into(),
        AgentSettings {
            binary_path: Some(missing.to_string_lossy().into_owned()),
            ..Default::default()
        },
    );
    let registry = Registry::from_settings(&settings, std::path::Path::new("")).unwrap();
    check_kiro_registration(registry).await
}

#[cfg(all(test, feature = "acp"))]
async fn check_kiro_registration(registry: crate::registry::Registry) {
    use arco_proto::rpc::{AgentSettings, CustomAcpAgent};
    assert_eq!(
        registry.all().filter(|agent| agent.id() == "kiro").count(),
        1
    );
    let info = registry.get("kiro").unwrap().info().await;
    assert_eq!(info.name, "Kiro");
    assert!(!info.installed);

    let custom_gemini_path = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut fallback_settings = Settings::default();
    fallback_settings.agents.insert(
        "gemini".into(),
        AgentSettings {
            binary_path: None,
            ..Default::default()
        },
    );
    fallback_settings.custom_acp_agents.push(CustomAcpAgent {
        id: "gemini".into(),
        name: "Custom Gemini".into(),
        command: custom_gemini_path,
        args: vec!["--experimental-acp".into()],
        env: BTreeMap::new(),
    });
    let custom_deepseek_path = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    fallback_settings.custom_acp_agents.push(CustomAcpAgent {
        id: "deepseek".into(),
        name: "Custom DeepSeek".into(),
        command: custom_deepseek_path,
        args: vec!["--profile".into(), "acp".into()],
        env: BTreeMap::new(),
    });
    let fallback_registry =
        Registry::from_settings(&fallback_settings, std::path::Path::new("")).unwrap();
    let gemini_info = fallback_registry.get("gemini").unwrap().info().await;
    if detection::acp("gemini").is_none() {
        assert!(gemini_info.installed);
    }
    assert!(
        fallback_registry
            .get("deepseek")
            .unwrap()
            .info()
            .await
            .installed
    );
}
