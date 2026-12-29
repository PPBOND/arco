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

/// The parts of the sidebar with a row of this conversation.
fn parts(rows: &[Row], id: &str) -> Vec<u8> {
    let rows = rows.iter().filter_map(|row| match row {
        Row::Thread(thread, _, part, ..) if thread.id == id => Some(*part),
        _ => None,
    });
    rows.collect()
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
    // It has answered, and only a hook of the user still runs.
    let mut answered = running.clone();
    answered.after_answer = Some("Stop hook".into());
    assert_eq!(mark(&answered, &prefs), Some(Mark::Unread));
    assert_eq!(mark(&answered, &json!({})), None);
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":false}});
    app.product.catalogue.projects = vec![project("C:/work", 2, now)];
    app.upsert(vec![running, failed]);
    // The open conversation stays in its project.
    app.selected = "failed".into();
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
    assert_eq!(nested("active", 2), Some((0, true)));
    assert_eq!(nested("pinned", 1), Some((0, false)));
    assert_eq!(nested("parent", 2), Some((0, true)));
    assert_eq!(nested("child", 2), Some((1, true)));
    assert_eq!(nested("quick", 3), Some((0, false)));
    assert_eq!(nested("ungrouped", 2), Some((0, false)));
    assert!(
        rows.iter()
            .any(|row| matches!(row, Row::More(path, _, true, Some(_)) if path == "C:/work"))
    );
    assert!(!rows.iter().any(
        |row| matches!(row, Row::Remote(Scope::Project(path), _, _, true, 0) if path == "C:/work")
    ));
    assert!(rows.iter().any(
        |row| matches!(row, Row::Remote(Scope::Children(path), _, _, true, 1) if path == "parent")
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
    assert_eq!(parts(&rows, "old-active"), [part::PROJECT]);
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::More(_, _, true, Some(_)) | Row::Remote(Scope::Project(_), ..)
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
fn every_conversation_has_one_row() {
    let now = 30 * DAY;
    let work = Some("C:/work");
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":true},
        "unreadCompleted":{"finished":true,"pinned-finished":true,"quick-finished":true,
            "working-again":true}});
    app.product.catalogue.projects = vec![project("C:/work", 9, now)];
    let with = |id: &str, cwd: Option<&str>, change: &dyn Fn(&mut ThreadSummary)| {
        let mut thread = thread(id, cwd, now);
        change(&mut thread);
        thread
    };
    let status = |status| move |thread: &mut ThreadSummary| thread.status = status;
    let failed = |thread: &mut ThreadSummary| {
        thread.status = ThreadStatus::Error;
        thread.unseen_failure_id = Some("turn".into());
    };
    let pin = |thread: &mut ThreadSummary| thread.pinned = true;
    app.upsert(vec![
        with("works", work, &status(ThreadStatus::Running)),
        with("working-again", work, &status(ThreadStatus::Running)),
        with("quick-works", None, &status(ThreadStatus::Running)),
        with("asks", work, &status(ThreadStatus::AwaitingInput)),
        with("failed", work, &failed),
        with("finished", work, &|_| {}),
        with("quick-finished", None, &|_| {}),
        with("pinned", work, &pin),
        with("pinned-works", work, &|thread| {
            thread.pinned = true;
            thread.status = ThreadStatus::Running;
        }),
        with("pinned-finished", work, &pin),
        with("rests", work, &|_| {}),
        with("quick", None, &|_| {}),
    ]);
    let (rows, _) = build(&app, now);
    for (id, at) in [
        // What works turns where it belongs, and nowhere else.
        ("works", part::PROJECT),
        ("working-again", part::PROJECT),
        ("quick-works", part::QUICK),
        ("pinned-works", part::PINNED),
        ("asks", part::WAITING),
        ("failed", part::WAITING),
        ("finished", part::FINISHED),
        ("quick-finished", part::FINISHED),
        ("pinned-finished", part::FINISHED),
        ("pinned", part::PINNED),
        ("rests", part::PROJECT),
        ("quick", part::QUICK),
    ] {
        assert_eq!(parts(&rows, id), [at], "{id}");
    }
    let keys: HashSet<_> = rows.iter().map(Row::key).collect();
    assert_eq!(keys.len(), rows.len());
    let headings: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Heading(label) => Some(label.as_str()),
            _ => None,
        })
        .collect();
    let expected = ["Needs you", "Finished", "Pinned", "Projects", "Quick chats"];
    assert_eq!(headings, expected);
    // A row above the projects says where it belongs, and leaves the count of its project alone.
    let context = |id: &str| {
        rows.iter().find_map(|row| match row {
            Row::Thread(thread, .., context, _) if thread.id == id => context.as_deref(),
            _ => None,
        })
    };
    assert_eq!(context("asks"), Some("work"));
    assert_eq!(context("pinned"), Some("work"));
    assert_eq!(context("quick-finished"), Some("Quick chats"));
    assert_eq!(context("works"), None);
    assert!(rows.iter().any(|row| matches!(
        row,
        Row::Project(_, _, true, 9, Some(Mark::Running), running)
            if running.any && running.unlisted.is_empty()
    )));

    // Folded, the project stands for those at work that have no row elsewhere.
    app.product.prefs["projectExpanded"] = json!({"C:/work":false});
    let (rows, _) = build(&app, now);
    let Some(Row::Project(.., 9, Some(Mark::Running), running)) =
        rows.iter().find(|row| matches!(row, Row::Project(..)))
    else {
        panic!("no project");
    };
    assert_eq!(running.unlisted, ["works", "working-again"]);
}

/// Nothing moves under the pointer: what the user opens keeps its place until another conversation
/// is open or it works again.
#[test]
fn what_works_has_a_row_whatever_is_filtered_archived_or_hidden() {
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","sidebarActivityDays":0,"sidebarScope":"arco",
        "filters":{"agentIds":["claude"],"sources":["cli"]}});
    let mut hidden = project("C:/hidden", 2, 100);
    hidden.hidden = true;
    app.product.catalogue.projects = vec![project("C:/work", 3, 100), hidden];
    let threads = |status: ThreadStatus| {
        ["codex", "archived", "hidden"].map(|id| {
            let mut thread = thread(id, Some("C:/work"), 100);
            thread.status = status;
            thread.archived = id == "archived";
            if id == "hidden" {
                thread.cwd = Some("C:/hidden".into());
            }
            thread
        })
    };
    let mut quiet = thread("quiet", Some("C:/hidden"), 200);
    quiet.source = ThreadSource::Arco;
    app.upsert(vec![quiet]);
    app.upsert(threads(ThreadStatus::Running).into());
    app.rebuild_sidebar();
    let at = |app: &Conversation, id: &str| parts(&app.product.sidebar.rows, id);
    for id in ["codex", "archived", "hidden"] {
        assert_eq!(at(&app, id), [part::PROJECT], "{id}");
    }
    assert!(at(&app, "quiet").is_empty(), "the project stays hidden");

    app.upsert(threads(ThreadStatus::Idle).into());
    app.rebuild_sidebar();
    for id in ["codex", "archived", "hidden"] {
        assert!(at(&app, id).is_empty(), "{id}");
    }
}

#[test]
fn an_opened_conversation_keeps_its_place() {
    let mut app = Conversation::default();
    app.product.host.visible = true;
    app.product.prefs = json!({"language":"en","sidebarActivityDays":0,
        "projectExpanded":{"C:/work":true},"unreadCompleted":{"finished":true}});
    app.product.catalogue.projects = vec![project("C:/work", 3, 100)];
    let set = |app: &mut Conversation, id: &str, status: ThreadStatus| {
        let mut thread = thread(id, Some("C:/work"), 100);
        thread.status = status;
        app.upsert(vec![thread]);
        app.rebuild_sidebar();
    };
    let open = |app: &mut Conversation, id: &str| {
        app.open(id.into());
        app.rebuild_sidebar();
    };
    let at = |app: &Conversation, id: &str| parts(&app.product.sidebar.rows, id);
    for id in ["finished", "other", "third"] {
        set(&mut app, id, ThreadStatus::Idle);
    }
    assert_eq!(at(&app, "finished"), [part::FINISHED]);
    open(&mut app, "finished");
    assert_ne!(app.product.prefs["unreadCompleted"]["finished"], true);
    assert_eq!(at(&app, "finished"), [part::FINISHED]);
    set(&mut app, "third", ThreadStatus::Running);
    assert_eq!(at(&app, "finished"), [part::FINISHED]);
    open(&mut app, "other");
    assert_eq!(at(&app, "finished"), [part::PROJECT]);

    // It asks while the user looks at it. It waits once they look at something else.
    set(&mut app, "other", ThreadStatus::AwaitingInput);
    assert_eq!(at(&app, "other"), [part::PROJECT]);
    open(&mut app, "finished");
    assert_eq!(at(&app, "other"), [part::WAITING]);
    open(&mut app, "other");
    assert_eq!(at(&app, "other"), [part::WAITING]);
    set(&mut app, "other", ThreadStatus::Running);
    assert_eq!(at(&app, "other"), [part::PROJECT]);
    set(&mut app, "other", ThreadStatus::AwaitingInput);
    assert_eq!(at(&app, "other"), [part::PROJECT], "no row goes to and fro");

    // Archiving puts it away, although it is open.
    app.pref("unreadCompleted", json!({"third":true}));
    set(&mut app, "third", ThreadStatus::Idle);
    open(&mut app, "third");
    assert_eq!(at(&app, "third"), [part::FINISHED]);
    let mut archived = thread("third", Some("C:/work"), 100);
    archived.archived = true;
    app.upsert(vec![archived]);
    app.rebuild_sidebar();
    assert_eq!(at(&app, "third"), [part::ARCHIVED]);
}

#[test]
fn a_child_that_asks_stands_above_the_projects_under_the_name_of_its_parent() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":true},
        "unreadCompleted":{"parent":true}});
    app.product.catalogue.projects = vec![project("C:/work", 1, now)];
    let mut parent = thread("parent", Some("C:/work"), now);
    (parent.title, parent.child_count) = ("Import".into(), 2);
    let child = |id: &str, status| {
        let mut child = thread(id, Some("C:/work"), now);
        (child.status, child.internal) = (status, true);
        child.parent = Some(ThreadParent {
            delegated: false,
            thread_id: "parent".into(),
            call_id: None,
            confidence: LinkConfidence::Exact,
        });
        child
    };
    app.upsert(vec![
        parent,
        child("asks", ThreadStatus::AwaitingInput),
        child("works", ThreadStatus::Running),
    ]);
    app.product.sidebar.children_open.insert("parent".into());
    let (rows, _) = build(&app, now);
    let above = rows.iter().find_map(|row| match row {
        Row::Thread(thread, 0, part::WAITING, context, false) => Some((&thread.id, context)),
        _ => None,
    });
    assert_eq!(
        above,
        Some((&"asks".to_owned(), &Some("Import".to_owned())))
    );
    assert_eq!(parts(&rows, "asks"), [part::WAITING]);
    assert_eq!(parts(&rows, "works"), [part::PROJECT]);
    // No child is missing, so there is none to load.
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, Row::Remote(..) | Row::Empty(..)))
    );
    // The answer of the parent is there, but what it started still works.
    assert_eq!(parts(&rows, "parent"), [part::PROJECT]);
    app.upsert(vec![child("works", ThreadStatus::Idle)]);
    assert_eq!(parts(&build(&app, now).0, "parent"), [part::FINISHED]);
}

#[test]
fn a_child_that_the_user_started_stands_above_the_projects_when_it_is_over() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","projectExpanded":{"C:/work":true}});
    app.product.catalogue.projects = vec![project("C:/work", 1, now)];
    let mut parent = thread("parent", Some("C:/work"), now);
    (parent.title, parent.child_count) = ("Import".into(), 7);
    let child = |id: &str, call: Option<&str>, failure: Option<&str>| {
        let mut child = thread(id, Some("C:/work"), now);
        if failure.is_some() {
            child.status = ThreadStatus::Error;
        }
        child.unseen_failure_id = failure.map(str::to_owned);
        child.parent = Some(ThreadParent {
            call_id: call.map(str::to_owned),
            ..ThreadParent::delegated("parent".into())
        });
        child
    };
    let asked = |mut child: ThreadSummary| {
        child.last_turn = Some(arco_proto::LastTurn {
            stop_reason: arco_proto::StopReason::EndTurn,
            ended_at: 1,
            error: None,
            for_user: true,
        });
        child
    };
    app.upsert(vec![
        parent,
        child("done", None, None),
        child("failed", None, Some("one")),
        child("agent's done", Some("a"), None),
        child("agent's failed", Some("b"), Some("two")),
        // The user went on with these. The agent then used the last one again.
        asked(child("answered", Some("c"), None)),
        asked(child("unanswered", Some("d"), Some("three"))),
        child("answered before", Some("e"), Some("four")),
    ]);
    let unread = json!({"done":true,"answered":true,"answered before":true});
    app.product.prefs["unreadCompleted"] = unread;
    app.product.sidebar.children_open.insert("parent".into());
    let (rows, _) = build(&app, now);
    let above = |slot: u8| -> Vec<_> {
        let row = |row: &Row| match row {
            Row::Thread(thread, 0, part, context, false) if *part == slot => {
                Some((thread.id.clone(), context.clone().unwrap()))
            }
            _ => None,
        };
        let mut rows: Vec<_> = rows.iter().filter_map(row).collect();
        rows.sort();
        rows
    };
    let named = |id: &str| (id.to_owned(), "Import".to_owned());
    let finished = ["answered", "answered before", "done"].map(named);
    assert_eq!(above(part::FINISHED), finished);
    assert_eq!(above(part::WAITING), ["failed", "unanswered"].map(named));
    // An agent tells its own. The rows of those stay below their parent.
    for id in ["agent's done", "agent's failed"] {
        assert_eq!(parts(&rows, id), [part::PROJECT], "{id}");
    }
}

#[test]
fn a_short_list_has_room_for_all_that_works() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![project("C:/work", 20, now)];
    let list = |working: &[usize]| {
        let threads = (0..20).map(|n| {
            let mut thread = thread(&n.to_string(), Some("C:/work"), now - n as i64);
            if working.contains(&n) {
                thread.status = ThreadStatus::Running;
            }
            thread
        });
        threads.collect::<Vec<_>>()
    };
    let shown = |app: &Conversation| {
        let rows = build(app, now).0;
        let hidden = rows.iter().find_map(|row| match row {
            Row::More(_, hidden, ..) => Some(*hidden),
            _ => None,
        });
        let ids = rows.into_iter().filter_map(|row| match row {
            Row::Thread(thread, ..) => Some(thread.id),
            _ => None,
        });
        (ids.collect::<Vec<_>>().join(" "), hidden)
    };
    app.upsert(list(&[]));
    assert_eq!(shown(&app), ("0 1 2 3 4".into(), Some(15)));
    app.upsert(list(&[7, 12]));
    assert_eq!(shown(&app), ("0 1 2 7 12".into(), Some(15)));
    app.selected = "15".into();
    assert_eq!(shown(&app), ("0 1 7 12 15".into(), Some(15)));
    app.upsert(list(&[1, 7, 8, 9, 10, 11, 12]));
    assert_eq!(shown(&app), ("1 7 8 9 10 11 12 15".into(), Some(12)));
}
#[test]
fn older_children_are_nested_and_offer_the_remaining_page() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![project("C:/work", 1, now)];
    let mut parent = thread("parent", Some("C:/work"), now);
    parent.child_count = 250;
    let mut child = thread("old-child", Some("C:/work"), 1);
    child.child_count = 2;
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
            .any(|row| matches!(row,Row::Remote(Scope::Children(id),_,2,true,1) if id=="parent"))
    );
    app.product.sidebar.children_open.insert("old-child".into());
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|r| matches!(r,Row::Remote(Scope::Children(id),_,2,true,2) if id=="old-child"))
    );
    app.product.catalogue.pages.insert(
        Scope::Children("old-child".into()),
        crate::catalogue::Page {
            status: crate::catalogue::PageStatus::Ready,
            ..Default::default()
        },
    );
    assert!(
        build(&app, now)
            .0
            .iter()
            .any(|r| matches!(r,Row::Empty(key,_,true,2) if key=="children:old-child:2"))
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
fn summary_updates_reuse_rows_but_reorder_on_activity() {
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
    let titles: Vec<_> = app
        .product
        .sidebar
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Thread(t, ..) if t.id == "root" => Some(t.title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["renamed"]);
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

#[path = "tests/children.rs"]
mod children;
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
            .any(|r| matches!(r,Row::Remote(s,p,..) if *s==scope && p.failed && !p.pending))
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
