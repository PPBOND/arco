use super::*;

pub(super) fn account_info(
    account: Option<&Value>,
    base_url: Option<&str>,
    auth_required: bool,
) -> AgentAuth {
    let account = account.unwrap_or(&Value::Null);
    let label = string(account, "subscriptionType").map(|label| {
        match label.to_ascii_lowercase().as_str() {
            "pro" => "Claude Pro",
            "max" => "Claude Max",
            "team" => "Claude Team",
            "enterprise" => "Claude Enterprise",
            "free" => "Claude Free",
            _ => label,
        }
        .to_owned()
    });
    let endpoint = base_url.and_then(|url| gateway_origin(url, &["api.anthropic.com"]));
    let provider = string(account, "apiProvider")
        .filter(|provider| !provider.is_empty() && *provider != "firstParty")
        .map(|provider| {
            match provider {
                "bedrock" => "Bedrock",
                "vertex" => "Vertex AI",
                "foundry" => "Foundry",
                _ => provider,
            }
            .to_owned()
        })
        .or_else(|| endpoint.as_ref().map(|_| "custom".into()));
    let email = string(account, "email")
        .filter(|email| !email.is_empty())
        .map(str::to_owned);
    let signed_in = label.is_some() || email.is_some();
    let state = if auth_required {
        AuthState::Required
    } else if signed_in || provider.is_some() {
        AuthState::Ok
    } else {
        AuthState::Unknown
    };
    AgentAuth {
        state,
        methods: Vec::new(),
        account: label,
        provider,
        endpoint,
        email,
        can_sign_out: signed_in,
        services: Vec::new(),
    }
}

#[test]
fn subscription_provider_and_gateway_are_independent() {
    use serde_json::json;
    let account = json!({"subscriptionType": "pro", "apiProvider": "vertex"});
    let gateway = "https://user:secret@gateway.example:8443/v1?secret=yes#token";
    let auth = account_info(Some(&account), Some(gateway), false);
    assert_eq!(auth.account.as_deref(), Some("Claude Pro"));
    assert_eq!(auth.provider.as_deref(), Some("Vertex AI"));
    assert_eq!(
        auth.endpoint.as_deref(),
        Some("https://gateway.example:8443")
    );
    assert_eq!(auth.state, AuthState::Ok);
    let first_party = json!({"apiProvider": "firstParty"});
    let auth = account_info(Some(&first_party), Some(gateway), false);
    assert_eq!(auth.provider.as_deref(), Some("custom"));
    assert_eq!(auth.state, AuthState::Ok);
    let official = account_info(
        Some(&first_party),
        Some("https://api.anthropic.com/v1"),
        false,
    );
    assert_eq!(official.provider, None);
    assert_eq!(official.endpoint, None);
    assert_eq!(
        account_info(None, Some(gateway), true).state,
        AuthState::Required
    );
}

pub(super) fn reply_version(reply: Option<&Value>) -> Option<String> {
    reply
        .and_then(|reply| string(reply, "claude_code_version"))
        .map(str::to_owned)
}
