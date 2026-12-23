use super::*;
use arco_proto::{LinkConfidence, Project, ThreadParent};
use serde_json::json;
fn thread(id: &str, cwd: Option<&str>, at: i64) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"agentId":"a","nativeId":id,"title":id,"cwd":cwd,"updatedAt":at,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
}
fn project(path: &str, count: u32, at: i64) -> Project {
    Project {
        path: path.into(),
        name: path.rsplit('/').next().unwrap_or(path).into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: count,
        root_thread_count: count,
        last_activity_at: Some(at),
        last_root_activity_at: Some(at),
    }
}
fn has(rows: &[Row], id: &str, slot: u8) -> bool {
    rows.iter()
        .any(|row| matches!(row,Row::Thread(thread,_,at,_,_) if thread.id==id&&*at==slot))
}

#[test]
fn prefetched_last_page_removes_the_global_paging_control() {
    use crate::backend::Update;
    let mut app = Conversation::default();
    let known = thread("known", None, 1);
    app.update_model(Update::More(vec![known.clone()], Some("next".into()), true));
    app.rebuild_sidebar();
    assert!(matches!(
        app.product.sidebar.rows.last(),
        Some(Row::LoadOlder)
    ));
    app.product.catalogue.started = app.product.catalogue.clock;
    app.update_model(Update::More(vec![known], None, false));
    assert_eq!(app.product.catalogue.history_added, Some(0));
    app.rebuild_sidebar();
    assert!(
        !app.product
            .sidebar
            .rows
            .iter()
            .any(|r| matches!(r, Row::LoadOlder))
    );
}

#[test]
fn global_history_counts_insertions_and_stops_on_a_repeated_cursor() {
    use crate::backend::Update;
    let mut app = Conversation::default();
    app.product.catalogue.cursor = Some("same".into());
    app.update_model(Update::More(
        vec![thread("new", None, 1)],
        Some("same".into()),
        false,
    ));
    assert_eq!(app.product.catalogue.history_added, Some(1));
    assert!(app.product.catalogue.cursor.is_none());
}

#[test]
fn reset_invalidates_removed_rows_and_project_pages_even_with_unchanged_summaries() {
    use crate::backend::Update;
    let mut app = Conversation::default();
    let keep = thread("keep", None, 2);
    app.upsert(vec![thread("gone", None, 1), keep.clone()]);
    app.selected = keep.id.clone();
    app.rebuild_sidebar();
    assert!(has(&app.product.sidebar.rows, "gone", 3));
    app.product.catalogue.started = app.product.catalogue.clock;
    app.update_model(Update::More(vec![keep.clone()], None, true));
    app.rebuild_sidebar();
    assert!(!has(&app.product.sidebar.rows, "gone", 3));
    assert_eq!(app.product.catalogue.ids["keep"], 0);
    assert!(!app.product.sidebar.peers.contains(&1));

    app.product.catalogue.started = app.product.catalogue.clock;
    app.update_model(Update::More(vec![keep.clone()], None, true));
    assert!(!app.product.sidebar.dirty);
    app.product
        .catalogue
        .pages
        .insert(Scope::Project("C:/work".into()), Default::default());
    app.update_model(Update::More(vec![keep], None, true));
    assert!(app.product.sidebar.dirty);
}
#[test]
fn marks_rank_input_before_failure_running_and_unread_and_collapsed_projects_carry_the_first() {
    let now = 30 * DAY;
    let prefs = json!({"unreadCompleted":{"unread":true,"running":true}});
    let mut running = thread("running", Some("C:/work"), now);
    running.status = ThreadStatus::Running;
    let mut failed = thread("failed", Some("C:/work"), now);
    failed.status = ThreadStatus::Error;
    let mut seen = failed.clone();
    seen.id = "seen".into();
    failed.unseen_failure_id = Some("turn".into());
    let mut input = thread("input", Some("C:/work"), now);
    input.status = ThreadStatus::AwaitingInput;
    let unread = thread("unread", Some("C:/work"), now);
    assert_eq!(mark(&running, &prefs), Some(Mark::Running));
    assert_eq!(mark(&failed, &prefs), Some(Mark::Error));
    assert_eq!(mark(&seen, &prefs), None);
    assert_eq!(mark(&input, &prefs), Some(Mark::Input));
    assert_eq!(mark(&unread, &prefs), Some(Mark::Unread));
    assert_eq!(mark(&thread("idle", None, now), &prefs), None);
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":false}});
    app.product.catalogue.projects = vec![project("C:/work", 2, now)];
    app.upsert(vec![running, failed]);
    let (rows, _) = build(&app, now);
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::Project(path, _, false, _, Some(Mark::Error), running)
            if path == "C:/work" && running.unlisted == ["running"]
    )));
}
#[test]
fn search_results_name_their_project_and_age_without_a_path() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en"});
    let mut named = project("C:/Work/repo", 1, now);
    named.name = "Repo".into();
    app.product.catalogue.projects = vec![named];
    let known = thread("known", Some("c:\\work\\repo\\"), now - DAY);
    assert_eq!(app.search_meta(&known, now), "Repo · 1d");
    let unknown = thread("unknown", Some("D:/other/app/"), 0);
    assert_eq!(app.search_meta(&unknown, now), "app");
    assert_eq!(app.search_meta(&thread("bare", None, 0), now), "");
}
#[test]
fn replacing_projects_invalidates_paths_names_and_positions_together() {
    let mut app = Conversation::default();
    let mut first = project("C:/Work/One", 1, 1);
    first.name = "Original".into();
    let duplicate = project("c:/work/one/", 1, 1);
    app.replace_projects(vec![first, duplicate, project("D:/old", 1, 1)]);
    let known = thread("t", Some(r"\\?\C:\work\ONE\"), 0);
    assert_eq!(app.search_meta(&known, 0), "Original");
    app.product.sidebar.dirty = false;
    let mut renamed = project("C:/Work/One", 1, 1);
    renamed.name = "Renamed".into();
    app.replace_projects(vec![project("D:/new", 1, 1), renamed]);
    assert!(app.product.sidebar.dirty);
    assert_eq!(app.search_meta(&known, 0), "Renamed");
    assert!(app.project_by_key("d:/old").is_none());
    assert_eq!(app.project_by_key("d:/new").unwrap().name, "new");
    app.replace_projects(Vec::new());
    assert_eq!(app.search_meta(&known, 0), "ONE");
}
#[test]
fn project_nesting_is_attached_to_each_displayed_row_instead_of_its_cwd() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":true},"sidebarGroupsOpen":{"missing":true}});
    app.product.catalogue.projects = vec![project("C:/work", 12, now)];
    let mut active = thread("active", Some("C:/work"), now);
    active.status = ThreadStatus::Running;
    let mut pinned = thread("pinned", Some("C:/work"), now);
    pinned.pinned = true;
    let mut parent = thread("parent", Some("C:/work"), now);
    parent.child_count = 2;
    let mut child = thread("child", Some("C:/work"), now);
    child.parent = Some(ThreadParent {
        delegated: false,
        thread_id: "parent".into(),
        call_id: None,
        confidence: LinkConfidence::Exact,
    });
    app.upsert(vec![
        active,
        pinned,
        parent,
        child,
        thread("quick", None, now),
        thread("ungrouped", Some("C:/outside"), now),
    ]);
    app.upsert(
        (0..6)
            .map(|id| thread(&format!("older-{id}"), Some("C:/work"), now - id - 1))
            .collect(),
    );
    app.product.sidebar.children_open.insert("parent".into());
    let (rows, _) = build(&app, now);
    let nested = |id: &str, slot: u8| {
        rows.iter().find_map(|row| match row {
            Row::Thread(thread, depth, at, _, nested) if thread.id == id && *at == slot => {
                Some((*depth, *nested))
            }
            _ => None,
        })
    };
    assert_eq!(nested("active", 0), Some((0, false)));
    assert_eq!(nested("active", 2), Some((0, true)));
    assert_eq!(nested("pinned", 1), Some((0, false)));
    assert_eq!(nested("pinned", 2), Some((0, true)));
    assert_eq!(nested("parent", 2), Some((0, true)));
    assert_eq!(nested("child", 2), Some((1, true)));
    assert_eq!(nested("quick", 3), Some((0, false)));
    assert_eq!(nested("ungrouped", 2), Some((0, false)));
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::More(path, _, true, Some(_)) if path == "C:/work"))
    );
    assert!(!rows.iter().any(
        |row| matches!(row, Row::Remote(Scope::Project(path), _, _, true) if path == "C:/work")
    ));
    assert!(rows.iter().any(
        |row| matches!(row, Row::Remote(Scope::Children(path), _, _, true) if path == "parent")
    ));
}
#[test]
fn an_active_root_beyond_the_history_page_remains_visible() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en"});
    app.product.catalogue.projects = vec![project("C:/work", 1000, now)];
    let mut active = thread("old-active", Some("C:/work"), 1);
    active.status = ThreadStatus::Running;
    app.refresh_active();
    app.receive_reply(
        app.product.next,
        json!({"threads":[active],"nextCursor":null}),
    );
    app.update_model(crate::backend::Update::More(
        (0..500)
            .map(|id| thread(&format!("recent-{id}"), Some("C:/work"), now - id))
            .collect(),
        Some("next".into()),
        true,
    ));
    let (rows, _) = build(&app, now);
    assert!(has(&rows, "old-active", 0));
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::More(_, _, true, Some(_)) | Row::Remote(Scope::Project(_), _, _, _)
    )));
}
#[test]
fn scope_order_activity_and_disabled_history_affect_actual_rows() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en"});
    app.product.catalogue.projects = vec![project("C:/work", 1, now), project("C:/old", 1, 1)];
    app.upsert(vec![
        thread("project", Some("C:/work"), now),
        thread("old", Some("C:/old"), 1),
        thread("quick", None, now),
    ]);
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Section(key,_,_,_) if key=="older"))
    );
    let projects = rows
        .iter()
        .position(|row| matches!(row,Row::Heading(label) if label=="Projects"))
        .unwrap();
    let quick = rows
        .iter()
        .position(|row| matches!(row,Row::Heading(label) if label=="Quick chats"))
        .unwrap();
    assert!(projects < quick);
    app.product.prefs["sidebarOrder"] = json!("quickChats");
    app.product.prefs["sidebarActivityDays"] = json!(0);
    let (rows, _) = build(&app, now);
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row,Row::Section(key,_,_,_) if key=="older"))
    );
    assert!(matches!(&rows[0],Row::Heading(label) if label=="Quick chats"));
    app.product.settings = json!({"agents":{"a":{"enabled":false}}});
    let (rows, _) = build(&app, now);
    assert!(!has(&rows, "project", 2));
    app.product.prefs["filters"] = json!({"agentIds":["a"]});
    let (rows, _) = build(&app, now);
    assert!(has(&rows, "project", 2));
}
#[test]
fn logical_sidebar_keeps_one_root_across_a_b_a_and_rejects_stale_routes() {
    let mut app = Conversation::default();
    let now = 30 * DAY;
    app.product.catalogue.projects = vec![project("C:/work", 2, now)];
    app.upsert(vec![
        thread("a", Some("C:/work"), now - 1),
        thread("b", Some("C:/work"), now),
    ]);
    let binding = |active: &str, revision| arco_proto::conversation::Binding {
        root: "a".into(),
        active: active.into(),
        revision,
        members: vec!["a".into(), "b".into()],
    };
    app.product.continuity.logical.apply(binding("b", 1));
    let (rows, _) = build(&app, now);
    assert!(has(&rows, "b", 2));
    assert!(!has(&rows, "a", 2));
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, Row::Remote(Scope::Project(_), ..)))
    );
    assert_eq!(app.product.continuity.logical.root("b"), "a");
    app.product.continuity.logical.apply(binding("a", 2));
    app.product.continuity.logical.apply(binding("b", 1));
    let (rows, _) = build(&app, now);
    assert!(has(&rows, "a", 2));
    assert!(!has(&rows, "b", 2));
}
#[test]
fn active_pinned_and_project_copies_have_distinct_row_keys() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![project("C:/work", 2, now)];
    let mut active = thread("active", Some("C:/work"), now);
    active.status = ThreadStatus::AwaitingInput;
    let mut pinned = thread("pinned", Some("C:/work"), now);
    pinned.pinned = true;
    app.upsert(vec![active, pinned]);
    let (rows, _) = build(&app, now);
    assert!(has(&rows, "active", 0));
    assert!(has(&rows, "active", 2));
    assert!(has(&rows, "pinned", 1));
    assert!(has(&rows, "pinned", 2));
    let keys: HashSet<_> = rows.iter().map(Row::key).collect();
    assert_eq!(keys.len(), rows.len());
}
#[test]
fn older_children_are_nested_and_offer_the_remaining_page() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![project("C:/work", 1, now)];
    let mut parent = thread("parent", Some("C:/work"), now);
    parent.child_count = 250;
    let mut child = thread("old-child", Some("C:/work"), 1);
    child.parent = Some(ThreadParent {
        delegated: false,
        thread_id: "parent".into(),
        call_id: None,
        confidence: LinkConfidence::Exact,
    });
    app.upsert(vec![parent, child]);
    app.product.sidebar.children_open.insert("parent".into());
    app.product.connected = true;
    app.load_page(Scope::Children("parent".into()), true);
    assert!(build(&app, now).0.iter().any(|row| matches!(row, Row::Remote(Scope::Children(id), info, ..) if id=="parent" && info.pending)));
    app.product.catalogue.pages.insert(
        Scope::Children("parent".into()),
        crate::catalogue::Page {
            status: crate::catalogue::PageStatus::Ready,
            cursor: Some("next".into()),
            ..Default::default()
        },
    );
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Thread(thread,1,2,_,true) if thread.id=="old-child"))
    );
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Remote(Scope::Children(id),_,2,true) if id=="parent"))
    );
}
#[test]
fn quick_chat_and_temporary_paths_keep_the_original_classification() {
    assert!(quick("C:/Users/a/Documents/Codex/2026-12-08/work", "", ""));
    assert!(quick("C:/Users/a/.codex/worktrees/abc", "", ""));
    assert!(quick("C:/data/scratch/session", "", "c:/data"));
    assert!(!quick("C:/data/scratchpad", "", "c:/data"));
    assert!(temporary(r"\\?\C:\work\.orchestra\run"));
    assert_eq!(path_key(r"\\?\C:\WORK\"), "c:/work");
}
#[test]
fn summary_updates_reuse_all_copies_but_reorder_on_activity() {
    let mut app = Conversation::default();
    let path = "C:/work";
    app.product.catalogue.projects = vec![project(path, 2, 100)];
    app.product.prefs = json!({"sidebarActivityDays":0});
    let mut root = thread("root", Some(path), 100);
    root.pinned = true;
    app.upsert(vec![root.clone(), thread("peer", Some(path), 90)]);
    app.open("root".into());
    app.rebuild_sidebar();
    app.merge_summaries(vec![root.clone()]);
    assert!(!app.product.sidebar.dirty);
    root.title = "renamed".into();
    app.upsert(vec![root.clone()]);
    assert!(!app.product.sidebar.dirty);
    let copies: Vec<_> = app
        .product
        .sidebar
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Thread(t, ..) if t.id == "root" => Some(t.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(copies, ["renamed", "renamed"]);
    root.updated_at = 88;
    root.pinned = false;
    app.upsert(vec![root]);
    assert!(app.product.sidebar.dirty);
    app.rebuild_sidebar();
    assert!(!has(&app.product.sidebar.rows, "root", 1));
    assert!(
        app.product.sidebar.rows.iter().find_map(|r| match r {
            Row::Thread(t, ..) => Some(t.id.as_str()),
            _ => None,
        }) == Some("peer")
    );
}

#[path = "tests/placement.rs"]
mod placement;

#[test]
fn failed_initial_child_page_has_a_retry_and_does_not_claim_to_be_empty() {
    let mut app = Conversation::default();
    let now = 30 * DAY;
    app.product.connected = true;
    app.product.catalogue.projects = vec![project("C:/work", 1, now)];
    let mut parent = thread("parent", Some("C:/work"), now);
    parent.child_count = 2;
    app.upsert(vec![parent]);
    app.product.sidebar.children_open.insert("parent".into());
    let scope = Scope::Children("parent".into());
    app.load_page(scope.clone(), true);
    app.reject_reply(app.product.next, "busy".into(), "busy".into());
    let rows = build(&app, now).0;
    assert!(
        rows.iter()
            .any(|r| matches!(r,Row::Remote(s,p,_,_) if *s==scope && p.failed && !p.pending))
    );
    assert!(
        !rows
            .iter()
            .any(|r| matches!(r, Row::Empty(key,..) if key.starts_with("children:")))
    );
    app.load_page(scope.clone(), false);
    let id = app.product.next;
    app.receive_reply(id, json!({"threads":[],"nextCursor":null}));
    assert!(
        !build(&app, now)
            .0
            .iter()
            .any(|r| matches!(r,Row::Remote(s,..) if *s==scope))
    );
}

#[test]
fn collapsing_keeps_the_selected_tail_and_hides_the_middle() {
    let mut app = Conversation::default();
    let now = 30 * DAY;
    let path = "C:/work";
    app.product.catalogue.projects = vec![project(path, 31, now)];
    app.upsert(
        (1..=31)
            .map(|n| thread(&n.to_string(), Some(path), now - n))
            .collect(),
    );
    app.selected = "31".into();
    let rows = build(&app, now).0;
    assert!(has(&rows, "31", 2) && !has(&rows, "30", 2));
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::More(_, 26, true, None)))
    );
    app.product.sidebar.expanded.insert(path.into());
    assert!(has(&build(&app, now).0, "30", 2));
}
