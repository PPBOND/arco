use super::*;
use arco_proto::ConfigChoice;
fn option(id: &str, category: ConfigCategory, current: &str, choices: &[&str]) -> ConfigOption {
    ConfigOption {
        id: id.into(),
        name: id.into(),
        description: None,
        category,
        current_value: current.into(),
        choices: choices
            .iter()
            .map(|value| ConfigChoice {
                value: (*value).into(),
                name: (*value).into(),
                description: None,
                group: None,
                danger: *value == "bypass",
            })
            .collect(),
    }
}
#[test]
fn child_access_overrides_memory_but_cannot_grant_a_new_bypass() {
    let prefs = json!({"agentOptions":{"codex":{"dangerByProject":{"repo":{"mode":"bypass"}}}}});
    for (parent, cwd, expected) in [
        ("read-only", "repo", "read-only"),
        ("write", "repo", "write"),
        ("bypass", "repo", "bypass"),
        ("bypass", "other", "write"),
        ("unsupported", "repo", "write"),
    ] {
        let mut draft = Draft::default();
        draft.begin("codex", cwd, None, false);
        draft.parent_access.insert("mode".into(), parent.into());
        let mut options = [option(
            "mode",
            ConfigCategory::Mode,
            "write",
            &["read-only", "write", "bypass"],
        )];
        draft.accept(&prefs, "codex", cwd, &mut options, false);
        assert_eq!(options[0].current_value, expected);
        draft.change(&options[0], "read-only", &options);
        draft.accept(&prefs, "codex", cwd, &mut options, false);
        assert_eq!(draft.submitted(&options)["mode"], "read-only");
        draft.begin("claude", cwd, None, false);
        assert!(draft.parent_access.is_empty());
    }
}

#[test]
fn bypass_memory_stays_in_its_original_project_and_safe_choice_clears_it() {
    let mode = option("mode", ConfigCategory::Mode, "safe", &["safe", "bypass"]);
    let mut prefs = json!({});
    prefs["agentOptions"] = remember(
        &prefs,
        "agent",
        r"C:\Work\",
        &mode,
        "bypass",
        Some("safe"),
        "",
    );
    assert_eq!(
        saved(&prefs, "agent", r"\\?\c:\work", std::slice::from_ref(&mode))["mode"],
        "bypass"
    );
    assert!(saved(&prefs, "agent", r"C:\Other", std::slice::from_ref(&mode)).is_empty());
    prefs["agentOptions"] = remember(&prefs, "agent", r"C:\Work", &mode, "safe", Some("safe"), "");
    assert!(saved(&prefs, "agent", r"C:\Work", &[mode]).is_empty());
}
#[test]
fn project_memory_respects_posix_case_and_literal_backslashes() {
    let mode = option("mode", ConfigCategory::Mode, "safe", &["safe", "bypass"]);
    let mut prefs =
        json!({"agentOptions":{"agent":{"dangerByProject":{"/work/alpha":{"mode":"bypass"}}}}});
    let read = |prefs: &Value, cwd: &str| saved(prefs, "agent", cwd, std::slice::from_ref(&mode));
    assert!(read(&prefs, "/work/alpha").is_empty());
    prefs["agentOptions"] = remember(
        &prefs,
        "agent",
        "/work/Alpha/",
        &mode,
        "bypass",
        Some("safe"),
        "",
    );
    assert_eq!(read(&prefs, "/work/Alpha")["mode"], "bypass");
    assert!(read(&prefs, "/work/alpha").is_empty());
    assert!(read(&prefs, "/work/Alpha\\").is_empty());
    prefs["agentOptions"] = remember(
        &prefs,
        "agent",
        "/work/alpha",
        &mode,
        "safe",
        Some("safe"),
        "",
    );
    assert_eq!(read(&prefs, "/work/Alpha")["mode"], "bypass");
    assert_eq!(project_key("/").as_deref(), Some("posix:/"));
}

#[test]
fn initial_option_failure_is_retryable_and_requires_explicit_native_defaults() {
    let mut options = vec![option(
        "mode",
        ConfigCategory::Mode,
        "bypass",
        &["safe", "bypass"],
    )];
    let mut draft = Draft::default();
    draft.begin("agent", "C:/missing", None, false);
    draft.selected.insert("mode".into(), "bypass".into());
    draft.failed_with(&mut options, "Directory does not exist".into());
    assert_eq!(draft.failure(), Some("Directory does not exist"));
    assert!(!draft.unavailable());
    assert!(!draft.fetching());
    assert!(draft.loading());
    assert!(draft.submitted(&options).is_empty());
    draft.use_default();
    assert!(!draft.loading());
    assert!(draft.failure().is_none());
    assert!(draft.submitted(&options).is_empty());
    assert!(draft.selected.is_empty());
}
#[test]
fn retry_clears_a_load_failure_but_still_confirms_a_remembered_model() {
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.failed_with(&mut [], "Request timed out".into());
    draft.prepare();
    assert!(draft.fetching());
    assert!(draft.failure().is_none());
    let prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
    let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
    assert!(matches!(
        draft.accept(&prefs, "agent", "", &mut options, false),
        Accepted::LoadModel
    ));
    assert!(draft.loading_model());
    assert!(draft.loading());
    assert!(draft.submitted(&options).is_empty());
    options[0].current_value = "b".into();
    assert!(matches!(
        draft.accept(&prefs, "agent", "", &mut options, false),
        Accepted::Ready
    ));
    assert!(!draft.loading());
    assert_eq!(draft.submitted(&options)["model"], "b");
}

#[test]
fn refreshing_options_keeps_explicit_permissions_and_model_out_of_native_defaults() {
    let mut options = [
        option("model", ConfigCategory::Model, "a", &["a", "b"]),
        option("mode", ConfigCategory::Mode, "bypass", &["safe", "bypass"]),
    ];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    let prefs = json!({});
    draft.accept(&prefs, "agent", "", &mut options, false);
    draft.change(&options[1], "safe", &options);
    options[1].current_value = "safe".into();
    let mut expected = BTreeMap::<String, String>::new();
    for model in ["a", "b"] {
        if model == "b" {
            draft.change(&options[0], model, &options);
            options[0].current_value = model.into();
            draft.accept(&prefs, "agent", "", &mut options, false);
            expected.insert("model".into(), model.into());
        }
        draft.prepare();
        assert_eq!(draft.model_request(&options), expected);
        options[1].current_value = "bypass".into();
        assert!(matches!(
            draft.accept(&prefs, "agent", "", &mut options, false),
            Accepted::Ready
        ));
        let mut sent = draft.submitted(&options);
        assert_eq!(sent.remove("mode").as_deref(), Some("safe"));
        assert_eq!(sent, expected);
    }
}

#[test]
fn a_failed_refresh_keeps_the_visible_access_choice_after_accepting_defaults() {
    let mut options = [option(
        "mode",
        ConfigCategory::Mode,
        "bypass",
        &["safe", "bypass"],
    )];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.accept(&json!({}), "agent", "", &mut options, false);
    draft.change(&options[0], "safe", &options);
    options[0].current_value = "safe".into();
    draft.prepare();
    draft.failed_with(&mut options, "timed out".into());
    assert!(draft.loading());
    draft.use_default();
    assert_eq!(draft.submitted(&options)["mode"], "safe");
}

#[test]
fn a_child_using_the_native_model_restores_its_own_effort() {
    let prefs = json!({"agentOptions":{"agent":{"model":"b",
        "byModel":{"a":{"effort":"low"},"b":{"effort":"high"}}}}});
    let mut options = [
        option("model", ConfigCategory::Model, "a", &["a", "b"]),
        option(
            "effort",
            ConfigCategory::ThoughtLevel,
            "medium",
            &["low", "medium", "high"],
        ),
    ];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.child_model = Some("a".into());
    assert!(matches!(
        draft.accept(&prefs, "agent", "", &mut options, false),
        Accepted::Ready
    ));
    assert_eq!(options[1].current_value, "low");
    assert_eq!(draft.submitted(&options)["effort"], "low");
}

#[test]
fn a_model_change_restores_only_that_models_valid_thinking_choice() {
    let prefs = json!({"agentOptions":{"agent":{"model":"b","byModel":{"b":{"thought":"high"}}}}});
    let mut options = vec![
        option("model", ConfigCategory::Model, "a", &["a", "b"]),
        option("thought", ConfigCategory::ThoughtLevel, "low", &["low"]),
    ];
    let mut draft = Draft::default();
    draft.begin("agent", r"C:\Work", None, false);
    assert!(matches!(
        draft.accept(&prefs, "agent", r"C:\Work", &mut options, false),
        Accepted::LoadModel
    ));
    assert_eq!(
        draft.model_request(&options),
        BTreeMap::from([("model".into(), "b".into())])
    );
    options[0].current_value = "b".into();
    options[1] = option(
        "thought",
        ConfigCategory::ThoughtLevel,
        "medium",
        &["medium", "high"],
    );
    assert!(matches!(
        draft.accept(&prefs, "agent", r"C:\Work", &mut options, false),
        Accepted::Ready
    ));
    assert_eq!(
        draft.submitted(&options),
        BTreeMap::from([
            ("model".into(), "b".into()),
            ("thought".into(), "high".into())
        ])
    );
}

#[test]
fn cached_model_reuses_equal_choices_and_restores_changed_controls() {
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    let saved = arco_proto::rpc::AgentOptionsResult {
        options: vec![
            option("model", ConfigCategory::Model, "b", &["a", "b"]),
            option(
                "effort",
                ConfigCategory::ThoughtLevel,
                "high",
                &["low", "high"],
            ),
        ],
        commands: vec![],
        needs_session: false,
    };
    let mut shown = saved.options.clone();
    draft.cache_model(&saved);
    draft.change(&shown[0], "a", &shown);
    assert!(draft.cached_model(&mut shown).is_none());
    assert_eq!(shown, saved.options);
    draft.change(&shown[0], "b", &shown);
    let choices = shown[0].choices.as_ptr();
    shown[1].current_value = "low".into();
    let mut restored = draft.cached_model(&mut shown).unwrap().options;
    assert_eq!(restored, saved.options);
    assert_eq!(restored[0].choices.as_ptr(), choices);
    restored[0].choices[0].danger = true;
    restored.pop();
    assert_eq!(
        draft.cached_model(&mut restored).unwrap().options,
        saved.options
    );
}

#[test]
fn a_confirmed_models_speed_default_does_not_swallow_an_explicit_standard_choice() {
    let mut options = vec![
        option("model", ConfigCategory::Model, "a", &["a", "b"]),
        option(
            "serviceTier",
            ConfigCategory::Other,
            "default",
            &["default", "priority"],
        ),
    ];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.accept(&json!({}), "agent", "", &mut options, false);
    draft.change(&options[0], "b", &options);
    options[0].current_value = "b".into();
    options[1].current_value = "priority".into();
    draft.accept(&json!({}), "agent", "", &mut options, false);
    assert_eq!(draft.default_value("serviceTier"), Some("priority"));
    assert!(!draft.submitted(&options).contains_key("serviceTier"));
    draft.change(&options[1], "default", &options);
    options[1].current_value = "default".into();
    assert_eq!(draft.submitted(&options)["serviceTier"], "default");
    assert_eq!(options.len(), 2);
}
#[test]
fn an_untouched_or_rejected_model_never_adds_native_overrides() {
    let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.accept(&json!({}), "agent", "", &mut options, false);
    assert!(draft.submitted(&options).is_empty());
    draft.change(&options[0], "b", &options);
    assert!(matches!(
        draft.accept(&json!({}), "agent", "", &mut options, false),
        Accepted::ModelUnavailable
    ));
    assert!(draft.submitted(&options).is_empty());
}
#[test]
fn a_missing_saved_model_requires_an_explicit_native_default_choice() {
    let mut options = vec![option("model", ConfigCategory::Model, "a", &["a"])];
    let prefs = json!({"agentOptions":{"agent":{"model":"gone"}}});
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    assert!(matches!(
        draft.accept(&prefs, "agent", "", &mut options, false),
        Accepted::ModelUnavailable
    ));
    assert!(draft.loading());
    draft.use_default();
    assert!(!draft.loading());
    assert!(draft.submitted(&options).is_empty());
}
#[test]
fn unconfirmed_remembered_models_stay_blocked_until_the_default_is_accepted() {
    let prefs = json!({"agentOptions":{"agent":{"model":"b"}}});
    for response in 0..4 {
        let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
        let mut draft = Draft::default();
        draft.begin("agent", "", None, false);
        assert!(matches!(
            draft.accept(&prefs, "agent", "", &mut options, false),
            Accepted::LoadModel
        ));
        match response {
            0 => draft.failed(&mut options),
            1 => {
                options.clear();
                assert!(matches!(
                    draft.accept(&prefs, "agent", "", &mut options, false),
                    Accepted::ModelUnavailable
                ));
            }
            2 => {
                options[0].current_value = "b".into();
                assert!(matches!(
                    draft.accept(&prefs, "agent", "", &mut options, true),
                    Accepted::ModelUnavailable
                ));
            }
            _ => {
                // The adapter echoed the request, but the refreshed catalogue no longer offers it.
                options[0] = option("model", ConfigCategory::Model, "b", &["a"]);
                assert!(matches!(
                    draft.accept(&prefs, "agent", "", &mut options, false),
                    Accepted::ModelUnavailable
                ));
                assert_eq!(options[0].current_value, "a");
            }
        }
        assert!(draft.unavailable());
        assert!(draft.loading());
        draft.use_default();
        assert!(draft.submitted(&options).is_empty());
    }
}
#[test]
fn an_unprepared_explicit_model_never_silently_falls_back() {
    let mut options = vec![option("model", ConfigCategory::Model, "a", &["a", "b"])];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.accept(&json!({}), "agent", "", &mut options, false);
    draft.change(&options[0], "b", &options);
    options[0].current_value = "b".into();
    assert!(matches!(
        draft.accept(&json!({}), "agent", "", &mut options, true),
        Accepted::ModelUnavailable
    ));
    assert!(draft.loading());
    assert!(draft.unavailable());
    assert!(draft.submitted(&options).is_empty());
}
#[test]
fn a_confirmed_model_uses_its_own_thinking_memory() {
    let prefs = json!({"agentOptions":{"agent":{"model":"b","byModel":{"b":{"thought":"high"},"c":{"thought":"low"}}}}});
    let mut options = vec![
        option("model", ConfigCategory::Model, "b", &["b", "c"]),
        option(
            "thought",
            ConfigCategory::ThoughtLevel,
            "medium",
            &["medium", "high", "low"],
        ),
    ];
    let mut draft = Draft::default();
    draft.begin("agent", "", None, false);
    draft.accept(&prefs, "agent", "", &mut options, false);
    draft.change(&options[0], "c", &options);
    options[0].current_value = "c".into();
    options[1].current_value = "medium".into();
    draft.accept(&prefs, "agent", "", &mut options, false);
    assert_eq!(draft.selected["thought"], "low");
}
#[test]
fn changing_memory_scope_or_agent_version_discards_old_overrides() {
    let mode = option("mode", ConfigCategory::Mode, "safe", &["safe", "bypass"]);
    let mut prefs =
        json!({"bypassMemoryScope":"global","agentOptions":{"agent":{"danger":{"mode":"bypass"}}}});
    let mut draft = Draft::default();
    let mut options = vec![mode.clone()];
    draft.begin("agent", r"C:\Work", Some("1"), true);
    draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
    assert_eq!(draft.selected["mode"], "bypass");
    prefs["bypassMemoryScope"] = json!("project");
    assert!(draft.begin("agent", r"C:\Work", Some("1"), false));
    options = vec![mode.clone()];
    draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
    assert!(draft.submitted(&options).is_empty());
    prefs["bypassMemoryScope"] = json!("global");
    draft.begin("agent", r"C:\Work", Some("1"), true);
    options = vec![mode];
    draft.accept(&prefs, "agent", r"C:\Work", &mut options, false);
    assert_eq!(draft.selected["mode"], "bypass");
    assert!(draft.begin("agent", r"C:\Work", Some("2"), true));
    assert!(draft.selected.is_empty());
    assert!(draft.loading());
}

#[test]
fn only_the_option_that_arco_adds_is_translated() {
    let choices = ["disabled", "enabled"];
    let mut options = vec![
        option(
            "arcoChildSessions",
            ConfigCategory::Other,
            "enabled",
            &choices,
        ),
        option("features", ConfigCategory::Other, "enabled", &choices),
    ];
    let own = options[1].clone();
    localize(&mut options);
    let grant = &options[0];
    assert_eq!(grant.name, crate::assets::t("option.childSessions"));
    assert_eq!(grant.current_value, "enabled");
    let names: Vec<_> = grant.choices.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            crate::assets::t("option.childSessionsOff"),
            crate::assets::t("option.childSessionsOn")
        ]
    );
    assert!(grant.choices[0].description.is_none());
    assert!(grant.choices[1].description.is_some());
    assert_eq!(options[1], own);
}

#[test]
fn child_grant_is_only_submitted_for_the_draft_that_selected_it() {
    let grant = option(
        "arcoChildSessions",
        ConfigCategory::Other,
        "disabled",
        &["disabled", "enabled"],
    );
    let remembered = remember(
        &json!({}),
        "codex",
        "project-a",
        &grant,
        "enabled",
        Some("disabled"),
        "",
    );
    assert!(remembered["codex"]["options"]["arcoChildSessions"].is_null());
    let stale = json!({"agentOptions":{"codex":{"options":{"arcoChildSessions":"enabled"}}}});
    for (project, explicit) in [("project-a", true), ("project-b", false)] {
        let mut draft = Draft::default();
        draft.begin("codex", project, None, false);
        let mut options = vec![grant.clone()];
        draft.accept(&stale, "codex", project, &mut options, false);
        if explicit {
            draft.change(&options[0], "enabled", &options);
            draft.accept(&stale, "codex", project, &mut options, false);
        }
        assert_eq!(
            draft.submitted(&options).contains_key("arcoChildSessions"),
            explicit
        );
    }
}
