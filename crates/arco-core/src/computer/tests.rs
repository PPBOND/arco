use super::*;

fn envelope(reply: &Value) -> Option<Value> {
    observation(reply, None)
}

#[tokio::test]
async fn ending_a_turn_closes_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let (revoke, receiver) = tokio::sync::watch::channel(());
    let mut connection = Connection::new(
        directory.path().into(),
        receiver,
        Review::Standard,
        "test".into(),
    );
    let params = json!({"name":"session_status","arguments":{}});
    let response = connection
        .request(&json!(1), params.clone())
        .unwrap()
        .await
        .unwrap();
    assert_eq!(response["isError"], true);
    revoke.send_replace(());
    tokio::task::yield_now().await;
    assert!(connection.request(&json!(1), params).is_err());
    assert!(!directory.path().join("computer-use").exists());
}

#[tokio::test]
async fn cancel_only_the_matching_request() {
    let dir = tempfile::tempdir().unwrap();
    let (_revoke, receiver) = tokio::sync::watch::channel(());
    let mut connection = Connection::new(
        dir.path().into(),
        receiver,
        Review::Unattended,
        "test".into(),
    );
    let first = connection.request(&json!(1), json!({})).unwrap();
    connection.cancel(&json!(2));
    assert!(first.await.unwrap()["isError"] == true);
    let next = connection.request(&json!("two"), json!({})).unwrap();
    assert!(connection.request(&json!(3), json!({})).is_err());
    connection.cancel(&json!("two"));
    // Retry before yielding to the worker.
    let retry = connection
        .request(&json!(3), json!({"name":"session_status","arguments":{}}))
        .unwrap()
        .await
        .unwrap();
    assert!(next.await.is_err());
    connection.stop();
    assert!(connection.request(&json!(4), json!({})).is_err());
    assert!(
        retry["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("desktop_observe")
    );
}

fn binding() -> Value {
    json!({"session_id":"scenario","seq":1,"command_id":"mcp-1","generation_id":1,"scene_revision":0,"observation_id":2})
}

#[test]
fn deskdive_requires_a_fresh_uncropped_image() {
    let mut reply = json!({"content":[{"type":"text","text":json!({"envelope":binding(),"roi":null}).to_string()},{"type":"image","data":"AQ=="}]});
    let mut current = envelope(&reply);
    assert_eq!(current, Some(binding()));
    let mut action = json!({"envelope":binding(),"action":{"text":"hello"}});
    action["envelope"]["seq"] = json!(2);
    assert!(Access::bind(&mut current, &action).is_err());
    action["envelope"] = binding();
    Access::bind(&mut current, &action).unwrap();
    assert!(Access::bind(&mut current, &action).is_err());
    reply["isError"] = json!(true);
    assert!(envelope(&reply).is_none());
    reply["isError"] = json!(false);
    reply["content"][0]["text"] =
        json!(json!({"envelope":binding(),"roi":{"width":80}}).to_string());
    assert!(envelope(&reply).is_none());
    reply["content"][0]["text"] = json!(json!({"envelope":binding()}).to_string());
    reply["content"].as_array_mut().unwrap().pop();
    assert!(envelope(&reply).is_none());
}

#[test]
fn computer_review_receipt_keeps_progress_and_exposes_the_lookup_id() {
    let receipt =
        json!({"status":"reviewing","review_id":9,"review_progress":{"completed_steps":3}});
    let mut result = json!({"content":[{"type":"text","text":receipt.to_string()}]});
    bind_receipt(&mut result, 42);
    let parsed: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["request_id"], "42");
    assert_eq!(parsed["review_id"], 9);
    assert_eq!(parsed["review_progress"]["completed_steps"], 3);
    tools::validate(
        "session_status",
        &json!({"get_result":parsed["request_id"]}),
        Review::Standard,
    )
    .unwrap();
}

#[test]
fn deskdive_schema_limits_actions_and_workflows() {
    assert_eq!(TOOLS.len(), 6);
    for name in [
        "desktop_observe",
        "session_status",
        "session_resume",
        "session_stop",
    ] {
        tools::validate(name, &json!({}), Review::Standard).unwrap();
    }
    let click = json!({"click":{"target":{"point":{"x":0.25,"y":0.7}},"button":"left","count":1}});
    let act = |v: Value| tools::validate("desktop_act", &v, Review::Standard);
    let full = |v: Value| tools::validate("desktop_act", &v, Review::Unattended);
    full(json!({"envelope":binding(),"action":{"key":{"chord":["Ctrl","W"]}}})).unwrap();
    full(
        json!({"envelope":binding(),"workflow":{"steps":[{"press_key":{"chord":["Alt","Tab"]}}]}}),
    )
    .unwrap();
    assert!(full(json!({"action":{"text":"missing observation"}})).is_err());
    act(json!({"envelope":binding(),"action":click})).unwrap();
    act(json!({"envelope":binding(),"workflow":{"steps":[click,{"type_text":{"text":"hello"}}]}}))
        .unwrap();
    let text = |n| json!({"type_text":{"text":"字".repeat(n)}});
    act(json!({"envelope":binding(),"workflow":{"steps":[text(128),text(128)]}})).unwrap();
    for invalid in [
        json!({"envelope":binding(),"workflow":{"steps":[text(128),text(129)]}}),
        json!({"envelope":binding(),"action":click,"workflow":{"steps":[click]}}),
        json!({"envelope":binding(),"action":{"key":{"chord":["Alt","F4"]}}}),
        json!({"envelope":binding(),"action":{"move":{"target":{"point":{"x":1.01,"y":0.1}}}}}),
        json!({"envelope":binding(),"workflow":{"steps":[{"press_key":{"chord":["Ctrl","Q"]}}]}}),
        json!({"envelope":binding(),"workflow":{"steps":vec![click;13]}}),
        json!({"envelope":binding(),"update":{"semantic_action":{"intent":"launch_app"}}}),
        json!({"action":{"text":"no observation"}}),
    ] {
        assert!(act(invalid).is_err());
    }
    assert!(
        tools::validate(
            "desktop_observe",
            &json!({"file":"local"}),
            Review::Standard
        )
        .is_err()
    );
    assert!(tools::validate("unknown", &json!({}), Review::Standard).is_err());
}

#[test]
fn deskdive_allows_browsers_and_keeps_sensitive_apps_protected() {
    let policy = approval::policy(Review::Standard);
    let full = approval::policy(Review::Unattended);
    assert!(!full.contains("denied_") && !full.contains("excluded_apps"));
    assert!(!policy.contains("review_policy"));
    assert_eq!(Review::Standard.as_str(), "standard");
    assert_eq!(Review::Unattended.as_str(), "unattended");
    for browser in [
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "chromium",
        "com.apple.Safari",
    ] {
        assert!(!policy.contains(browser), "{browser}");
    }
    for app in [
        "arco-desktop.exe",
        "pwsh.exe",
        "consent.exe",
        "1Password.exe",
    ] {
        assert!(policy.contains(app), "{app}");
    }
}

#[tokio::test]
async fn session_stop_preempts_busy_requests_without_starting_any_program() {
    let dir = tempfile::tempdir().unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(());
    let mut c = Connection::new(dir.path().into(), rx, Review::Unattended, "test".into());
    let pending = c
        .request(&json!(1), json!({"name":"session_status"}))
        .unwrap();
    let stopped = c
        .request(&json!(2), json!({"name":"session_stop"}))
        .unwrap()
        .await
        .unwrap();
    assert!(
        stopped["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("stopped")
    );
    assert!(pending.await.is_err());
    assert!(
        c.request(&json!(3), json!({"name":"desktop_observe"}))
            .is_err()
    );
    assert!(!dir.path().join("computer-use").exists());
}

#[tokio::test]
#[ignore = "requires the exclusive local desktop lock and its own test process"]
async fn computer_takeover_during_startup_survives_cancel_and_timeout() {
    // Simulate a desktop that has not finished opening its bar. The driver
    // must not start or capture any image while the acknowledgement is absent.
    on_desktop_change(|| {});
    let root = tempfile::tempdir().unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(());
    let mut c = Connection::new(root.path().into(), rx, Review::Unattended, "codex".into());
    let observe = json!({"name":"desktop_observe","arguments":{}});
    let first = c.request(&json!(1), observe.clone()).unwrap();
    tokio::task::yield_now().await;
    let control = desktop_control().unwrap();
    control.take_over();
    c.cancel(&json!(1));
    drop(first);
    tokio::task::yield_now().await;
    assert_eq!(control.state(), DesktopState::User);
    tokio::time::pause();
    let held = c
        .request(&json!(2), observe.clone())
        .unwrap()
        .await
        .unwrap();
    assert!(
        held["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("User is using")
    );
    assert_eq!(control.state(), DesktopState::User);
    control.hand_back();
    let unseen = c.request(&json!(3), observe).unwrap().await.unwrap();
    assert!(
        unseen["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("bar unavailable")
    );
    assert!(!root.path().join("computer-use").exists());
    control.stop();
}

#[tokio::test]
#[ignore = "requires bundled DeskDive and an idle interactive desktop"]
async fn computer_takeover_waits_and_handback_requires_a_fresh_observation() {
    let root = tempfile::tempdir().unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(());
    let mut c = Connection::new(root.path().into(), rx, Review::Unattended, "codex".into());
    let mut observe = json!({"name":"desktop_observe","arguments":{"max_size":[320,200]}});
    if let Ok(monitor) = std::env::var("ARCO_TEST_DESKTOP_MONITOR") {
        observe["arguments"]["monitor_id"] = Value::String(monitor);
    }
    let reply = c
        .request(&json!(1), observe.clone())
        .unwrap()
        .await
        .unwrap();
    assert_ne!(reply["isError"], true);
    let original = envelope(&reply).expect("first observation must authorize input");
    let control = desktop_control().unwrap();
    assert_eq!(control.state(), DesktopState::Agent);
    control.take_over();
    control.hand_back();
    assert_eq!(control.state(), DesktopState::Releasing);
    tokio::time::timeout(Duration::from_secs(8), async {
        while control.state() != DesktopState::User {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    // The worker must tolerate coalescing both transitions in one scheduler tick.
    control.hand_back();
    control.take_over();
    tokio::task::yield_now().await;
    assert_eq!(control.state(), DesktopState::User);
    let mut stale = c
        .request(
            &json!(2),
            json!({"name":"desktop_act","arguments":{
                "envelope":original,"action":{"move":{"target":{"point":{"x":0.2,"y":0.3}}}}
            }}),
        )
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut stale)
            .await
            .is_err()
    );
    control.hand_back();
    let reply = stale.await.unwrap();
    assert_eq!(reply["isError"], true);
    assert!(
        reply["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("desktop_observe")
    );
    let fresh = c.request(&json!(3), observe).unwrap().await.unwrap();
    assert_ne!(fresh["isError"], true);
    assert_ne!(envelope(&fresh).unwrap(), original);
    control.stop();
    tokio::task::yield_now().await;
    assert!(desktop_control().is_none());
    assert!(
        c.request(&json!(4), json!({"name":"session_status"}))
            .is_err()
    );
}
