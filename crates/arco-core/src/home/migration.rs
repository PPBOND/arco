use super::*;

// Only the default root adopts the former app's display choices. Never copy
// credentials, executable overrides, remote access or a previous pairing.
pub(super) fn import_preferences(home: &Path, root: &Path) -> Result<()> {
    if root.join("state.json").exists() || root.join("config.json").exists() {
        return Ok(());
    }
    let Some(dir) = [".verre", ".vetro"]
        .into_iter()
        .map(|name| home.join(name))
        .find(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
    else {
        return Ok(());
    };
    let legacy = |name: &str| {
        let path = dir.join(name);
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return None;
        }
        read::<serde_json::Value>(&path).ok().flatten()
    };
    if let Some(mut value) = legacy("state.json").filter(|v| v.is_object()) {
        let mut state = State {
            prefs: serde_json::from_value(value["prefs"].take()).unwrap_or_default(),
            threads: serde_json::from_value(value["threads"].take()).unwrap_or_default(),
            projects: serde_json::from_value(value["projects"].take()).unwrap_or_default(),
            ..Default::default()
        };
        for prefs in state
            .prefs
            .values_mut()
            .filter_map(serde_json::Value::as_object_mut)
        {
            prefs.retain(|k, _| {
                !matches!(
                    k.as_str(),
                    "bypassMemoryScope"
                        | "optionMemory"
                        | "permissions"
                        | "approvalPolicy"
                        | "sandbox"
                        | "access"
                        | "token"
                        | "session"
                )
            });
        }
        write(&root.join("state.json"), &state)?;
    }
    if let Some(mut value) = legacy("config.json")
        && let Some(map) = value.as_object_mut()
    {
        map.retain(|k, _| {
            matches!(
                k.as_str(),
                "idleReleaseMinutes" | "closeToTray" | "notifications" | "notificationsEnabled"
            )
        });
        if serde_json::from_value::<Settings>(value.clone()).is_ok() {
            write(&root.join("config.json"), &value)?
        }
    }
    Ok(())
}

pub(super) fn normalize(prefs: &mut BTreeMap<String, serde_json::Value>) -> bool {
    let mut changed = false;
    for prefs in prefs.values_mut() {
        let mut normalize = |v: &mut serde_json::Value| {
            if matches!(v.as_str(), Some("verre" | "vetro")) {
                *v = "arco".into();
                changed = true
            }
        };
        if let Some(scope) = prefs.get_mut("sidebarScope") {
            normalize(scope)
        }
        if let Some(sources) = prefs
            .pointer_mut("/filters/sources")
            .and_then(|v| v.as_array_mut())
        {
            sources.iter_mut().for_each(normalize)
        }
    }
    changed
}

#[test]
fn legacy_display_settings_are_adopted_once_without_authority() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join(".verre");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("state.json"),r#"{"localToken":"former","savedRelay":"old","prefs":{"local":{"filters":{"sources":["vetro"]},"sidebarScope":"verre"}}}"#).unwrap();
    fs::write(
        old.join("config.json"),
        r#"{"closeToTray":true,"remoteResume":true}"#,
    )
    .unwrap();
    let h = Home::open_default(dir.path().to_owned()).unwrap();
    assert_eq!(h.prefs("local")["sidebarScope"], "arco");
    assert_eq!(h.prefs("local")["filters"]["sources"][0], "arco");
    assert!(h.settings().close_to_tray && !h.settings().remote_resume);
    assert!(h.read_state(|s| s.local_token != "former"
        && !s.local_token.is_empty()
        && s.saved_relay.is_none()));
    drop(h);
    fs::write(old.join("config.json"), "{}").unwrap();
    assert!(
        Home::open_default(dir.path().to_owned())
            .unwrap()
            .settings()
            .close_to_tray
    );
}

#[cfg(test)]
#[test]
fn distinct_data_roots_do_not_share_preferences_or_session_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let other = temp.path().join(".other");
    fs::create_dir_all(&other).unwrap();
    let settings = r#"{"prefs":{"device":{"language":"ja"}},"localToken":"other-token"}"#;
    fs::write(other.join("state.json"), settings).unwrap();
    let root = temp.path().join(".arco");
    let home = Home::open(root.clone(), temp.path().into()).unwrap();
    assert!(home.prefs("device")["language"].is_null());
    let state: serde_json::Value = read(&root.join("state.json")).unwrap().unwrap();
    assert_ne!(state["localToken"], "other-token");
    assert_eq!(
        fs::read_to_string(other.join("state.json")).unwrap(),
        settings
    );
}

#[cfg(test)]
#[test]
fn review_notes_reopen_from_the_data_directory() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(".arco");
    let note = ReviewNote {
        id: "01".repeat(16),
        snapshot: "snapshot".into(),
        side: arco_proto::rpc::ReviewSide::New,
        path: "new path.md".into(),
        start_line: 4,
        end_line: 7,
        text: "Verify this change".into(),
    };
    {
        let home = Home::open(path.clone(), temp.path().to_owned()).unwrap();
        assert_eq!(home.save_review_note("file", note.clone()).unwrap(), note);
        assert_eq!(home.save_review_note("file", note.clone()).unwrap(), note);
    }
    let home = Home::open(path, temp.path().to_owned()).unwrap();
    assert_eq!(home.review_notes("file").unwrap(), vec![note]);
    assert!(home.review_notes("other").unwrap().is_empty());
}
