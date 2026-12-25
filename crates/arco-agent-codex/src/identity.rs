use super::*;

pub(super) fn auth_methods(requirements: &Value) -> Vec<AuthMethod> {
    if requirements["allowedLoginMethods"]
        .as_array()
        .is_some_and(|methods| !methods.iter().any(|method| method == "chatgpt"))
    {
        return Vec::new();
    }
    vec![
        AuthMethod {
            id: "chatgpt".into(),
            name: "Sign in with ChatGPT".into(),
            description: Some("Continue in your browser".into()),
            ..AuthMethod::default()
        },
        AuthMethod {
            id: "chatgptDeviceCode".into(),
            name: "Sign in with a device code".into(),
            description: Some("Continue in a browser on any device".into()),
            ..AuthMethod::default()
        },
    ]
}

pub(super) fn account_info(response: Option<&Value>, config_reply: Option<&Value>) -> AgentAuth {
    let response = response.unwrap_or(&Value::Null);
    let account = &response["account"];
    let config = &config_reply.unwrap_or(&Value::Null)["config"];
    let provider_id = config["model_provider"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case("openai"));
    let provider_config = provider_id
        .and_then(|id| config["model_providers"].get(id))
        .unwrap_or(&Value::Null);
    let official: &[&str] = if provider_id.is_some() {
        &[]
    } else {
        &["api.openai.com", "chatgpt.com"]
    };
    let endpoint = [
        &provider_config["base_url"],
        &config["openai_base_url"],
        &config["base_url"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find_map(|url| gateway_origin(url, official));
    let state = if account.is_object() || response["requiresOpenaiAuth"] == false {
        AuthState::Ok
    } else if response["requiresOpenaiAuth"] == true {
        AuthState::Required
    } else if provider_id.is_some()
        && provider_config["requiresOpenaiAuth"] != true
        && provider_config["requires_openai_auth"] != true
    {
        AuthState::Ok
    } else {
        AuthState::Unknown
    };
    provider_identity(account, state, provider_id, endpoint)
}

fn provider_identity(
    account: &Value,
    state: arco_proto::AuthState,
    provider_id: Option<&str>,
    endpoint: Option<String>,
) -> AgentAuth {
    let label = mapping::string(account, "workspaceName").or_else(|| {
        let plan = account["planType"].as_str().or(account["type"].as_str())?;
        Some(
            match plan.to_ascii_lowercase().as_str() {
                "plus" => "ChatGPT Plus",
                "pro" => "ChatGPT Pro",
                "go" => "ChatGPT Go",
                "team" => "ChatGPT Team",
                "business" => "ChatGPT Business",
                "edu" => "ChatGPT Edu",
                "enterprise" => "ChatGPT Enterprise",
                "free" => "ChatGPT Free",
                "apikey" | "api_key" => "API Key",
                _ => plan,
            }
            .to_owned(),
        )
    });
    AgentAuth {
        state,
        methods: Vec::new(),
        account: label,
        provider: provider_id
            .map(str::to_owned)
            .or_else(|| endpoint.as_ref().map(|_| "custom".into())),
        endpoint,
        email: mapping::string(account, "email").filter(|email| !email.is_empty()),
        can_sign_out: matches!(account["type"].as_str(), Some("chatgpt" | "apiKey")),
        services: Vec::new(),
    }
}

#[test]
fn codex_profile_keeps_its_identity_and_overrides_only_the_home() {
    let home = std::env::temp_dir().join("profile");
    let mut spec = SpawnSpec::new(std::env::current_exe().unwrap());
    spec.env.insert("codex_home".into(), "wrong".into());
    spec.env.insert("OTHER".into(), "preserved".into());
    let agent = CodexAgent::from_spec(Some(spec)).with_profile(
        "codex-1234567890abcdef".into(),
        "Codex · Work".into(),
        &home,
    );
    let info = agent.snapshot().unwrap();
    assert_eq!(info.id, "codex-1234567890abcdef");
    assert_eq!(info.name, "Codex · Work");
    assert_eq!(info.kind, AgentKind::Codex);
    let env = &agent.spec.as_ref().unwrap().env;
    assert_eq!(env.len(), 2);
    assert_eq!(env[std::ffi::OsStr::new("CODEX_HOME")], home.as_os_str());
    assert_eq!(env[std::ffi::OsStr::new("OTHER")], "preserved");
}

#[test]
fn custom_provider_and_account_label() {
    let config = json!({"config": {
        "model_provider": "magpie",
        "model_providers": {"magpie": {
            "base_url": "http://user:secret@127.0.0.1:3425/v1?key=secret#token"
        }}
    }});
    let plus = json!({"account": {"planType": "plus"}});
    let auth = account_info(Some(&plus), Some(&config));
    assert_eq!(auth.provider.as_deref(), Some("magpie"));
    assert_eq!(auth.endpoint.as_deref(), Some("http://127.0.0.1:3425"));
    assert_eq!(auth.account.as_deref(), Some("ChatGPT Plus"));
    assert_eq!(account_info(None, Some(&config)).state, AuthState::Ok);
    let required = json!({"requiresOpenaiAuth": true});
    assert_eq!(
        account_info(Some(&required), Some(&config)).state,
        AuthState::Required
    );
}

#[test]
fn gateway_override_and_legacy_account() {
    let config = json!({"config": {
        "model_provider": "OpenAI",
        "openai_base_url": "https://gateway.example/v1"
    }});
    let auth = account_info(None, Some(&config));
    assert_eq!(auth.provider.as_deref(), Some("custom"));
    assert_eq!(auth.endpoint.as_deref(), Some("https://gateway.example"));
    let official = json!({"config": {"openai_base_url": "https://api.openai.com/v1"}});
    assert_eq!(account_info(None, Some(&official)).provider, None);
    let key = json!({"account": {"type": "apiKey"}});
    assert_eq!(
        account_info(Some(&key), None).account.as_deref(),
        Some("API Key")
    );
}

#[test]
fn codex_child_task_labels_prefer_names_then_the_assigned_task() {
    let mut thread = json!({
        "id":"child", "agentNickname":"Ada", "agentRole":"reviewer",
        "source":{"subAgent":{"threadSpawn":{"parentThreadId":"parent","agentPath":"/root/desktop_relay"}}}
    });
    let child = mapping::record(&thread).unwrap();
    assert_eq!(child.parent_native_id.as_deref(), Some("parent"));
    assert_eq!(child.title, "Desktop relay");
    assert!(!child.resumable);
    assert!(mapping::record(&json!({"id":"hosted","originator":"arco","source":"vscode","attachedThreadParentId":"parent"})).unwrap().resumable);
    // The present app server mixes the spellings.
    let mixed = json!({"id":"child","parentThreadId":"parent","agentNickname":"Ada","source":{
        "subAgent":{"thread_spawn":{"parent_thread_id":"parent","agent_path":"/root/desktop_relay"}}}});
    assert_eq!(mapping::record(&mixed).unwrap().title, "Desktop relay");
    thread["agentPath"] = json!("/root/default");
    assert_eq!(mapping::record(&thread).unwrap().title, "Desktop relay");
    thread["name"] = json!("desktop_relay");
    thread["preview"] = json!("任务：修复子会话状态刷新。补充覆盖测试。");
    assert_eq!(
        mapping::record(&thread).unwrap().title,
        "修复子会话状态刷新"
    );
    thread["name"] = json!("My title");
    assert_eq!(mapping::record(&thread).unwrap().title, "My title");
    thread["name"] = json!(null);
    thread["preview"] = json!(null);
    thread["source"]["subAgent"]["threadSpawn"]["agentPath"] = json!(null);
    assert_eq!(mapping::record(&thread).unwrap().title, "Ada · reviewer");
}

#[test]
fn native_subagent_source_survives_an_interactive_originator() {
    let record = mapping::record(&json!({
        "id": "child", "originator": "codex_cli_rs", "source": "subAgentCompact"
    }))
    .unwrap();
    assert_eq!(record.origin.as_deref(), Some("codex_cli_rs"));
    assert!(record.internal);
}

#[test]
fn only_arco_originators_override_the_reported_ide_source() {
    for (originator, expected) in [
        ("Arco", arco_proto::ThreadSource::Arco),
        ("other-client", arco_proto::ThreadSource::Ide),
    ] {
        let record = mapping::record(&json!({
            "id": "thread", "originator": originator, "source": "vscode"
        }))
        .unwrap();
        assert_eq!(record.source, expected);
    }
}
