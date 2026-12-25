use super::*;
#[test]
fn numeric_stable_versions_and_profile_local_models() {
    assert!(version("0.100.0") > version("0.99.1"));
    for value in ["1.2.3-alpha", "../1.2.3", "01.02.3", "4.2", "1.0.0-extra"] {
        assert!(version(value).is_none());
    }
    assert_eq!(models(" a, a,custom/model-1 ").unwrap(), "a,custom/model-1");
    assert!(models("a, --flag").is_err());
}
#[test]
fn only_follow_upgrades_and_changed_catalogs_trigger_refresh() {
    let mut v = Snapshot {
        current: Some("old".into()),
        version: Some("1.0.0".into()),
        automatic: Some("new".into()),
        installed: vec![Installation {
            path: "new".into(),
            version: Some("1.1.0".into()),
            managed: true,
        }],
        ..Default::default()
    };
    assert_eq!(auto_change(&v, &v), None);
    v.follow = true;
    assert_eq!(auto_change(&v, &v), Some(Change::Follow));
    v.follow = false;
    let previous = v.clone();
    v.fingerprint = "changed".into();
    assert_eq!(auto_change(&v, &previous), Some(Change::Refresh));
    v.configured = Some("other".into());
    assert_eq!(auto_change(&v, &previous), None);
}
#[test]
fn catalog_diagnostics_never_rewrite_config() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let source = "model_catalog_json = 'models.json'\n";
    std::fs::write(&config, source).unwrap();
    let file = catalog_path(dir.path(), &AgentSettings::default())
        .unwrap()
        .unwrap();
    assert_eq!(catalog_issue(&file, None).as_deref(), Some("missing"));
    std::fs::write(&file, "bad").unwrap();
    assert_eq!(catalog_issue(&file, None).as_deref(), Some("invalid"));
    std::fs::write(&file, r#"{"models":[{"slug":"test"}]}"#).unwrap();
    assert_eq!(catalog_issue(&file, None), None);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), source);
}
