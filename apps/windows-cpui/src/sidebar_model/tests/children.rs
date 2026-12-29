//! Child sessions below their parent.
use super::*;

const WORKTREE: &str = "C:/Users/a/.arco/worktrees/3f2a/work";

/// The rows below the project, as they stand: sessions by their ID and texts as they are.
fn rows(app: &mut Conversation) -> Vec<String> {
    app.rebuild_sidebar();
    let rows = app.product.sidebar.rows.iter();
    rows.filter_map(|row| match row {
        Row::Thread(thread, depth, ..) => Some([&"-".repeat(*depth), &*thread.id].concat()),
        Row::Empty(_, text, ..) => Some(text.clone()),
        _ => None,
    })
    .collect()
}

/// A project with a conversation whose children are unfolded.
fn family(children: Vec<ThreadSummary>) -> Conversation {
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","sidebarActivityDays":0,
        "projectExpanded":{"C:/work":true}});
    app.product.catalogue.projects = vec![project("C:/work", 1, 100)];
    let mut parent = thread("parent", Some("C:/work"), 100);
    parent.child_count = children.len() as u32;
    app.upsert(vec![parent]);
    app.upsert(children);
    app.product.sidebar.children_open.insert("parent".into());
    app
}

/// One that an agent started has the call that asked for it.
fn child(id: &str, cwd: &str, at: i64, call: Option<&str>) -> ThreadSummary {
    let mut child = thread(id, Some(cwd), at);
    child.parent = Some(ThreadParent {
        thread_id: "parent".into(),
        call_id: call.map(str::to_owned),
        confidence: LinkConfidence::Exact,
        delegated: true,
    });
    child
}

/// A client that connects again hears so of the children that began in the meantime.
#[test]
fn a_child_among_what_is_active_makes_its_parent_busy_and_asks_for_nothing() {
    let mut begun = child("begun", "C:/work", 99, Some("call"));
    begun.status = ThreadStatus::Running;
    // The agent runs this one inside of its own session.
    let mut inside = begun.clone();
    inside.id = "inside".into();
    inside.parent.as_mut().unwrap().delegated = false;
    let mut app = family(Vec::new());
    app.refresh_active();
    let active = json!({"threads":[begun,inside],"nextCursor":null});
    app.receive_reply(app.product.next, active);
    assert_eq!(rows(&mut app), ["parent", "-begun", "-inside"]);
    let sidebar = &app.product.sidebar;
    assert_eq!(sidebar.busy_children["parent"], ["begun", "inside"]);
    assert!(sidebar.lifted.is_empty());
    assert_eq!(app.product.notices.count(), 0);
}

#[test]
fn what_nobody_has_seen_is_found_above_the_projects_until_it_is_put_away() {
    let mut asks = child("asks", "C:/work", 99, Some("call"));
    asks.status = ThreadStatus::AwaitingInput;
    let mut failed = child("failed", "C:/work", 98, None);
    failed.status = ThreadStatus::Error;
    failed.unseen_failure_id = Some("one".into());
    let done = child("done", "C:/work", 97, None);
    let mut children = [asks, failed, done];
    let mut app = family(children.to_vec());
    app.product.prefs["unreadCompleted"] = json!({"done": true});
    assert_eq!(rows(&mut app), ["asks", "failed", "done", "parent"]);
    app.selected = "parent".into();
    let named = |app: &Conversation| app.child_in_hand().map(|child| child.id.clone());
    assert_eq!(named(&app).as_deref(), Some("asks"));
    app.selected.clear();

    for child in &mut children {
        child.archived = true;
        // The core forgets it then.
        child.unseen_failure_id = None;
    }
    app.upsert(children.to_vec());
    // An answer has to come from the user all the same.
    assert_eq!(rows(&mut app), ["asks", "parent", "Archived 2"]);
    // They do not come back there with the archived ones, nor once they are none any more.
    app.product.prefs["filters"] = json!({"showArchived": true});
    app.product.sidebar.dirty = true;
    assert_eq!(rows(&mut app), ["asks", "parent", "-failed", "-done"]);
    app.product.prefs["filters"] = json!({});
    let [_, failed, done] = &mut children;
    (failed.archived, done.archived) = (false, false);
    app.upsert(vec![failed.clone(), done.clone()]);
    assert_eq!(rows(&mut app), ["asks", "parent", "-failed", "-done"]);
}

#[test]
fn a_single_summary_refreshes_failure_placement_and_parent_title() {
    let mut failed = child("failed", "C:/work", 99, Some("call"));
    failed.status = ThreadStatus::Error;
    failed.unseen_failure_id = Some("failure".into());
    let mut app = family(vec![failed.clone()]);
    assert_eq!(rows(&mut app), ["parent", "-failed"]);

    failed.last_turn = Some(arco_proto::LastTurn {
        stop_reason: arco_proto::StopReason::EndTurn,
        ended_at: 99,
        error: None,
        for_user: true,
    });
    app.upsert(vec![failed]);
    assert_eq!(rows(&mut app), ["failed", "parent"]);
    let mut parent = app.catalog[app.product.catalogue.ids["parent"]].clone();
    parent.title = "Renamed".into();
    app.upsert(vec![parent]);
    app.rebuild_sidebar();
    assert!(app.product.sidebar.rows.iter().any(|row| matches!(
        row, Row::Thread(t, 0, part::WAITING, Some(name), _) if t.id == "failed" && name == "Renamed"
    )));
}

#[test]
fn a_notification_unfolds_the_entire_target_branch() {
    let mut middle = child("middle", WORKTREE, 98, Some("call"));
    middle.child_count = 1;
    let mut leaf = child("leaf", WORKTREE, 99, Some("sub"));
    leaf.parent.as_mut().unwrap().thread_id = "middle".into();
    let mut app = family(vec![middle, leaf]);
    app.product.sidebar.children_open.clear();
    app.product.prefs["projectExpanded"]["C:/work"] = json!(false);
    app.open("leaf".into());
    app.locate_session("leaf");
    assert_eq!(rows(&mut app), ["parent", "-middle", "--leaf"]);
}

#[test]
fn a_child_in_another_folder_marks_and_opens_its_parents_project() {
    let mut apart = child("apart", WORKTREE, 99, Some("call"));
    apart.status = ThreadStatus::Running;
    let mut app = family(vec![apart.clone()]);
    app.product.prefs = json!({"projectExpanded":{"C:/work":false}});
    app.product.sidebar.children_open.clear();
    app.rebuild_sidebar();
    assert!(app.product.sidebar.rows.iter().any(|row| matches!(
        row, Row::Project(path, _, false, _, _, running)
            if path == "C:/work" && running.unlisted == ["apart"]
    )));

    apart.status = ThreadStatus::Idle;
    app.upsert(vec![apart]);
    app.product.prefs = json!({});
    app.product.sidebar.children_open.insert("parent".into());
    app.open("apart".into());
    assert_eq!(rows(&mut app), ["parent", "-apart"]);
}

#[test]
fn children_stay_with_their_parent_until_they_are_archived() {
    // One of them has a folder of its own.
    let here = child("here", "C:/work", 98, Some("call"));
    let mut apart = child("apart", WORKTREE, 99, Some("call"));
    let mut app = family(vec![here.clone(), apart.clone()]);
    assert_eq!(rows(&mut app), ["parent", "-apart", "-here"]);

    let archive = |app: &mut Conversation, child: &mut ThreadSummary| {
        child.archived = true;
        app.upsert(vec![child.clone()]);
    };
    archive(&mut app, &mut apart);
    assert_eq!(rows(&mut app), ["parent", "-here"]);
    let mut here = here;
    archive(&mut app, &mut here);
    assert_eq!(rows(&mut app), ["parent", "Archived 2"]);
    // What works, what is open and what the user asked for have their rows.
    apart.status = ThreadStatus::Running;
    app.upsert(vec![apart.clone()]);
    assert_eq!(rows(&mut app), ["parent", "-apart"]);
    apart.status = ThreadStatus::Idle;
    app.upsert(vec![apart]);
    app.selected = "here".into();
    assert_eq!(rows(&mut app), ["parent", "-here"]);
    app.selected.clear();
    app.product.prefs["filters"] = json!({"showArchived": true});
    assert_eq!(rows(&mut app), ["parent", "-apart", "-here"]);
}
