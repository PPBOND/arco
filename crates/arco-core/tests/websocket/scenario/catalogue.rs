use super::*;

pub(super) async fn older_pages(first: &mut Client) -> Value {
    let page = first
        .call("threads.list", json!({"sources": ["cli"], "limit": 1}))
        .await;
    assert_eq!(page["threads"][0]["id"], "fake:history");
    let next = first
        .call(
            "threads.list",
            json!({"sources": ["cli"], "limit": 1, "cursor": page["nextCursor"]}),
        )
        .await;
    assert_eq!(next["threads"][0]["id"], "fake:readonly");
    assert_eq!(
        first
            .request(
                "threads.send",
                json!({"threadId": "fake:readonly", "content": []})
            )
            .await["error"]["code"],
        "not_resumable"
    );
    let history = first
        .call(
            "threads.open",
            json!({"threadId": "fake:history", "limit": 2}),
        )
        .await;
    assert_eq!(history["options"][0]["currentValue"], "native");
    assert_eq!(history["commands"][0]["name"], "help");
    assert_eq!(history["hasMore"], true);
    assert_eq!(history["items"][0]["ordinal"], 4);
    let older = first
        .call(
            "threads.items",
            json!({"threadId": "fake:history", "before": 4, "limit": 4}),
        )
        .await;
    assert_eq!(older["hasMore"], false);
    assert_eq!(older["items"].as_array().unwrap().len(), 3);
    history
}

pub(super) async fn refresh_history(fake: &Fake, first: &mut Client, history: &Value) {
    let reads = fake.reads.load(Ordering::Relaxed);
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(&fake.history_path)
            .unwrap(),
        "External writer says 中文全文检索 <unsafe>."
    )
    .unwrap();
    let (seq, event) = tokio::time::timeout(
        Duration::from_secs(5),
        first.until_event("fake:history", |event| {
            event["type"] == "item_added" && event["item"]["id"] == "external-0"
        }),
    )
    .await
    .unwrap();
    assert_eq!(seq, history["seq"].as_u64().unwrap() + 1);
    assert_eq!(event["item"]["ordinal"], 6);
    assert_eq!(fake.reads.load(Ordering::Relaxed), reads + 1);
    let refreshed_history = first
        .call("threads.open", json!({"threadId": "fake:history"}))
        .await;
    let history_items = refreshed_history["items"].as_array().unwrap();
    assert_eq!(history_items.len(), 6);
    let history_ids: std::collections::HashSet<&str> = history_items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(history_ids.len(), history_items.len());
    assert_eq!(
        history_items
            .iter()
            .filter(|item| item["id"] == "external-0")
            .count(),
        1
    );
}

pub(super) async fn search_index(first: &mut Client) {
    for (query, marked) in [
        ("external writer", "<mark>External writer</mark>"),
        ("全文检索", "<mark>全文检索</mark>"),
        ("中", "<mark>中</mark>"),
    ] {
        let hits = first.call("search.threads", json!({"query": query})).await;
        assert_eq!(hits["hits"][0]["thread"]["id"], "fake:history");
        let snippet = hits["hits"][0]["snippet"].as_str().unwrap();
        assert!(snippet.contains(marked), "{snippet}");
        assert!(snippet.contains("&lt;unsafe&gt;"));
        assert_eq!(hits["hits"][0]["itemId"], "external-0");
    }
    let hits = first
        .call("search.threads", json!({"query": "extern writ"}))
        .await;
    assert_eq!(hits["hits"][0]["itemId"], "external-0", "{hits}");
    for query in ["EXTERNAL writer", "全文"] {
        let found = first
            .call(
                "threads.find",
                json!({"threadId": "fake:history", "query": query}),
            )
            .await;
        assert_eq!(
            found["matches"],
            json!([{"itemId": "external-0", "ordinal": 6, "count": 1}])
        );
    }
    let rename = first
        .call(
            "threads.update",
            json!({"threadId": "fake:history", "title": "Renamed"}),
        )
        .await;
    assert_eq!(rename["thread"]["title"], "Renamed");
    let hits = first
        .call("search.threads", json!({"query": "Renamed"}))
        .await;
    assert_eq!(hits["hits"][0]["snippet"], "<mark>Renamed</mark>");
}

pub(super) async fn archive_project(first: &mut Client, path: &Path, cwd: &Path) {
    first.call("projects.add", json!({"path": path})).await;
    first
        .call("projects.update", json!({"path": path, "hidden": true}))
        .await;
    assert_eq!(
        first
            .call("search.threads", json!({"query": "Renamed", "limit": 1}))
            .await["hits"][0]["thread"]["id"],
        "fake:history",
        "hiding a folder keeps the projects inside it"
    );
    first
        .call("projects.update", json!({"path": cwd, "hidden": true}))
        .await;
    assert_eq!(
        first
            .call("search.threads", json!({"query": "Renamed", "limit": 1}))
            .await["hits"],
        json!([])
    );
    let hidden = first
        .call(
            "search.threads",
            json!({"query": "Renamed", "includeHidden": true}),
        )
        .await;
    assert_eq!(hidden["hits"][0]["thread"]["id"], "fake:history");
    first
        .call("projects.update", json!({"path": cwd, "hidden": false}))
        .await;
    first.call("projects.remove", json!({"path": path})).await;
    first
        .call(
            "threads.update",
            json!({"threadId": "fake:history", "archived": true}),
        )
        .await;
    let archived_hit = first
        .call("search.threads", json!({"query": "Renamed"}))
        .await;
    assert_eq!(archived_hit["hits"][0]["thread"]["id"], "fake:history");
    assert_eq!(archived_hit["hits"][0]["thread"]["archived"], true);
    let list = first
        .call("threads.list", json!({"sources": ["cli"]}))
        .await;
    assert_eq!(list["threads"].as_array().unwrap().len(), 1);
    let archived = first
        .call(
            "threads.list",
            json!({"sources": ["cli"], "includeArchived": true}),
        )
        .await;
    assert_eq!(archived["threads"].as_array().unwrap().len(), 2);
}

pub(super) async fn hide_project(first: &mut Client, cwd: &Path, fake_bin: &Path) {
    let projects = first.call("projects.list", json!({})).await;
    assert!(
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|project| { project["path"] == json!(cwd) && project["threadCount"] == 3 })
    );
    assert_eq!(
        first.request("projects.remove", json!({"path": cwd})).await["error"]["code"],
        "bad_request"
    );
    first
        .call("projects.remove", json!({"path": fake_bin}))
        .await;
    let projects = first.call("projects.list", json!({})).await;
    assert!(
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|project| project["path"] != json!(fake_bin))
    );
    first.call("projects.add", json!({"path": cwd})).await;
    let project = first
        .call(
            "projects.update",
            json!({"path": cwd, "name": "Pinned", "pinned": true, "hidden": true}),
        )
        .await;
    assert_eq!(project["name"], "Pinned");
    assert_eq!(project["hidden"], true);
    assert_eq!(project["added"], true);
    let projects = first.call("projects.list", json!({})).await;
    assert_eq!(projects["projects"][0]["hidden"], true);
}

pub(super) async fn child_threads(first: &mut Client, id: &str, fake: &Fake, cwd: &Path) {
    first.call("threads.open", json!({"threadId": id})).await;
    let child_store = fake.history_path.with_file_name("fake-child");
    fs::write(&child_store, "Child started\n").unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        first.until_event(id, |event| {
            event["type"] == "item_updated"
                && event["item"]["id"] == "child-tool"
                && event["item"]["childThreadIds"] == json!(["fake:external-child"])
        }),
    )
    .await
    .unwrap();
    let children = first.call("threads.list", json!({"parentId": id})).await;
    assert_eq!(children["threads"][0]["id"], "fake:external-child");
    assert_eq!(children["threads"][0]["parent"]["confidence"], "exact");
    assert_eq!(children["threads"][0]["parent"]["callId"], "spawn");
    assert_eq!(
        first.call("threads.open", json!({"threadId": id})).await["thread"]["childCount"],
        1
    );
    fs::remove_file(child_store).unwrap();
    fs::write(&fake.history_path, "\n\n").unwrap();
    let files = first.call("fs.list", json!({"path": cwd})).await;
    assert_eq!(files["entries"].as_array().unwrap().len(), 3);
    assert_eq!(
        first
            .call("fs.find", json!({"cwd": cwd, "query": ".rs"}))
            .await["paths"],
        json!(["file.rs"])
    );
}
