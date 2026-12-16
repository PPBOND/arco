use super::*;

#[test]
fn builds_match_expressions_for_typing() {
    let cjk = |text: &str| format!("\"{}\"", tokenize(text));
    assert_eq!(match_expression("timel").as_deref(), Some("\"timel\"*"));
    assert_eq!(
        match_expression("scroll  jitter").as_deref(),
        Some("\"scroll\"* AND \"jitter\"*")
    );
    assert_eq!(
        match_expression("\"exact phrase\" next").as_deref(),
        Some("\"exact phrase\" AND \"next\"*")
    );
    assert_eq!(
        match_expression("\"open phras").as_deref(),
        Some("\"open phras\"*")
    );
    assert_eq!(
        match_expression("滚动").as_deref(),
        Some(cjk("滚动").as_str())
    );
    assert_eq!(
        match_expression("滚动 bar").as_deref(),
        Some(format!("{} AND \"bar\"*", cjk("滚动")).as_str())
    );
    assert_eq!(
        match_expression("say \"hi\"").as_deref(),
        Some("\"say\"* AND \"hi\"")
    );
    assert_eq!(match_expression("  -- ").as_deref(), None);
}

#[test]
fn search_matches_prefixes_all_terms_and_returns_the_message() {
    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    seed_prefixes(&index);
    let search = |query: &str| {
        index
            .search(query, 10, "{}", EVERYTHING, |_| true)
            .unwrap()
            .into_iter()
            .map(|hit| (hit.thread.id, hit.item_id))
            .collect::<Vec<_>>()
    };

    assert_eq!(
        search("timel"),
        [
            ("codex:second".to_string(), Some("second:a".to_string())),
            ("codex:first".to_string(), Some("first:a".to_string())),
        ]
    );
    assert_eq!(
        search("bott jitt"),
        [("codex:first".to_string(), Some("first:a".to_string()))]
    );
    assert!(search("bottom scrolling").is_empty());
    assert_eq!(
        search("抖动"),
        [("codex:first".to_string(), Some("first:b".to_string()))]
    );
    assert!(search("\"bottom timeline\"").is_empty());
    seed_titles(&index);
    let interactive = SearchScope {
        interactive: true,
        post_filter: false,
        ..EVERYTHING
    };
    assert_title_preview(&index, interactive);
    assert_title_ranking(&index, interactive);
    assert!(!search("\"nas\"").iter().any(|(id, _)| id == "codex:prefix"));
}

fn searchable(native: &str, title: &str, updated: i64) -> ThreadSummary {
    crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: native.into(),
            title: title.into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: updated,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    )
}

fn message(item: &str, text: &str) -> IndexedMessage {
    IndexedMessage {
        item_id: item.into(),
        text: text.into(),
    }
}

fn seed_prefixes(index: &Index) {
    let first = searchable("first", "Unrelated title", 10);
    index
        .index(
            &first,
            Some("m"),
            &Projection {
                messages: vec![
                    message("first:a", "The timeline jitters at the bottom"),
                    message("first:b", "滚动条在抖动"),
                ],
                ..Projection::default()
            },
            &first.title,
        )
        .unwrap();
    let second = searchable("second", "Timeline notes", 20);
    index
        .index(
            &second,
            Some("m"),
            &Projection {
                messages: vec![message("second:a", "Nothing about scrolling timelines")],
                ..Projection::default()
            },
            &second.title,
        )
        .unwrap();
}

fn seed_titles(index: &Index) {
    // The concrete title must outrank newer conversations that repeat the
    // word in a log. Keep the original body target even on a title hit.
    for (id, title, body, updated) in [
        ("setup", "nas的设置", "配置 NAS 服务器", 1),
        ("noise", "Check CI", &"NAS ".repeat(40)[..], i64::MAX / 2),
        ("exact", "NAS", "Other", 1),
        ("prefix", "nasty", "Other", 100),
        ("inside", "配置 NAS 服务器", "Other", 1),
    ] {
        let t = searchable(id, title, updated);
        index
            .index(
                &t,
                Some("m"),
                &Projection {
                    messages: vec![message(id, body)],
                    ..Projection::default()
                },
                title,
            )
            .unwrap();
    }
}

fn assert_title_preview(index: &Index, interactive: SearchScope<'_>) {
    let preview = index
        .search(
            "Nas",
            5,
            "{}",
            SearchScope {
                titles_only: true,
                ..interactive
            },
            |_| true,
        )
        .unwrap();
    assert_eq!(preview.len(), 4);
    assert_eq!(preview[0].thread.native_id, "exact");
    assert!(
        preview
            .iter()
            .all(|h| h.item_id.is_none() && h.snippet.contains("<mark>"))
    );
    let page = index.search("Nas", 1, "{}", interactive, |_| true).unwrap();
    assert_eq!(page.len(), 1);
    {
        let cache = index.2.as_ref().unwrap().results.lock().unwrap();
        let ranked = &cache.recent.front().unwrap().hits;
        assert_eq!(ranked.len(), 5);
        assert!(ranked[1..].iter().all(|hit| hit.snippet.is_empty()));
    }
}

fn assert_title_ranking(index: &Index, interactive: SearchScope<'_>) {
    let hits = index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| h.thread.native_id.as_str())
            .collect::<Vec<_>>(),
        ["exact", "setup", "inside", "prefix", "noise"]
    );
    assert_eq!(
        index
            .search("Nas", 5, "{}", EVERYTHING, |t| t.native_id != "exact")
            .unwrap()[0]
            .thread
            .native_id,
        "setup"
    );
    assert_eq!(
        index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap()[0]
            .thread
            .native_id,
        "exact"
    );
    index.rename("codex:exact", "Other title").unwrap();
    assert_eq!(
        index.search("Nas", 5, "{}", EVERYTHING, |_| true).unwrap()[0]
            .thread
            .native_id,
        "setup"
    );
    assert_eq!(hits[0].item_id, None);
    assert!(hits.iter().all(|h| h.snippet.contains("<mark>")));
    let preview = index
        .search(
            "Nas",
            5,
            "{}",
            SearchScope {
                titles_only: true,
                ..interactive
            },
            |_| true,
        )
        .unwrap();
    assert_eq!(preview.len(), 3);
    assert!(preview.iter().all(|h| h.thread.native_id != "exact"));
    assert_eq!(hits[1].item_id.as_deref(), Some("setup"));
    assert!(hits[1].snippet.contains("<mark>NAS</mark>"));
    assert_eq!(
        index
            .search("nas", 1, "{}", EVERYTHING, |t| t.native_id != "exact")
            .unwrap()[0]
            .thread
            .native_id,
        "setup"
    );
}

#[test]
fn reindexing_unchanged_calls_keeps_links_without_relinking_children() {
    let index = Index::temporary();
    let (parent, child) = linked_pair();
    index.mark(&child, None, "child-mark", "child").unwrap();
    let call = spawn_call();
    let reindex = |mark: &str, calls: Vec<Call>| {
        let projection = Projection {
            calls,
            ..Projection::default()
        };
        index
            .index(&parent, Some(mark), &projection, "parent")
            .unwrap()
    };
    reindex("p1", vec![call.clone()]);
    assert_eq!(
        link_ids(&index),
        [("codex:child".into(), "codex:parent".into())]
    );

    let changes = reindex("p2", vec![call.clone()]);
    assert!(
        changes
            .upserted
            .iter()
            .all(|thread| thread.id != "codex:child")
    );
    assert_eq!(
        link_ids(&index),
        [("codex:child".into(), "codex:parent".into())]
    );
    // Proof that unchanged calls skip the children: a link removed behind the index's back
    // stays removed, where relinking would have restored it.
    index
        .0
        .lock()
        .unwrap()
        .execute("DELETE FROM links", [])
        .unwrap();
    reindex("p3", vec![call]);
    assert!(link_ids(&index).is_empty());
    index.mark(&child, None, "child-mark-2", "child").unwrap();
    assert_eq!(
        link_ids(&index),
        [("codex:child".into(), "codex:parent".into())]
    );

    let changes = reindex("p4", Vec::new());
    assert!(
        changes
            .upserted
            .iter()
            .any(|thread| thread.id == "codex:child")
    );
    assert!(link_ids(&index).is_empty());
}

fn linked_pair() -> (ThreadSummary, ThreadSummary) {
    let make = |native: &str, source: ThreadSource, created: i64| {
        crate::service::summary(
            "codex",
            arco_agent_api::SessionRecord {
                native_id: native.into(),
                title: native.into(),
                preview: None,
                cwd: None,
                created_at: Some(created),
                updated_at: created,
                source,
                origin: None,
                model: None,
                resumable: true,
                parent_native_id: None,
                internal: false,
            },
        )
    };
    let parent = make("parent", ThreadSource::Cli, 10);
    let child = make("child", ThreadSource::Exec, 20);
    (parent, child)
}

fn spawn_call() -> Call {
    serde_json::from_value(serde_json::json!({
        "id": "spawn", "targets": ["codex"], "ids": ["child"],
        "command": "codex exec", "cwd": null, "start": 15, "end": null
    }))
    .unwrap()
}

fn link_ids(index: &Index) -> Vec<(String, String)> {
    index
        .links()
        .unwrap()
        .into_iter()
        .map(|(child, link)| (child, link.thread_id))
        .collect::<Vec<_>>()
}
