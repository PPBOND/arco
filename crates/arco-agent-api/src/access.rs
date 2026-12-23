use super::*;

pub fn reviewed_access(options: &[arco_proto::ConfigOption]) -> Vec<String> {
    owned_access(options.to_vec())
}

pub fn is_access_option(o: &ConfigOption) -> bool {
    o.category == ConfigCategory::Mode
        || ["sandbox", "approval", "permission", "access", "bypass"]
            .iter()
            .any(|key| o.id.to_ascii_lowercase().contains(key))
        || o.choices.iter().any(|c| c.danger)
}

pub(super) fn owned_access(mut options: Vec<arco_proto::ConfigOption>) -> Vec<String> {
    normalize_option_danger(&mut options);
    let mut result: Vec<_> = options
        .iter()
        .filter(|o| is_access_option(o))
        .map(|o| {
            let danger = o
                .choices
                .iter()
                .any(|c| c.value == o.current_value && c.danger);
            format!(
                "{}={}{}",
                o.id,
                o.current_value,
                if danger { " (elevated)" } else { "" }
            )
        })
        .collect();
    result.sort();
    result
}

pub const TARGET_ACCESS_CHANGED: &str = "Target permissions changed. Review them again.";

pub fn verify_reviewed_access(session: &dyn Session) -> Result<()> {
    REVIEWED_ACCESS
        .try_with(|expected| {
            let actual = owned_access(session.current_options().unwrap_or_default());
            if &actual == expected {
                Ok(())
            } else {
                let _ = SUBMISSION_TRACE.try_with(|trace| trace.changed_access.set(actual));
                Err(AgentError::new(
                    ErrorCode::BadRequest,
                    TARGET_ACCESS_CHANGED,
                ))
            }
        })
        .unwrap_or(Ok(()))
}

/// Preserve the native ACP values; only Goose uses "auto" for unrestricted tool approvals.
pub fn normalize_goose_modes(options: &mut [ConfigOption]) {
    for mode in options
        .iter_mut()
        .filter(|o| o.id == "mode" && o.category == ConfigCategory::Mode)
    {
        for choice in &mut mode.choices {
            let label = match choice.value.as_str() {
                "auto" => {
                    choice.danger = true;
                    "Never ask"
                }
                "approve" => "Ask every time",
                "smart_approve" => "Smart approval",
                _ => continue,
            };
            if choice.name == choice.value {
                choice.name = label.into();
            }
        }
    }
}

pub fn normalize_option_danger(options: &mut [ConfigOption]) {
    for option in options {
        let id = option.id.to_lowercase();
        let name = option.name.to_lowercase();
        let matches_option = |term| id.contains(term) || name.contains(term);
        let mode = id
            .split("model")
            .chain(name.split("model"))
            .any(|part| part.contains("mode"));
        if option.category != ConfigCategory::Mode
            && !mode
            && ![
                "perm",
                "approval",
                "sandbox",
                "autopilot",
                "trust",
                "safety",
                "policy",
            ]
            .into_iter()
            .any(matches_option)
        {
            continue;
        }
        let autopilot = matches_option("autopilot");
        let approval = matches_option("approval");
        for choice in &mut option.choices {
            choice.danger |= (approval && choice.value.trim().eq_ignore_ascii_case("never"))
                || [&choice.value, &choice.name].into_iter().any(|text| {
                    let text = text.trim().to_lowercase();
                    (autopilot && matches!(text.as_str(), "on" | "true" | "enabled" | "always"))
                        || [
                            "bypass",
                            "yolo",
                            "danger",
                            "full-access",
                            "full_access",
                            "full access",
                            "unrestricted",
                            "skip-permissions",
                            "skip_permissions",
                            "dontask",
                            "dont-ask",
                            "autonomous",
                            "trust-all",
                            "trust_all",
                            "allow-all",
                            "allow_all",
                            "turbo",
                        ]
                        .into_iter()
                        .any(|term| text.contains(term))
                });
        }
    }
}

#[cfg(test)]
#[test]
fn normalizes_builtin_and_custom_agent_choices() {
    use serde_json::json;

    for (id, category, value, label, danger) in [
        (
            "mode",
            "mode",
            "bypassPermissions",
            "Bypass permissions",
            true,
        ),
        (
            "permissions",
            "other",
            ":danger-full-access",
            "Full access",
            true,
        ),
        ("approvalPolicy", "other", "never", "Never", true),
        ("mode", "mode", "bypass", "Bypass", true),
        ("mode", "mode", "autonomous", "Autonomous", true),
        ("autopilot", "other", "on", "On", true),
        ("autopilot", "other", "choice-id", "Enabled", true),
        ("mode", "mode", "auto", "Auto", false),
        ("toolSafety", "other", "YOLO", "Advanced", true),
        ("mode", "mode", "turbo", "Turbo", true),
        ("model", "model", "yolo", "YOLO", false),
        ("model", "model", "gpt-4-turbo", "GPT-4 Turbo", false),
    ] {
        let mut option: ConfigOption = serde_json::from_value(json!({
            "id": id, "name": id, "category": category, "currentValue": value,
            "choices": [{"value": value, "name": label}]
        }))
        .unwrap();
        normalize_option_danger(std::slice::from_mut(&mut option));
        assert_eq!(option.choices[0].danger, danger, "{id}={value}");
    }
    let mut option: ConfigOption = serde_json::from_value(json!({
        "id": "mode", "name": "Mode", "category": "mode", "currentValue": "auto",
        "choices": [
            {"value": "vendor-unsafe", "name": "Advanced", "danger": true},
            {"value": "default", "name": "Default"},
            {"value": "vibe", "name": "Vibe"},
            {"value": "plan", "name": "Plan"},
            {"value": "spec", "name": "Spec"},
            {"value": "ask", "name": "Ask"},
            {"value": "smart", "name": "Smart"},
            {"value": "accept-edits", "name": "Accept edits"},
            {"value": "acceptEdits", "name": "Accept edits"},
            {"value": "read-only", "name": "Read only"},
            {"value": "workspace-write", "name": "Workspace write"},
            {"value": "off", "name": "Off"},
            {"value": "false", "name": "False"}
        ]
    }))
    .unwrap();
    normalize_option_danger(std::slice::from_mut(&mut option));
    assert!(option.choices[0].danger);
    assert!(option.choices[1..].iter().all(|choice| !choice.danger));
}

pub fn gateway_origin(value: &str, official_hosts: &[&str]) -> Option<String> {
    let url = url::Url::parse(value.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || official_hosts.contains(&url.host_str()?.trim_end_matches('.'))
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}
