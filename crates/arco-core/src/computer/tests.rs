use super::*;

#[tokio::test]
async fn ending_a_turn_closes_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let (revoke, receiver) = tokio::sync::watch::channel(());
    let mut connection = Connection::new(directory.path().into(), receiver);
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
    let mut connection = Connection::new(dir.path().into(), receiver);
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
fn deskdive_schema_limits_actions_and_workflows() {
    assert_eq!(TOOLS.len(), 6);
    for name in [
        "desktop_observe",
        "session_status",
        "session_resume",
        "session_stop",
    ] {
        tools::validate(name, &json!({})).unwrap();
    }
    let click = json!({"click":{"target":{"point":{"x":0.25,"y":0.7}},"button":"left","count":1}});
    let act = |v: Value| tools::validate("desktop_act", &v);
    act(json!({"envelope":binding(),"action":click})).unwrap();
    act(json!({"envelope":binding(),"workflow":{"steps":[click,{"type_text":{"text":"hello"}}]}}))
        .unwrap();
    for invalid in [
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
    assert!(tools::validate("desktop_observe", &json!({"file":"local"})).is_err());
    assert!(tools::validate("unknown", &json!({})).is_err());
}

#[test]
fn deskdive_allows_browsers_and_keeps_sensitive_apps_protected() {
    let policy = approval::policy();
    assert!(policy.contains("review_policy = \"standard\""));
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
    let mut c = Connection::new(dir.path().into(), rx);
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
