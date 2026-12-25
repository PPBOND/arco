use super::*;
fn summary(id: &str, status: ThreadStatus) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"agentId":"codex","nativeId":id,"title":id,"updatedAt":1,"source":"cli","status":status,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
}
#[test]
fn project_and_child_queries_keep_their_own_cursor_and_scope() {
    let project = params(
        &Scope::Project("C:/work".into()),
        Some("project-next".into()),
        &json!({}),
    );
    assert_eq!(project.project_path.as_deref(), Some("C:/work"));
    assert_eq!(project.cursor.as_deref(), Some("project-next"));
    assert_eq!(project.include_children, Some(false));
    let child = params(
        &Scope::Children("parent".into()),
        Some("child-next".into()),
        &json!({}),
    );
    assert_eq!(child.parent_id.as_deref(), Some("parent"));
    assert_eq!(child.cursor.as_deref(), Some("child-next"));
    assert_eq!(child.include_children, Some(true));
}
#[test]
fn an_old_catalogue_page_cannot_replace_live_metadata_or_restore_a_removal() {
    let mut app = Conversation::default();
    app.upsert(vec![
        summary("changed", ThreadStatus::Running),
        summary("removed", ThreadStatus::Idle),
    ]);
    let started = app.product.catalogue.clock;
    let mut current = summary("changed", ThreadStatus::AwaitingInput);
    current.title = "Current title".into();
    app.upsert(vec![current]);
    app.remove_threads(vec!["removed".into()]);
    app.upsert_page(
        vec![
            summary("changed", ThreadStatus::Idle),
            summary("removed", ThreadStatus::Idle),
        ],
        started,
    );
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(app.catalog[0].title, "Current title");
    assert_eq!(app.catalog[0].status, ThreadStatus::AwaitingInput);
}
#[test]
fn first_page_refresh_retains_an_older_active_root() {
    let mut app = Conversation::default();
    app.upsert(vec![
        summary("old-active", ThreadStatus::Running),
        summary("old-idle", ThreadStatus::Idle),
    ]);
    let started = app.product.catalogue.clock;
    app.reset_catalogue(vec![summary("recent", ThreadStatus::Idle)], started);
    assert!(app.product.catalogue.ids.contains_key("old-active"));
    assert!(!app.product.catalogue.ids.contains_key("old-idle"));
    assert!(app.product.catalogue.ids.contains_key("recent"));
}
#[test]
fn an_old_active_snapshot_cannot_override_a_change_or_removal() {
    let mut app = Conversation::default();
    app.upsert(vec![
        summary("changed", ThreadStatus::Running),
        summary("removed", ThreadStatus::Running),
    ]);
    app.refresh_active();
    let request = app.product.next;
    let mut current = summary("changed", ThreadStatus::Idle);
    current.title = "Current".into();
    app.upsert(vec![current]);
    app.remove_threads(vec!["removed".into()]);
    app.receive_reply(request,json!({"threads":[summary("changed",ThreadStatus::Running),summary("removed",ThreadStatus::Running)],"nextCursor":null}));
    assert_eq!(app.catalog.len(), 1);
    assert_eq!(app.catalog[0].title, "Current");
    assert_eq!(app.catalog[0].status, ThreadStatus::Idle);
}
#[test]
fn rebuilt_project_pages_do_not_reuse_request_identity() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let scope = Scope::Project("C:/work".into());
    app.load_page(scope.clone(), false);
    let old = app.product.next;
    app.product.catalogue.pages.clear();
    app.load_page(scope.clone(), false);
    let new = app.product.next;
    assert_ne!(old, new);
    app.receive_reply(new, json!({"threads":[],"nextCursor":"new"}));
    app.receive_reply(old, json!({"threads":[],"nextCursor":"old"}));
    assert_eq!(
        app.product.catalogue.pages[&scope].cursor.as_deref(),
        Some("new")
    );
    assert!(!app.product.catalogue.pages[&scope].pending());
}
#[test]
fn persisted_unread_completion_is_looked_up_by_id_even_beyond_the_catalogue() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.product.catalogue.loaded = true;
    app.product.prefs = json!({"unreadCompleted":{"older":true,"unindexed":true}});
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.restore_unread();
    let crate::backend::Command::Rpc(id, "threads.lookup", params) = commands.try_recv().unwrap()
    else {
        panic!("expected a direct thread lookup")
    };
    assert_eq!(params["threadIds"].as_array().unwrap().len(), 2);
    app.receive_reply(
        id,
        json!({"threads":[summary("older",ThreadStatus::Idle)],"nextCursor":null}),
    );
    assert!(app.product.catalogue.ids.contains_key("older"));
    assert_eq!(app.product.prefs["unreadCompleted"]["older"], true);
    assert_eq!(app.product.prefs["unreadCompleted"]["unindexed"], true);
}
#[test]
fn an_unread_child_is_still_unread_after_a_restart() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.product.catalogue.loaded = true;
    app.product.prefs = json!({"unreadCompleted":{"own":true,"inside":true}});
    app.restore_unread();
    let child = |id: &str, delegated| {
        let mut child = summary(id, ThreadStatus::Idle);
        child.parent = Some(arco_proto::ThreadParent {
            delegated,
            ..arco_proto::ThreadParent::delegated("parent".into())
        });
        child
    };
    let request = app.product.next;
    // The second one ran inside of the session of its parent.
    let found = [child("own", true), child("inside", false)];
    app.receive_reply(request, json!({"threads":found,"nextCursor":null}));
    assert!(app.product.catalogue.ids.contains_key("own"));
    assert_eq!(app.product.prefs["unreadCompleted"], json!({"own":true}));
}
#[test]
fn unread_lookup_requests_one_bounded_batch_at_a_time() {
    use arco_proto::rpc::THREAD_LOOKUP_LIMIT;
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.product.catalogue.loaded = true;
    app.product.prefs["unreadCompleted"] = serde_json::Value::Object(
        (0..=THREAD_LOOKUP_LIMIT)
            .map(|n| (format!("u{n}"), json!(true)))
            .collect(),
    );
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.restore_unread();
    let mut seen = HashSet::new();
    for expected in [THREAD_LOOKUP_LIMIT, 1] {
        let crate::backend::Command::Rpc(id, "threads.lookup", params) =
            commands.try_recv().unwrap()
        else {
            panic!("expected lookup")
        };
        assert!(commands.try_recv().is_err());
        let ids = params["threadIds"].as_array().unwrap();
        assert_eq!(ids.len(), expected);
        for id in ids {
            assert!(seen.insert(id.as_str().unwrap().to_owned()));
        }
        app.receive_reply(id, json!({"threads":[],"nextCursor":null}));
    }
    assert_eq!(seen.len(), THREAD_LOOKUP_LIMIT + 1);
}
#[test]
fn a_late_unread_scan_cannot_clear_a_newer_completion() {
    for archived_snapshot in [true, false] {
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.connected = true;
        app.product.catalogue.loaded = true;
        app.product.prefs = json!({"unreadCompleted":{"thread":true}});
        app.restore_unread();
        let request = app.product.next;
        let current = summary("thread", ThreadStatus::Idle);
        app.upsert(vec![current]);
        let mut old = summary("thread", ThreadStatus::Idle);
        old.archived = true;
        app.receive_reply(
            request,
            json!({"threads":if archived_snapshot{vec![old]}else{vec![]},"nextCursor":null}),
        );
        assert_eq!(app.product.prefs["unreadCompleted"]["thread"], true);
        assert!(!app.catalog[0].archived);
    }
}
#[test]
fn initial_catalogue_waits_for_persisted_filters_without_index_events() {
    let mut app = Conversation::default();
    app.refresh();
    assert!(!app.catalog_pending);
    app.fetch("prefs.get", json!({}), "prefs");
    let id = app.product.next;
    app.receive_reply(id,json!({"prefs":{"filters":{"showInternal":true,"sources":["exec"],"agentIds":["b","a","b"]}}}));
    assert!(app.catalog_pending);
    let query = root_params(&app.product.prefs, None);
    assert_eq!(query.include_internal, Some(true));
    assert_eq!(query.sources, Some(vec![arco_proto::ThreadSource::Exec]));
    assert_eq!(query.agent_ids, Some(vec!["a".into(), "b".into()]));
}

#[test]
fn resync_replaces_loaded_pages_together_and_failed_paging_drains_a_filter_change() {
    use crate::backend::{Backend, Command, Update};
    let mut app = Conversation::default();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.ready = true;
    app.product.connected = true;
    let page = |id: &str, cursor: &str, reset| {
        Update::More(
            vec![summary(id, ThreadStatus::Idle)],
            Some(cursor.into()),
            reset,
        )
    };
    app.refresh();
    assert!(matches!(commands.try_recv(), Ok(Command::Catalog(_))));
    app.update_model(page("first", "a", true));
    app.more_catalogue();
    assert!(matches!(commands.try_recv(), Ok(Command::More(_))));
    app.update_model(page("second", "b", false));
    app.refresh();
    assert!(matches!(commands.try_recv(), Ok(Command::Catalog(_))));
    app.update_model(page("new", "c", true));
    assert!(matches!(commands.try_recv(), Ok(Command::Catalog(q)) if q["cursor"] == "c"));
    assert!(app.product.catalogue.ids.contains_key("second"));
    app.update_model(page("second", "d", true));
    assert!(!app.product.catalogue.ids.contains_key("first"));
    assert_eq!(app.product.catalogue.cursor.as_deref(), Some("d"));
    app.more_catalogue();
    assert!(matches!(commands.try_recv(), Ok(Command::More(q)) if q["cursor"] == "d"));
    app.product.prefs = json!({"filters":{"agentIds":["other"]}});
    app.refresh();
    app.update_model(Update::Failed("busy".into()));
    assert!(
        matches!(commands.try_recv(), Ok(Command::Catalog(q)) if q["agentIds"][0] == "other" && q["cursor"].is_null())
    );
    assert!(app.product.catalogue.cursor.is_none());
    app.update_model(page("filtered", "e", true));
    assert!(!app.catalog_pending && commands.try_recv().is_err());
}

#[test]
fn full_project_window_queues_the_click_once_and_drains_after_failure() {
    let mut app = Conversation::default();
    app.product.connected = true;
    for path in ["a", "b", "c", "d", "e", "e"] {
        app.load_project_group(path);
    }
    assert_eq!(app.product.next, 4);
    assert_eq!(app.product.catalogue.project_queue.len(), 1);
    app.reject_reply(1, "busy".into(), "busy".into());
    assert_eq!(app.product.next, 5);
    assert_eq!(
        app.product.catalogue.pages[&Scope::Project("e".into())].status,
        PageStatus::Loading(5)
    );
    assert!(app.product.catalogue.project_queue.is_empty());
}

#[test]
fn refresh_preserves_inflight_and_queued_reads_but_filter_changes_discard_both() {
    let mut app = Conversation::default();
    app.product.connected = true;
    for path in ["a", "b", "c", "d", "e"] {
        app.load_project_group(path);
    }
    app.reset_catalogue(vec![], 0);
    assert_eq!(app.product.catalogue.project_queue.len(), 1);
    app.receive_reply(
        1,
        json!({"threads":[summary("older", ThreadStatus::Idle)],"nextCursor":null}),
    );
    assert!(app.product.catalogue.ids.contains_key("older"));
    assert_eq!(app.product.next, 5);
    app.load_project_group("f");
    app.product.prefs = json!({"filters":{"agentIds":["other"]}});
    app.reset_catalogue(vec![], app.product.catalogue.clock);
    app.receive_reply(
        2,
        json!({"threads":[summary("stale", ThreadStatus::Idle)],"nextCursor":null}),
    );
    assert!(app.product.catalogue.pages.is_empty());
    assert!(app.product.catalogue.project_queue.is_empty());
    assert!(app.catalog.is_empty());
}

#[test]
fn global_refresh_keeps_project_depth_until_a_filter_change() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    app.load_project_group("a");
    let mut older = summary("older", ThreadStatus::Idle);
    older.cwd = Some("a".into());
    app.receive_reply(
        app.product.next,
        json!({"threads":[older],"nextCursor":"next"}),
    );
    app.reset_catalogue(vec![], app.product.catalogue.clock);
    assert!(app.product.catalogue.ids.contains_key("older"));
    app.load_project_group("a");
    let stale = app.product.next;
    app.product.prefs = json!({"filters":{"agentIds":["other"]}});
    app.refresh();
    app.receive_reply(
        stale,
        json!({"threads":[summary("stale",ThreadStatus::Idle)],"nextCursor":null}),
    );
    assert!(!app.product.catalogue.ids.contains_key("stale"));
    assert!(app.product.catalogue.pages.is_empty());
}

#[test]
fn resync_rechecks_exhausted_projects_and_preserves_queued_depth() {
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.connected = true;
    let scope = Scope::Project("a".into());
    app.load_project_group("a");
    let mut old = summary("gone", ThreadStatus::Idle);
    old.cwd = Some("a".into());
    app.receive_reply(app.product.next, json!({"threads":[old],"nextCursor":null}));
    assert!(app.product.catalogue.pages[&scope].exhausted());
    app.refresh_project_pages();
    assert!(app.product.catalogue.ids.contains_key("gone"));
    let mut first = summary("first", ThreadStatus::Idle);
    first.cwd = Some("a".into());
    app.receive_reply(
        app.product.next,
        json!({"threads":[first],"nextCursor":"next"}),
    );
    assert!(!app.product.catalogue.ids.contains_key("gone"));
    app.product.catalogue.pages.get_mut(&scope).unwrap().status = PageStatus::Queued;
    app.refresh_project_pages();
    let read = app.product.next;
    app.receive_reply(read, json!({"threads":[first],"nextCursor":"new"}));
    assert_eq!(app.product.next, read + 1);
    app.receive_reply(
        read + 1,
        json!({"threads":[summary("second",ThreadStatus::Idle)],"nextCursor":null}),
    );
    assert_eq!(app.product.catalogue.pages[&scope].depth, 2);
    assert!(app.product.catalogue.ids.contains_key("second"));
}

#[test]
fn disconnected_project_and_history_clicks_are_safe_to_retry() {
    let mut app = Conversation::default();
    app.product.catalogue.cursor = Some("older".into());
    app.load_project_group("a");
    app.more_catalogue();
    assert!(!app.catalog_pending && app.product.catalogue.pages.is_empty());
    app.product.connected = true;
    app.load_project_group("a");
    app.more_catalogue();
    assert!(
        app.catalog_pending && app.product.catalogue.pages[&Scope::Project("a".into())].pending()
    );
    app.receive_reply(1, json!({"bad":"reply"}));
    assert!(app.product.catalogue.pages[&Scope::Project("a".into())].failed());
    app.load_project_group("a");
    assert_eq!(app.product.next, 2);
}

#[test]
fn duplicate_project_pages_advance_and_stop_on_a_repeated_cursor() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let known = summary("known", ThreadStatus::Idle);
    app.upsert(vec![known.clone()]);
    let scope = Scope::Project("C:/repo".into());
    app.load_project_group("C:/repo");
    let reply = json!({"threads":[known],"nextCursor":"older"});
    app.receive_reply(1, reply.clone());
    assert_eq!(app.product.next, 2);
    assert!(app.product.catalogue.pages[&scope].pending());
    app.receive_reply(2, reply);
    assert_eq!(app.product.next, 2);
    let page = &app.product.catalogue.pages[&scope];
    assert!(!page.pending() && page.cursor.is_none());
    assert_eq!(app.catalog.len(), 1);
}

#[test]
fn project_load_includes_subfolders_and_skips_pinned_or_hidden_siblings() {
    let mut app = Conversation::default();
    app.product.connected = true;
    let items = ["C:/repo", "C:/repo/src", "C:/repo/tools", "C:/repo/docs"];
    app.product.catalogue.projects = items
        .iter()
        .enumerate()
        .map(|(i, path)| {
            serde_json::from_value(json!({
                "path":path,"name":path,"exists":true,"added":true,"pinned":i==2,"hidden":i==3,
                "threadCount":1,"rootThreadCount":1,"lastActivityAt":1,"lastRootActivityAt":1
            }))
            .unwrap()
        })
        .collect();
    for folder in &items[1..] {
        app.product.worktrees.cache.replace(
            folder,
            0,
            arco_proto::rpc::WorktreesResult {
                is_repo: true,
                main_root: Some(items[0].into()),
                worktrees: vec![arco_proto::rpc::WorktreeInfo {
                    path: items[0].into(),
                    branch: Some("main".into()),
                    head: None,
                    is_main: true,
                    is_current: true,
                    detached: false,
                }],
            },
        );
    }
    app.load_project_group(items[0]);
    assert_eq!(app.product.catalogue.pages.len(), 2);
    assert!(
        app.product
            .catalogue
            .pages
            .contains_key(&Scope::Project(items[1].into()))
    );
}
