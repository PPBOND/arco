use super::launch::{args, environment};
use super::usage::*;
use super::*;

#[test]
fn quota_percentages_match_used_and_remaining_preferences_at_the_boundaries() {
    assert_eq!(limit_percent(19.6, true), 20);
    assert_eq!(limit_percent(19.6, false), 80);
    assert_eq!(limit_percent(100.5, true), 100);
    assert_eq!(limit_percent(100.5, false), 0);
    assert_eq!(limit_percent(-1., true), 0);
    assert_eq!(limit_percent(-1., false), 100);
}
#[test]
fn quota_wakes_only_when_a_displayed_label_changes() {
    assert_eq!(next_limit_change(None, [0, -1].into_iter()), None);
    assert_eq!(
        next_limit_change(Some(55_000), [40_000].into_iter()),
        Some(5_000)
    );
    assert_eq!(next_limit_change(None, [90_000].into_iter()), Some(1));
    assert_eq!(next_limit_change(None, [12_345].into_iter()), Some(12_345));
    for ms in [
        1,
        90_000,
        3_570_000,
        5_370_000,
        84_570_000,
        127_770_000,
        900_000_000,
    ] {
        let (key, n, lo, hi) = limit_bucket(ms);
        let label = |t| {
            let (k, v, ..) = limit_bucket(t);
            (k, v)
        };
        assert!(lo <= ms && ms < hi);
        assert_eq!(label(lo), (key, n));
        assert_eq!(label(hi - 1), (key, n));
        if lo > 1 {
            assert_ne!(label(lo - 1), (key, n));
        }
        assert_ne!(label(hi), (key, n));
    }
}

#[test]
fn quota_windows_use_original_rounding_and_reset_labels() {
    assert_eq!(limit_span(1), assets::t("time.minutes").replace("{n}", "1"));
    assert_eq!(
        limit_span(3_600_000),
        assets::t("time.hours").replace("{n}", "1")
    );
    assert_eq!(
        limit_span(86_400_000),
        assets::t("time.days").replace("{n}", "1")
    );
    assert!(limit_reset(None, 10).is_empty());
    assert_eq!(limit_reset(Some(10), 10), assets::t("usage.reset"));
    assert_eq!(
        limit_reset(Some(60_010), 10),
        assets::t("usage.resetsIn").replace("{time}", &limit_span(60_000))
    );
}
#[test]
fn launch_arguments_preserve_whitespace_and_environment_values() {
    assert_eq!(
        args(" acp\n\n --model=my model \n").unwrap(),
        [" acp", " --model=my model "]
    );
    assert_eq!(
        environment("A=one=two\n\nB= value ").unwrap(),
        BTreeMap::from([
            ("A".into(), "one=two".into()),
            ("B".into(), " value ".into())
        ])
    );
}
#[test]
fn malformed_launch_input_reports_the_line_instead_of_dropping_it() {
    for text in [
        "A=ok\nignored",
        "A=ok\n B =value",
        "A=ok\n=value",
        "A=ok\nB=bad\0value",
    ] {
        let error = environment(text).err().unwrap();
        assert_eq!(error.line, 2);
        assert!(!error.duplicate);
    }
    let duplicate = environment("A=one\nA=two").err().unwrap();
    assert_eq!(duplicate.line, 2);
    assert!(duplicate.duplicate);
    assert_eq!(args("acp\nbad\0arg").err().unwrap().line, 2);
}
#[test]
fn the_first_override_keeps_an_agent_enabled_unless_explicitly_disabled() {
    use crate::backend::{Backend, Command};
    use arco_proto::rpc::AgentSettings;

    for (patch, enabled) in [
        (json!({"name":"Work"}), true),
        (json!({"binaryPath":"C:/agent.exe"}), true),
        (json!({"enabled":false}), false),
    ] {
        let mut app = Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.settings = json!({"agents":{}});
        app.save_agent_config("codex", patch);
        let Ok(Command::Rpc(_, "settings.update", params)) = commands.try_recv() else {
            panic!("No settings patch was sent");
        };
        let wire = &params["patch"]["agents"]["codex"];
        let config: AgentSettings = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(config.enabled, enabled);
        assert_eq!(&app.product.settings["agents"]["codex"], wire);
    }
}

#[test]
fn changing_an_agent_retains_other_overrides_and_its_unedited_fields() {
    let mut app = Conversation::default();
    app.product.settings = json!({"agents":{"one":{"enabled":true,"extraArgs":["acp"],"env":{"KEEP":"value"}},"two":{"enabled":false}}});
    app.save_agent_config("one", json!({"enabled":false}));
    app.save_agent_config("one", json!({"binaryPath":"C:/agent.exe"}));
    app.save_agent_config("two", json!({"name":"Paused"}));
    assert_eq!(app.product.settings["agents"]["one"]["enabled"], false);
    assert_eq!(
        app.product.settings["agents"]["one"]["extraArgs"],
        json!(["acp"])
    );
    assert_eq!(
        app.product.settings["agents"]["one"]["env"]["KEEP"],
        "value"
    );
    assert_eq!(app.product.settings["agents"]["two"]["enabled"], false);
}
#[test]
fn deleting_environment_lines_sends_merge_patch_tombstones_without_storing_them_locally() {
    use crate::backend::{Backend, Command};
    let mut app = Conversation::default();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.settings = json!({"agents":{"one":{"enabled":true,"env":{"KEEP":"old","REMOVE":"old"}},"two":{"enabled":false}}});
    app.save_agent_config("one", json!({"env":{"KEEP":"new","ADDED":""}}));
    let Some(Command::Rpc(_, "settings.update", params)) = commands.try_recv().ok() else {
        panic!("No settings patch was sent");
    };
    assert_eq!(
        params["patch"]["agents"]["one"]["env"],
        json!({"KEEP":"new","ADDED":"","REMOVE":null})
    );
    assert_eq!(
        app.product.settings["agents"]["one"]["env"],
        json!({"KEEP":"new","ADDED":""})
    );
    app.save_agent_config("one", json!({"env":{}}));
    let Some(Command::Rpc(_, "settings.update", params)) = commands.try_recv().ok() else {
        panic!("No empty environment patch was sent");
    };
    assert_eq!(
        params["patch"]["agents"]["one"]["env"],
        json!({"KEEP":null,"ADDED":null})
    );
    assert_eq!(app.product.settings["agents"]["one"]["env"], json!({}));
    assert_eq!(app.product.settings["agents"]["two"]["enabled"], false);
}
