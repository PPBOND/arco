use super::{Route, Target, ThreadOpenResult, access};
use crate::history::is_codex;
use arco_agent_api::is_access_option;
use arco_proto::{ACCESS_OPTION, ConfigOption};

impl super::Core {
    /// Composer hint only. Preview recomputes this from the actual source,
    /// and the adapter checks the live destination before delivering text.
    pub fn suggested_handoff_mode<'a>(
        from: &str,
        options: &'a [ConfigOption],
        to: &str,
    ) -> Option<&'a str> {
        inherited_value(from, options, to, "mode")
    }
}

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
            let explicit = target.permission_mode.as_deref().filter(|_| {
                target.agent_id == "dario"
                    && option.id == "mode"
                    && option.category == arco_proto::ConfigCategory::Mode
            });
            let Some(value) = explicit
                .or_else(|| {
                    inherited_value(
                        &source.thread.agent_id,
                        &source.options,
                        &target.agent_id,
                        &option.id,
                    )
                })
                .filter(|v| !v.is_empty() && option.choices.iter().any(|c| c.value == *v))
            else {
                complete = false;
                continue;
            };
            option.current_value = value.into();
            self.inherited.insert(option.id.clone(), value.into());
        }
        self.reviewed_access = access(&effective);
        let prefix = if complete && target.permission_mode.is_some() {
            "Target selected"
        } else if complete {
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
    // The controls belong to the harness, whichever folder the agent uses.
    let (from, to) = (arco_proto::harness_of(from), arco_proto::harness_of(to));
    let mode = get("mode");
    let profile = get("permissions");
    let sandbox = get("sandbox").or_else(|| match profile? {
        ":read-only" => Some("read-only"),
        ":workspace" => Some("workspace-write"),
        ":danger-full-access" => Some("danger-full-access"),
        _ => None,
    });
    if to == "pi" && from != "pi" {
        return (key == ACCESS_OPTION)
            .then(|| pi_access(from, mode, sandbox, get("approvalPolicy")))
            .flatten();
    }
    if matches!(to, "goose" | "dario") && key == "mode" && is_codex(from) {
        // Dario's manual mode asks for approval. Never infer a bypass from Codex.
        if to == "dario"
            && (mode == Some("plan")
                || sandbox == Some("read-only")
                || profile == Some(":read-only"))
        {
            return Some("plan");
        }
        // Goose auto removes tool approvals without imposing a workspace boundary.
        if to == "goose"
            && mode == Some("default")
            && sandbox == Some("danger-full-access")
            && matches!(profile, None | Some(":danger-full-access"))
            && get("approvalPolicy") == Some("never")
        {
            return Some("auto");
        }
        let ordinary = mode == Some("default")
            && matches!(profile, None | Some(":workspace" | ":danger-full-access"))
            && matches!(
                sandbox,
                None | Some("workspace-write" | "danger-full-access")
            )
            && matches!(
                get("approvalPolicy"),
                None | Some("on-request" | "untrusted" | "on-failure" | "never")
            );
        return ordinary.then_some(if to == "dario" { "default" } else { "approve" });
    }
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
        if from == "pi" {
            // Pi never asks unless the user says so, which is no choice to carry over.
            return (get(ACCESS_OPTION)? == "ask").then_some("default");
        }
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

/// What Pi may do without asking: never more than the agent before it could.
fn pi_access(
    from: &str,
    mode: Option<&str>,
    sandbox: Option<&str>,
    approval: Option<&str>,
) -> Option<&'static str> {
    if is_codex(from) {
        return Some(match (mode, sandbox?, approval?) {
            (Some("plan"), ..) | (_, "read-only", _) => "ask",
            (_, "danger-full-access", "never") => "never",
            // Its commands had the sandbox around them, which Pi does not have.
            (_, "workspace-write", "never") => "accept-edits",
            (_, "workspace-write" | "danger-full-access", _) => "ask",
            _ => return None,
        });
    }
    Some(match (from, mode?) {
        ("claude" | "dario", "bypassPermissions")
        | ("antigravity", "turbo")
        | ("goose", "auto") => "never",
        ("claude" | "dario", "acceptEdits" | "auto") | ("antigravity", "accept-edits" | "auto") => {
            "accept-edits"
        }
        ("claude" | "antigravity" | "dario", "default" | "plan")
        | ("goose", "approve" | "smart_approve") => "ask",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_may_do_no_more_than_the_agent_before_it() {
        let controls = |values: &[(&str, &str)]| -> Vec<ConfigOption> {
            let option = |(id, value): &(&str, &str)| {
                serde_json::from_value(serde_json::json!({"id": id, "name": id, "category": "mode",
                    "currentValue": value, "choices": [{"value": value, "name": value}]}))
                .unwrap()
            };
            values.iter().map(option).collect()
        };
        for (sandbox, approval, expected) in [
            ("danger-full-access", "never", Some("never")),
            ("danger-full-access", "on-request", Some("ask")),
            ("workspace-write", "never", Some("accept-edits")),
            ("workspace-write", "on-request", Some("ask")),
            ("read-only", "never", Some("ask")),
        ] {
            let source = controls(&[("sandbox", sandbox), ("approvalPolicy", approval)]);
            assert_eq!(
                inherited_value("codex", &source, "pi", ACCESS_OPTION),
                expected
            );
        }
        for (from, mode, expected) in [
            (
                "claude-0123456789abcdef",
                "bypassPermissions",
                Some("never"),
            ),
            ("claude", "acceptEdits", Some("accept-edits")),
            ("claude", "plan", Some("ask")),
            ("dario", "default", Some("ask")),
            ("dario", "bypassPermissions", Some("never")),
            ("antigravity", "turbo", Some("never")),
            ("antigravity", "default", Some("ask")),
            ("goose", "auto", Some("never")),
            ("devin", "anything", None),
        ] {
            let source = controls(&[("mode", mode)]);
            assert_eq!(
                inherited_value(from, &source, "pi", ACCESS_OPTION),
                expected
            );
            assert_eq!(inherited_value(from, &source, "pi", "mode"), None);
        }
        for (access, expected) in [("ask", Some("default")), ("never", None)] {
            let source = controls(&[(ACCESS_OPTION, access)]);
            assert_eq!(inherited_value("pi", &source, "claude", "mode"), expected);
            assert_eq!(inherited_value("pi", &source, "codex", "sandbox"), None);
        }
    }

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
            let goose = match expected {
                Some("turbo") => Some("auto"),
                Some("plan") => None,
                _ => Some("approve"),
            };
            assert_eq!(value("goose", "mode"), goose);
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
        for (mode, profile_id, expected) in [
            ("default", "", Some("approve")),
            ("default", ":workspace", Some("approve")),
            ("default", ":danger-full-access", Some("approve")),
            ("default", ":read-only", None),
            ("plan", ":workspace", None),
            ("default", "custom", None),
        ] {
            let source = controls(&[
                ("mode", mode),
                ("permissions", profile_id),
                ("approvalPolicy", ""),
            ]);
            assert_eq!(inherited_value(profile, &source, "goose", "mode"), expected);
            assert_eq!(inherited_value(profile, &source, "goose", "other"), None);
            let dario = match (mode, profile_id) {
                ("plan", _) | (_, ":read-only") => Some("plan"),
                (_, "custom") => None,
                _ => Some("default"),
            };
            assert_eq!(inherited_value(profile, &source, "dario", "mode"), dario);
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
