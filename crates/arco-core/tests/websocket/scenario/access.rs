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
    shared_previews(path, cwd, remote).await;
    shared_assets(path, remote).await;
}

/// A paired device chooses a folder on any drive and makes it a project. It sees the names of
/// folders only, and never a private place of the host.
pub(super) async fn chosen_projects(path: &Path, first: &mut Client, remote: &mut Client) {
    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().join("work");
    fs::create_dir_all(folder.join("app")).unwrap();
    fs::create_dir(folder.join(".cache")).unwrap();
    fs::write(folder.join("notes.txt"), "not a project yet").unwrap();
    let listed = remote
        .call("fs.list", json!({"path": folder, "folders": true}))
        .await;
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
    assert_eq!(listed["entries"][0]["name"], "app");
    assert!(listed["parent"].is_string());

    let state = path.join(".arco");
    for (method, params) in [
        ("fs.list", json!({"path": folder})),
        ("fs.list", json!({"path": state, "folders": true})),
        ("projects.add", json!({"path": state})),
        ("projects.add", json!({"path": state, "create": "inside"})),
        ("projects.add", json!({"path": folder.ancestors().last()})),
    ] {
        let refused = remote.request(method, params.clone()).await;
        assert_eq!(
            refused["error"]["code"], "unauthorized",
            "{method} {params}"
        );
    }
    assert!(!state.join("inside").exists());
    let named = json!({"path": folder, "create": "../site"});
    let refused = remote.request("projects.add", named).await;
    assert_eq!(refused["error"]["code"], "bad_request");

    let added = remote
        .call("projects.add", json!({"path": folder, "create": "site"}))
        .await;
    assert_eq!(added["name"], "site");
    assert_eq!(added["added"], true);
    // Its files open as in any other project. The folder around it did not become one.
    let site = folder.join("site");
    fs::write(site.join("index.html"), "<p>site</p>").unwrap();
    let files = remote.call("fs.list", json!({"path": site})).await;
    assert_eq!(files["entries"][0]["name"], "index.html");
    let around = json!({"cwd": folder, "path": ""});
    let refused = remote.request("workspace.listFiles", around).await;
    assert_eq!(refused["error"]["code"], "unauthorized");
    first
        .call("projects.remove", json!({"path": added["path"]}))
        .await;
}

/// A paired device loads a previewed page's assets from the page's folder anywhere on the host,
/// except Arco's own state.
async fn shared_assets(path: &Path, remote: &mut Client) {
    let page = tempfile::tempdir().unwrap();
    fs::write(page.path().join("index.html"), "<p>page</p>").unwrap();
    let asset = remote
        .call(
            "workspace.readAsset",
            json!({"root": page.path(), "path": "index.html"}),
        )
        .await;
    assert_eq!(asset["mimeType"], "text/html; charset=utf-8");
    assert_eq!(asset["base64"], "PHA+cGFnZTwvcD4=");
    assert_eq!(asset["sizeBytes"], 11);
    let state = path.join(".arco");
    fs::write(state.join("probe.json"), "{}").unwrap();
    assert_eq!(
        remote
            .request(
                "workspace.readAsset",
                json!({"root": state, "path": "probe.json"})
            )
            .await["error"]["code"],
        "unauthorized"
    );
    fs::remove_file(state.join("probe.json")).unwrap();
}

/// A paired device previews a file anywhere on the host by its absolute path, as the desktop
/// does, except Arco's own state. The outside file lives apart from the fixture, which the
/// suite must leave unchanged.
async fn shared_previews(path: &Path, cwd: &Path, remote: &mut Client) {
    let outside = tempfile::Builder::new().suffix(".html").tempfile().unwrap();
    fs::write(outside.path(), "<p>report</p>").unwrap();
    let state = path.join(".arco").join("probe.json");
    fs::write(&state, "{}").unwrap();
    for (folder, file, text) in [
        ("", outside.path().to_owned(), "<p>report</p>"),
        (
            cwd.to_str().unwrap(),
            outside.path().to_owned(),
            "<p>report</p>",
        ),
        ("", cwd.join("file.rs"), "sentinel"),
    ] {
        let preview = remote
            .call("workspace.readFile", json!({"cwd": folder, "path": file}))
            .await;
        assert_eq!(preview["content"]["text"], text, "{folder:?} {file:?}");
    }
    assert_eq!(
        remote
            .request("workspace.readFile", json!({"cwd": "", "path": state}))
            .await["error"]["code"],
        "unauthorized"
    );
    fs::remove_file(&state).unwrap();
}

/// Whoever reads the page or code of a sign-in could finish it with another account.
pub(super) async fn sign_ins_stay_on_the_computer(first: &mut Client, remote: &mut Client) {
    let method = json!({"agentId": "fake", "methodId": "fake-device-code"});
    let answer = first.call("agents.authenticate", method).await;
    assert_eq!(answer["code"], "TEST-CODE");
    let local = first.call("agents.list", json!({})).await;
    assert_eq!(local["signIns"][0]["code"], "TEST-CODE");
    let seen = remote.call("agents.list", json!({})).await;
    assert_eq!(seen["agents"], local["agents"]);
    assert!(seen["signIns"].is_null());
    first
        .call("agents.cancelSignIn", json!({"agentId": "fake"}))
        .await;
    let harnesses = remote.call("harnesses.list", json!({})).await;
    assert_eq!(harnesses["harnesses"][0]["agents"], json!(["fake"]));
    first.call("projects.list", json!({})).await;
    let told = |client: &Client| {
        let events = client.events.iter();
        let events = events.filter(|frame| frame["event"] == "agents.signIn");
        events
            .map(|frame| frame["data"]["signIn"]["code"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(told(first), [json!("TEST-CODE"), Value::Null]);
    assert!(told(remote).is_empty());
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
        (
            "agents.sendSignInCode",
            json!({"agentId": "fake", "code": "x"}),
        ),
        ("agents.cancelSignIn", json!({"agentId": "fake"})),
        ("agents.signOut", json!({"agentId": "fake"})),
        ("agents.accountFolders", json!({})),
        ("agents.add", json!({"harness": "codex"})),
        ("agents.remove", json!({"agentId": "fake"})),
        ("harnesses.list", json!({"check": true})),
        (
            "harnesses.run",
            json!({"harness": "codex", "action": "install"}),
        ),
        ("harnesses.cancel", json!({"harness": "codex"})),
        ("projects.add", json!({"path": path})),
        ("projects.remove", json!({"path": cwd})),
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
