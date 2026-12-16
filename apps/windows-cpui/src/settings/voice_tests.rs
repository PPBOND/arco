use super::*;
#[test]
fn voice_endpoints_reject_credentials_and_optional_values_are_trimmed() {
    for text in [
        "http://127.0.0.1:8000/v1/audio/transcriptions",
        "https://localhost/v1/chat/completions",
        "",
    ] {
        assert!(voice_optional(text, true).is_ok());
    }
    for text in [
        "file:///C:/tmp",
        "http://user:secret@localhost/v1",
        "javascript:alert(1)",
        "localhost:8000",
    ] {
        assert!(voice_optional(text, true).is_err());
    }
    assert_eq!(voice_optional("  model ", false).unwrap(), json!("model"));
    assert_eq!(voice_optional("  ", false).unwrap(), Value::Null);
}
#[test]
fn update_status_uses_progress_errors_and_clamps_large_download_counters() {
    let prefs = json!({"language":"en"});
    assert_eq!(
        update_status(&Value::Null, &prefs, false),
        assets::text(&prefs, "update.notChecked")
    );
    assert_eq!(
        update_status(
            &json!({"progress":{"error":"download failed","stage":"error","done":true}}),
            &prefs,
            false
        ),
        "download failed"
    );
    assert!(update_status(&json!({"progress":{"stage":"downloading","downloadedBytes":u64::MAX,"totalBytes":1,"done":false}}),&prefs,true).contains("100%"));
    assert_eq!(
        update_status(
            &json!({"progress":{"stage":"installing","done":false}}),
            &prefs,
            true
        ),
        assets::text(&prefs, "update.installing")
    );
}
