use super::{Route, Target, ThreadOpenResult, access};
use crate::history::is_codex;
use arco_agent_api::is_access_option;
use arco_proto::ConfigOption;

impl Route {
    pub(super) fn review_permissions(
        &mut self,
        source: &ThreadOpenResult,
        target: &Target,
        options: &[ConfigOption],
        labels: &mut Vec<String>,
        fresh: bool,
    ) {
        let mut effective = options.to_vec();
        let mut complete = true;
        for option in effective.iter_mut().filter(|o| is_access_option(o)) {
            let Some(value) = inherited_value(
                &source.thread.agent_id,
                &source.options,
                &target.agent_id,
                &option.id,
            )
            .filter(|v| !v.is_empty() && option.choices.iter().any(|c| c.value == *v)) else {
                complete = false;
                continue;
            };
            option.current_value = value.into();
            self.inherited.insert(option.id.clone(), value.into());
        }
        self.reviewed_access = access(&effective);
        let prefix = if complete {
            "Target inherited"
        } else if !self.inherited.is_empty() || !access(&source.options).is_empty() {
            "Target updated"
        } else if fresh {
            "Target default"
        } else {
            "Target"
        };
        labels.extend(
            self.reviewed_access
                .iter()
                .map(|v| format!("{prefix} · {v}")),
        );
        if self.reviewed_access.is_empty() {
            labels.push("Target permissions unknown".into());
        }
    }
}

fn inherited_value<'a>(
    from: &str,
    source: &'a [ConfigOption],
    to: &str,
    key: &str,
) -> Option<&'a str> {
    let get = |id: &str| {
        source
            .iter()
            .find(|o| o.id == id && is_access_option(o))
            .map(|o| o.current_value.as_str())
            .filter(|s| !s.is_empty())
    };
    let mode = get("mode");
    let profile = get("permissions");
    let sandbox = get("sandbox").or_else(|| match profile? {
        ":read-only" => Some("read-only"),
        ":workspace" => Some("workspace-write"),
        ":danger-full-access" => Some("danger-full-access"),
        _ => None,
    });
    if is_codex(to) {
        if is_codex(from) {
            // Codex configuration directories can define different permissions under the same ID.
            if profile
                .is_some_and(|v| !matches!(v, ":read-only" | ":workspace" | ":danger-full-access"))
            {
                return None;
            }
            match key {
                "mode" => return mode.filter(|v| matches!(*v, "default" | "plan")),
                "approvalPolicy" => {
                    return get(key).filter(|v| {
                        matches!(*v, "on-request" | "never" | "untrusted" | "on-failure")
                    });
                }
                _ => {}
            }
        }
        let scope = if is_codex(from) {
            sandbox
                .filter(|v| matches!(*v, "read-only" | "workspace-write" | "danger-full-access"))?
        } else {
            // Turbo controls approvals, not the Codex sandbox.
            match (from, mode?) {
                ("antigravity" | "claude", "plan") => "read-only",
                ("antigravity", "default" | "turbo")
                | ("claude", "default" | "acceptEdits" | "auto" | "bypassPermissions") => {
                    "workspace-write"
                }
                _ => return None,
            }
        };
        return match key {
            "mode" if !is_codex(from) => Some(if mode == Some("plan") {
                "plan"
            } else {
                "default"
            }),
            "approvalPolicy" if !is_codex(from) => Some(match mode? {
                "turbo" | "bypassPermissions" => "never",
                _ => "on-request",
            }),
            "sandbox" => Some(scope),
            "permissions" => match scope {
                "read-only" => Some(":read-only"),
                "workspace-write" => Some(":workspace"),
                "danger-full-access" => Some(":danger-full-access"),
                _ => None,
            },
            _ => None,
        };
    }
    if key == "mode" && matches!(to, "antigravity" | "claude") {
        if is_codex(from) {
            if mode == Some("plan") || sandbox == Some("read-only") {
                return Some("plan");
            }
            return match (sandbox?, get("approvalPolicy")?) {
                ("danger-full-access", "never") => Some(if to == "claude" {
                    "bypassPermissions"
                } else {
                    "turbo"
                }),
                (_, "on-request" | "untrusted") => Some("default"),
                _ => None,
            };
        }
        return match (from, to, mode?) {
            ("claude", "antigravity", "bypassPermissions") => Some("turbo"),
            ("claude" | "antigravity", _, v @ ("default" | "plan")) => Some(v),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_independent_access_controls_and_restricted_modes() {
        let controls = |values: &[(&str, &str)]| -> Vec<ConfigOption> {
            values.iter().map(|(id, value)| serde_json::from_value(serde_json::json!({
                "id":id,"name":id,"category":"mode","currentValue":value,"choices":[{"value":value,"name":value}]
            })).unwrap()).collect()
        };
        let profile = "codex-0123456789abcdef";
        for (mode, sandbox, approval, expected) in [
            ("plan", "danger-full-access", "never", Some("plan")),
            ("default", "read-only", "never", Some("plan")),
            ("default", "workspace-write", "on-request", Some("default")),
            ("default", "workspace-write", "never", None),
            ("default", "danger-full-access", "never", Some("turbo")),
        ] {
            let source = controls(&[
                ("mode", mode),
                ("sandbox", sandbox),
                ("approvalPolicy", approval),
            ]);
            let value = |to, key| inherited_value("codex", &source, to, key);
            assert_eq!(value(profile, "mode"), Some(mode));
            assert_eq!(value(profile, "sandbox"), Some(sandbox));
            assert_eq!(value(profile, "approvalPolicy"), Some(approval));
            assert_eq!(value("antigravity", "mode"), expected);
        }
        for (mode, scope, policy) in [
            ("default", ":workspace", "on-request"),
            ("turbo", ":workspace", "never"),
            ("plan", ":read-only", "on-request"),
        ] {
            let source = controls(&[("mode", mode)]);
            let value = |key| inherited_value("antigravity", &source, profile, key);
            assert_eq!(value("permissions"), Some(scope));
            assert_eq!(value("approvalPolicy"), Some(policy));
        }
        let custom = controls(&[("permissions", "dev"), ("approvalPolicy", "never")]);
        assert_eq!(
            inherited_value("codex", &custom, profile, "permissions"),
            None
        );
        assert_eq!(
            inherited_value("codex", &custom, profile, "approvalPolicy"),
            None
        );
        let custom = controls(&[("mode", "default")]);
        assert_eq!(
            inherited_value("custom-a", &custom, "custom-b", "mode"),
            None
        );
    }
}
