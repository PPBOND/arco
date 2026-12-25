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

/// A paired device may do whatever the desktop may: the same request gets the same answer, inside a
/// project or anywhere else on the host.
pub(super) async fn same_as_the_desktop(
    path: &Path,
    cwd: &Path,
    first: &mut Client,
    remote: &mut Client,
) {
    for (method, params) in requests_of_the_desktop(path, cwd) {
        let here = first.request(method, params.clone()).await;
        let there = remote.request(method, params.clone()).await;
        for part in ["result", "error"] {
            assert_eq!(there[part], here[part], "{method} {params}");
        }
        assert_ne!(there["error"]["code"], "unauthorized", "{method} {params}");
    }
    every_method(first, remote).await;
    previews(path, cwd, remote).await;
    page_assets(path, remote).await;
    let changed = json!({"patch": {"idleReleaseMinutes": 7}});
    remote.call("settings.update", changed).await;
    let settings = first.call("settings.get", json!({})).await;
    assert_eq!(settings["idleReleaseMinutes"], 7);
    let restored = json!({"patch": {"idleReleaseMinutes": 0}});
    first.call("settings.update", restored).await;
}

/// No method of the catalogue turns a paired device away, those above or any that is added later.
async fn every_method(first: &mut Client, remote: &mut Client) {
    let catalogue = include_str!("../../../../../docs/API.md");
    let rows = catalogue.lines().filter(|line| line.starts_with("| `"));
    let methods = rows.filter_map(|row| row.split('`').nth(1));
    let mut asked = 0;
    for method in methods.filter(|name| name.contains('.')) {
        // The first was called on connecting, the second is for a relay, and the others do their
        // work without parameters: they ask the agents or the internet again.
        let skipped = [
            "app.hello",
            "threads.relayActions",
            "agents.refresh",
            "app.checkUpdate",
            "harnesses.codexLatest",
        ];
        if skipped.contains(&method) {
            continue;
        }
        // No method takes a string, so a request gets as far as the check of its parameters.
        let here = first.request(method, json!("-")).await;
        let there = remote.request(method, json!("-")).await;
        let (here, there) = (&here["error"], &there["error"]);
        assert_eq!(there["code"], here["code"], "{method}: {there}");
        assert_ne!(there["code"], "unauthorized", "{method}: {there}");
        let known = !there["message"]
            .as_str()
            .is_some_and(|text| text.starts_with("Unknown RPC"));
        assert!(known, "{method}");
        asked += 1;
    }
    assert!(asked > 140, "{asked}");
}

/// A project can be any folder that the desktop could choose, and a new one in it.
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

    let named = json!({"path": folder, "create": "../site"});
    let refused = remote.request("projects.add", named).await;
    assert_eq!(refused["error"]["code"], "bad_request");
    for (params, name) in [
        (json!({"path": folder, "create": "site"}), "site"),
        // The home folder is a project like any other once the user says so.
        (json!({"path": path}), ""),
    ] {
        let added = remote.call("projects.add", params).await;
        assert_eq!(added["added"], true);
        assert!(name.is_empty() || added["name"] == name);
        let project = json!({"path": added["path"]});
        let listed = first.call("projects.list", json!({})).await;
        let projects = listed["projects"].as_array().unwrap();
        assert!(projects.iter().any(|one| one["path"] == added["path"]));
        remote.call("projects.remove", project).await;
    }
    // Its files need no project around them.
    let site = folder.join("site");
    fs::write(site.join("index.html"), "<p>site</p>").unwrap();
    let files = remote
        .call("workspace.listFiles", json!({"cwd": site, "path": ""}))
        .await;
    assert_eq!(files[0]["name"], "index.html");
}

/// A previewed page loads its assets from its folder anywhere on the host. Its own scripts get the
/// bytes, so Arco's state stays out of their reach, whoever looks at the page.
async fn page_assets(path: &Path, remote: &mut Client) {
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

/// A file opens by its absolute path, as on the desktop, and can be fetched. The outside file lives
/// apart from the fixture, which the suite must leave unchanged.
async fn previews(path: &Path, cwd: &Path, remote: &mut Client) {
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
        ("", state.clone(), "{}"),
    ] {
        let preview = remote
            .call("workspace.readFile", json!({"cwd": folder, "path": file}))
            .await;
        assert_eq!(preview["content"]["text"], text, "{folder:?} {file:?}");
    }
    let part = json!({"cwd": path.join(".arco"), "path": "probe.json", "offset": 0});
    let part = remote.call("workspace.downloadFile", part).await;
    assert_eq!(part["sizeBytes"], 2);
    fs::remove_file(&state).unwrap();
}

/// A sign-in can start on one device and end on another, and every one of them follows it.
pub(super) async fn sign_ins_reach_every_device(first: &mut Client, remote: &mut Client) {
    let method = json!({"agentId": "fake", "methodId": "fake-device-code"});
    let answer = remote.call("agents.authenticate", method).await;
    assert_eq!(answer["code"], "TEST-CODE");
    for client in [&mut *first, &mut *remote] {
        let listed = client.call("agents.list", json!({})).await;
        assert_eq!(listed["signIns"][0]["code"], "TEST-CODE");
    }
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
    for client in [first, remote] {
        assert_eq!(told(client), [json!("TEST-CODE"), Value::Null]);
    }
}

/// Requests that leave nothing behind. Those that would start something name what does not exist.
fn requests_of_the_desktop(path: &Path, cwd: &Path) -> Vec<(&'static str, Value)> {
    let commit = "0000000000000000000000000000000000000000";
    // Refused before anything connects to it.
    let server = json!({"name": "demo", "enabled": true, "url": "http://example.test/mcp"});
    let repository = json!({"cwd": path, "branch": "main", "github": null, "head": commit});
    let mut requests = vec![
        ("settings.get", json!({})),
        ("settings.update", json!({"patch": {}})),
        ("app.setBadge", json!({"count": 0})),
        ("app.notify", json!({"title": "Test", "body": "Test"})),
        ("remote.set", json!({"enabled": true})),
        ("remote.revokeDevice", json!({"deviceId": "missing"})),
        ("agents.mentions", json!({"agentId": "fake", "cwd": path})),
        ("agents.options", json!({"agentId": "fake", "cwd": path})),
        (
            "agents.authenticate",
            json!({"agentId": "missing", "methodId": "x"}),
        ),
        (
            "agents.sendSignInCode",
            json!({"agentId": "fake", "code": "x"}),
        ),
        ("agents.cancelSignIn", json!({"agentId": "fake"})),
        ("agents.signOut", json!({"agentId": "missing"})),
        ("agents.accountFolders", json!({})),
        ("agents.add", json!({"harness": "missing"})),
        ("agents.remove", json!({"agentId": "fake"})),
        (
            "harnesses.run",
            json!({"harness": "missing", "action": "install"}),
        ),
        ("harnesses.cancel", json!({"harness": "missing"})),
        ("app.launchAtLogin", json!({})),
        ("harnesses.codex", json!({})),
        (
            "harnesses.changeCodex",
            json!({"expected": "missing", "change": {"kind": "refresh"}}),
        ),
        ("agents.mcpHost", json!({})),
        ("agents.checkMcp", json!({"server": server})),
        (
            "agents.mcpAccount",
            json!({"agentId": "claude", "server": server}),
        ),
        (
            "agents.mcpSignIn",
            json!({"agentId": "claude", "server": server}),
        ),
        ("agents.mcpSignInEnd", json!({"id": "missing"})),
        ("agents.cancelMcpSignIn", json!({"id": "missing"})),
        (
            "agents.mcpSignOut",
            json!({"agentId": "claude", "server": server}),
        ),
        ("projects.list", json!({})),
        ("projects.remove", json!({"path": path.join("missing")})),
        ("threads.lookup", json!({"threadIds": []})),
        (
            "threads.start",
            json!({"agentId": "missing", "cwd": path, "content": [], "options": {}}),
        ),
        ("conversations.capabilities", json!({})),
        ("conversations.targets", json!({"cwd": path})),
        ("conversations.bindings", json!({"threadIds": []})),
        ("conversations.usage", json!({"threadId": "missing"})),
        ("fs.list", json!({})),
        ("fs.list", json!({"path": path})),
        ("fs.find", json!({"cwd": path, "query": "sentinel"})),
        ("workspace.createWorktree", json!({"cwd": cwd})),
        (
            "workspace.applyTurnChanges",
            json!({"repository": repository, "action": "undo", "title": "", "edits": {}}),
        ),
        (
            "workspace.openExternal",
            json!({"cwd": cwd, "target": "folder", "path": "missing"}),
        ),
        (
            "workspace.inlineImage",
            json!({"cwd": cwd, "path": "missing.png"}),
        ),
        (
            "workspace.readFile",
            json!({"cwd": path, "path": "missing.rs"}),
        ),
        ("workspace.listFiles", json!({"cwd": path, "path": ""})),
        (
            "workspace.saveReview",
            json!({"cwd": path, "path": "sentinel", "side": "source",
            "startLine": 1, "endLine": 1, "id": "00000000000000000000000000000001",
            "snapshot": "unknown", "text": "review"}),
        ),
    ];
    for (method, rest) in [
        ("workspace.gitStatus", json!({})),
        ("workspace.worktrees", json!({})),
        ("workspace.gitBranches", json!({})),
        ("workspace.branch", json!({})),
        ("workspace.branchRequest", json!({})),
        (
            "workspace.branchCommits",
            json!({"range": {"tip": commit, "base": commit}}),
        ),
        ("workspace.repository", json!({})),
        ("workspace.gitDiff", json!({"path": "sentinel"})),
        ("workspace.gitReview", json!({"path": "sentinel"})),
        ("workspace.gitLog", json!({"start": 0, "count": 10})),
        (
            "workspace.gitLog",
            json!({"path": "sentinel", "start": 0, "count": 10}),
        ),
        ("workspace.gitCommit", json!({"id": commit})),
        (
            "workspace.gitBlame",
            json!({"path": "sentinel", "startLine": 1, "endLine": 1}),
        ),
    ] {
        let mut params = rest;
        params["cwd"] = json!(path);
        requests.push((method, params));
    }
    requests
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
    // The newest code came from the paired device (`every_method`), so the count began again.
    for _ in 0..10 {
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
