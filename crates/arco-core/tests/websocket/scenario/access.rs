use super::*;

pub(super) async fn reject_anonymous(addr: SocketAddr, origin: &str) {
    let health = http(addr, "GET", "/api/health", &[], None).await;
    assert_eq!(health.status, 200);
    assert_eq!(
        http(
            addr,
            "GET",
            "/api/health",
            &[("Host", "untrusted.test")],
            None
        )
        .await
        .status,
        403
    );
    assert_eq!(
        http(addr, "GET", "/some/ui/route", &[], None).await.status,
        200
    );
    assert_eq!(
        http(addr, "GET", "/api/auth/session", &[], None)
            .await
            .status,
        401
    );
    let mut unauthenticated = Client::connect(addr, "", origin).await;
    assert_eq!(
        unauthenticated.request("threads.list", json!({})).await["error"]["code"],
        "unauthorized"
    );
    assert_eq!(
        unauthenticated.request("app.ping", json!({})).await["error"]["code"],
        "unauthorized"
    );
    assert_eq!(
        unauthenticated.request("app.hello", hello()).await["error"]["code"],
        "unauthorized"
    );
    unauthenticated
        .wait_closed_within(Duration::from_secs(6))
        .await;
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/local",
            &[],
            Some(json!({"token": "wrong"}))
        )
        .await
        .status,
        401
    );
}

pub(super) async fn agent_catalogue(first: &mut Client, cwd: &Path, fake: &Fake) {
    let agents = first.call("agents.list", json!({})).await;
    assert_eq!(agents["agents"][0]["id"], "fake");
    let options = first
        .call("agents.options", json!({"agentId": "fake", "cwd": cwd}))
        .await;
    assert_eq!(options["needsSession"], true);
    assert_eq!(fake.option_reads.load(Ordering::Relaxed), 0);
    let options = first
        .call(
            "agents.options",
            json!({"agentId": "fake", "cwd": cwd, "prepare": true}),
        )
        .await;
    assert_eq!(options["needsSession"], false);
    assert_eq!(options["options"][0]["currentValue"], "native");
    let mentions = first
        .call("agents.mentions", json!({"agentId": "fake", "cwd": cwd}))
        .await;
    assert_eq!(mentions["targets"][0]["insert"], "$review");
    assert_eq!(mentions["targets"][0]["kind"], "skill");
    assert_eq!(
        mentions["targets"][0]["description"],
        cwd.file_name().unwrap().to_string_lossy().as_ref()
    );
}

pub(super) async fn restricted_methods(
    settings: &Value,
    path: &Path,
    cwd: &Path,
    remote: &mut Client,
) {
    for (method, params) in denied_requests(settings, path, cwd) {
        assert_eq!(
            remote.request(method, params).await["error"]["code"],
            "unauthorized"
        );
    }
    assert!(remote.call("fs.list", json!({"path": cwd})).await["parent"].is_null());
}

fn denied_requests(
    settings: &Value,
    path: &Path,
    cwd: &Path,
) -> impl Iterator<Item = (&'static str, Value)> {
    [
        ("remote.set", settings.clone()),
        ("remote.createPairing", json!({})),
        ("settings.update", json!({"patch": {}})),
        ("fs.list", json!({"path": path})),
        ("fs.find", json!({"cwd": path, "query": "sentinel"})),
        ("agents.mentions", json!({"agentId": "fake", "cwd": path})),
    ]
    .into_iter()
    .chain(denied_workspace_requests(path, cwd))
    .chain([
        ("agents.options", json!({"agentId": "fake", "cwd": path})),
        ("agents.authenticate", json!({})),
        ("projects.add", json!({"path": cwd})),
        (
            "threads.start",
            json!({"agentId": "fake", "cwd": path, "content": [], "options": {}}),
        ),
    ])
}
fn denied_workspace_requests(
    path: &Path,
    cwd: &Path,
) -> impl Iterator<Item = (&'static str, Value)> {
    [
        ("workspace.gitStatus", json!({"cwd": path})),
        ("workspace.worktrees", json!({"cwd": path})),
        ("workspace.gitBranches", json!({"cwd": path})),
        ("workspace.createWorktree", json!({"cwd": cwd})),
        (
            "workspace.readFile",
            json!({"cwd": path, "path": "file.rs"}),
        ),
        (
            "workspace.readFile",
            json!({"cwd": "", "path": cwd.join("file.rs")}),
        ),
        (
            "workspace.gitDiff",
            json!({"cwd": path, "path": "sentinel"}),
        ),
        ("workspace.listFiles", json!({"cwd": path, "path": ""})),
        (
            "workspace.gitReview",
            json!({"cwd": path, "path": "sentinel"}),
        ),
        (
            "workspace.gitLog",
            json!({"cwd": path, "start": 0, "count": 10}),
        ),
        (
            "workspace.gitLog",
            json!({"cwd": path, "path": "sentinel", "start": 0, "count": 10}),
        ),
        (
            "workspace.gitCommit",
            json!({"cwd": path, "id": "0000000000000000000000000000000000000000"}),
        ),
        (
            "workspace.gitBlame",
            json!({"cwd": path, "path": "sentinel", "startLine": 1, "endLine": 1}),
        ),
        (
            "workspace.saveReview",
            json!({"cwd": path, "path": "sentinel", "side": "source", "startLine": 1, "endLine": 1,
                "id": "00000000000000000000000000000001", "snapshot": "unknown", "text": "review"}),
        ),
        (
            "workspace.openExternal",
            json!({"cwd": cwd, "target": "folder"}),
        ),
        ("app.notify", json!({"title": "Test", "body": "Test"})),
    ]
    .into_iter()
}

pub(super) async fn revoke_device(
    first: &mut Client,
    devices: Value,
    remote: &mut Client,
    addr: SocketAddr,
    paired_session: &str,
    remote_headers: &[(&str, &str)],
    pair: &Value,
) {
    first
        .call(
            "remote.revokeDevice",
            json!({"deviceId": devices["devices"][0]["id"]}),
        )
        .await;
    remote.wait_closed().await;
    let mut revoked = Client::connect(addr, paired_session, REMOTE_ORIGIN).await;
    assert_eq!(
        revoked.request("app.hello", hello()).await["error"]["code"],
        "unauthorized"
    );
    for _ in 0..8 {
        assert_eq!(
            http(
                addr,
                "POST",
                "/api/auth/pair",
                remote_headers,
                Some(pair.clone())
            )
            .await
            .status,
            401
        );
    }
    assert_eq!(
        http(
            addr,
            "POST",
            "/api/auth/pair",
            remote_headers,
            Some(pair.clone())
        )
        .await
        .status,
        429
    );
}
