use super::*;

#[test]
fn missing_live_access_cannot_be_supplied_by_the_catalogue() {
    let mut catalog = Catalog {
        permissions: vec![json!({"id":":read-only"})],
        default_permissions: Some(":read-only".into()),
        default_sandbox: Some("read-only".into()),
        default_approval: Some("never".into()),
        ..Default::default()
    };
    for id in ["permissions", "sandbox"] {
        let selected = BTreeMap::new();
        let draft = catalog.options(&selected);
        let live = catalog.live_options(&selected);
        for key in [id, "approvalPolicy"] {
            let before = draft.iter().find(|o| o.id == key).unwrap();
            let now = live.iter().find(|o| o.id == key).unwrap();
            assert!(!before.current_value.is_empty());
            assert!(now.current_value.is_empty());
            assert_eq!(now.choices.len(), before.choices.len());
        }
        catalog.permissions.clear();
    }
}

#[test]
fn live_sandbox_or_profile_takes_precedence_over_cached_defaults() {
    let mut catalog = Catalog {
        permissions: vec![
            json!({"id":":workspace"}),
            json!({"id":":danger-full-access"}),
        ],
        default_permissions: Some(":danger-full-access".into()),
        default_sandbox: Some("danger-full-access".into()),
        ..Default::default()
    };
    let current = |c: &Catalog, key: &str, value: &str, output: &str| {
        c.live_options(&BTreeMap::from([(key.into(), value.into())]))
            .into_iter()
            .find(|o| o.id == output)
            .unwrap()
            .current_value
    };
    assert_eq!(
        current(&catalog, "sandbox", "workspace-write", "permissions"),
        ":workspace"
    );
    catalog.permissions.clear();
    assert_eq!(
        current(&catalog, "permissions", ":read-only", "sandbox"),
        "read-only"
    );
    assert_eq!(current(&catalog, "permissions", "custom", "sandbox"), "");
}

#[test]
fn manual_ids_cannot_override_native_models_or_claim_speed_tiers() {
    let mut catalog = Catalog {
        models: vec![json!({"id":"native","displayName":"Native"})],
        ..Default::default()
    };
    catalog.add_manual(&[
        "native".into(),
        "other:model".into(),
        "other:model".into(),
        "bad model".into(),
    ]);
    assert_eq!(catalog.models.len(), 2);
    assert_eq!(catalog.models[0]["displayName"], "Native");
    assert!(catalog.speeds(Some(&catalog.models[1])).is_empty());
    assert!(
        catalog
            .validate("model", "other:model", &BTreeMap::new())
            .is_ok()
    );
}

#[test]
fn service_tier_ids_remain_native_and_belong_to_the_effective_model() {
    let catalog = Catalog {
        models: vec![
            json!({"model":"standard-model", "isDefault":true,
                    "serviceTiers":[{"id":"priority","name":"Fast"}]}),
            json!({"model":"fast-model", "serviceTiers":[
                    {"id":"ultrafast","name":"Ultra fast","description":"Native tier"}]}),
        ],
        ..Default::default()
    };
    assert!(
        catalog
            .validate("serviceTier", "ultrafast", &BTreeMap::new())
            .is_err()
    );
    let selected = BTreeMap::from([
        ("model".into(), "fast-model".into()),
        ("serviceTier".into(), "ultrafast".into()),
    ]);
    let options = catalog.options(&selected);
    let speed = options
        .iter()
        .find(|option| option.id == "serviceTier")
        .unwrap();
    assert_eq!(speed.current_value, "ultrafast");
    assert_eq!(
        speed
            .choices
            .iter()
            .map(|choice| choice.value.as_str())
            .collect::<Vec<_>>(),
        ["default", "ultrafast"]
    );
    assert_eq!(speed.choices[1].name, "Ultra fast");
    assert_eq!(speed.choices[1].description.as_deref(), Some("Native tier"));
    let (thread, turn) = catalog
        .start_params(Path::new("scratch"), &selected)
        .unwrap();
    assert_eq!(thread["serviceTier"], "ultrafast");
    assert!(thread.get("collaborationMode").is_none());
    assert!(turn.get("collaborationMode").is_none());
}

#[test]
fn an_empty_current_tier_catalog_does_not_reintroduce_deprecated_tiers() {
    let mut catalog = Catalog {
        models: vec![json!({"model":"model", "isDefault":true, "serviceTiers":[],
                "additionalSpeedTiers":["ultrafast"]})],
        ..Default::default()
    };
    assert!(
        catalog
            .options(&BTreeMap::new())
            .iter()
            .all(|option| option.id != "serviceTier")
    );
    catalog.models[0]
        .as_object_mut()
        .unwrap()
        .remove("serviceTiers");
    assert!(
        catalog
            .validate("serviceTier", "ultrafast", &BTreeMap::new())
            .is_ok()
    );
    catalog.speed_disabled = true;
    assert!(
        catalog
            .options(&BTreeMap::new())
            .iter()
            .all(|option| option.id != "serviceTier")
    );
}
