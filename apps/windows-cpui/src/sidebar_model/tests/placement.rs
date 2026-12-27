use super::*;

#[test]
fn partial_sort_matches_full_order_through_the_selected_root() {
    let threads: Vec<_> = (0..83)
        .map(|i| {
            let mut t = thread(&i.to_string(), None, (i * 13) % 17);
            t.pinned = i % 9 == 0;
            t
        })
        .collect();
    let mut all: Vec<_> = threads.iter().collect();
    all.sort_by(recent);
    for selected in [0, 3, 4, 5, 35, 82] {
        for expanded in [false, true] {
            let mut list: Vec<_> = threads.iter().collect();
            let id = all[selected].id.as_str();
            order_page(&mut list, expanded, |thread| thread.id == id);
            let n = if expanded {
                list.len()
            } else {
                PAGE.max(selected + 1)
            };
            assert_eq!(list[..n], all[..n]);
        }
    }
}

#[test]
fn switching_visible_roots_reuses_rows_without_breaking_paging_or_expiry() {
    let mut app = Conversation::default();
    let path = "C:/work";
    app.product.catalogue.projects = vec![project(path, 8, 100), project("C:/other", 1, 100)];
    app.product.prefs = json!({"language":"en","sidebarActivityDays":0});
    app.upsert(
        (0..8)
            .map(|i| thread(&format!("root-{i}"), Some(path), 100 - i))
            .collect(),
    );
    app.upsert(vec![thread("other", Some("C:/other"), 100)]);
    let activate = |app: &mut Conversation, id: &str| {
        app.open(id.to_owned());
        app.rebuild_sidebar();
        let expected = build(app, 101).0;
        let keys = |rows: &[Row]| {
            rows.iter()
                .map(|r| {
                    let (a, b, key) = r.key();
                    (a, b, key.to_owned())
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&app.product.sidebar.rows), keys(&expected));
    };
    activate(&mut app, "root-0");
    let rows = app.product.sidebar.rows.as_ptr();
    activate(&mut app, "root-3");
    assert_eq!(rows, app.product.sidebar.rows.as_ptr());
    assert!(!has(&app.product.sidebar.rows, "root-7", 2));
    activate(&mut app, "root-7");
    assert!(has(&app.product.sidebar.rows, "root-7", 2));
    activate(&mut app, "root-2");
    assert!(!has(&app.product.sidebar.rows, "root-7", 2));
    app.product.sidebar.expires = Some(0);
    activate(&mut app, "root-1");
    assert_ne!(app.product.sidebar.expires, Some(0));
    activate(&mut app, "other");
    assert!(has(&app.product.sidebar.rows, "other", 2));
    app.product.sidebar.expanded.insert(path.into());
    app.product.sidebar.dirty = true;
    activate(&mut app, "root-6");
    let rows = app.product.sidebar.rows.as_ptr();
    activate(&mut app, "root-7");
    assert_eq!(rows, app.product.sidebar.rows.as_ptr());
    app.pref("projectExpanded", json!({"C:/work":false}));
    activate(&mut app, "root-4");
    assert!(!has(&app.product.sidebar.rows, "root-4", 2));
}

#[test]
fn switching_to_a_running_row_releases_the_extra_open_slot() {
    let mut app = Conversation::default();
    let mut threads = vec![thread("open", None, 100)];
    threads.extend((0..PAGE).map(|i| {
        let mut running = thread(&format!("running-{i}"), None, 90 - i as i64);
        running.status = ThreadStatus::Running;
        running
    }));
    app.upsert(threads);
    app.open("open".into());
    app.rebuild_sidebar();
    assert!(has(&app.product.sidebar.rows, "open", part::QUICK));
    assert!(has(&app.product.sidebar.rows, "running-4", part::QUICK));

    app.open("running-0".into());
    app.rebuild_sidebar();
    let rows = &app.product.sidebar.rows;
    assert!(!has(rows, "open", part::QUICK));
    assert!(matches!(rows.last(), Some(Row::More(_, 1, false, None))));
}

#[test]
fn changing_the_selected_thread_invalidates_the_cached_project_classification() {
    let path = "C:/work/.orchestra/run";
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","hideDisabledAgentHistory":false});
    app.product.catalogue.loaded = true;
    app.product.catalogue.projects = vec![project(path, 1, 1)];
    app.upsert(vec![thread("fixture", Some(path), 1)]);
    app.rebuild_sidebar();
    let main = |app: &Conversation| {
        app.product
            .sidebar
            .rows
            .iter()
            .any(|row| matches!(row,Row::Project(p,..) if p==path))
    };
    assert!(!main(&app));
    app.open("fixture".into());
    app.rebuild_sidebar();
    assert!(main(&app));
    app.new_thread(None);
    app.rebuild_sidebar();
    assert!(!main(&app));
}

#[test]
fn worktrees_group_under_the_main_project_unless_explicitly_pinned() {
    let now = 30 * DAY;
    let mut app = Conversation::default();
    app.product.catalogue.projects = vec![
        project("C:/repo", 1, now),
        project("C:/repo-worktrees/feature", 250, now),
    ];
    app.upsert(vec![thread(
        "branch-root",
        Some("C:/repo-worktrees/feature"),
        now,
    )]);
    app.product.worktrees.cache.replace(
        "C:/repo-worktrees/feature",
        0,
        arco_proto::rpc::WorktreesResult {
            is_repo: true,
            main_root: Some("C:/repo".into()),
            worktrees: vec![arco_proto::rpc::WorktreeInfo {
                path: "C:/repo-worktrees/feature".into(),
                branch: Some("feature".into()),
                head: None,
                is_main: false,
                is_current: true,
                detached: false,
            }],
        },
    );
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo"))
    );
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo-worktrees/feature"))
    );
    assert!(rows.iter().any(|row|matches!(row,Row::Thread(thread,_,2,Some(label),true) if thread.id=="branch-root"&&label=="feature")));
    app.product.catalogue.projects[1].pinned = true;
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo-worktrees/feature"))
    );
}

#[test]
fn arco_worktrees_group_under_their_repository_instead_of_scratch_or_temporary_folders() {
    let now = 30 * DAY;
    let worktree = "C:/Users/a/.arco/worktrees/3f2a/repo";
    let custom = "D:/state/.orchestra/home/worktrees/0b1c/repo";
    assert!(!temporary(worktree));
    assert!(temporary("C:/Users/a/.arco/scratch/session"));
    assert!(temporary("C:/Users/a/.arco/other"));
    assert!(!quick(worktree, "c:/users/a", "c:/users/a/.arco"));
    assert!(arco_worktree(worktree, ""));
    assert!(arco_worktree(custom, "D:/state/.orchestra/home"));
    assert!(!arco_worktree(
        "C:/repo-worktrees/feature",
        "C:/Users/a/.arco"
    ));
    assert_eq!(
        worktree_candidates(&[project(worktree, 1, now)], None),
        vec![worktree.to_owned()]
    );
    let mut app = Conversation::default();
    app.product.prefs = json!({"language":"en","sidebarGroupsOpen":{"missing":true}});
    app.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: String::new(),
        protocol_version: 0,
        platform: "windows".into(),
        hostname: String::new(),
        home_dir: "D:/state".into(),
        data_dir: "D:/state/.orchestra/home".into(),
        remote_client: false,
        full_access: true,
        relay_actions_v1: false,
        content_connections: false,
    });
    let mut new = project(worktree, 1, now);
    new.added = false;
    let mut other = project(custom, 1, now);
    other.added = false;
    app.product.catalogue.projects = vec![project("C:/repo", 1, now), new, other];
    app.upsert(vec![
        thread("in-main", Some("C:/repo"), now),
        thread("in-worktree", Some(worktree), now),
        thread("in-custom", Some(custom), now),
    ]);
    // Before `workspace.worktrees` answers, both are ordinary projects, not scratch folders.
    let (rows, _) = build(&app, now);
    assert_eq!(is_section(&rows, worktree).as_deref(), Some(""));
    assert_eq!(is_section(&rows, custom).as_deref(), Some(""));
    assert!(!has(&rows, "in-worktree", 3));
    register_worktree(&mut app, worktree, custom);
    let (rows, _) = build(&app, now);
    assert!(
        rows.iter()
            .any(|row| matches!(row,Row::Project(path,..) if path=="C:/repo"))
    );
    assert_eq!(is_section(&rows, worktree), None);
    assert_eq!(is_section(&rows, custom), None);
    for id in ["in-worktree", "in-custom"] {
        assert!(
                rows.iter().any(|row| matches!(row,Row::Thread(thread,_,2,Some(label),true) if thread.id==id&&label=="repo")),
                "{id}"
            );
    }
}

fn is_section(rows: &[Row], path: &str) -> Option<String> {
    let mut section = "";
    for row in rows {
        match row {
            Row::Section(key, ..) => section = key.as_str(),
            Row::Heading(_) => section = "",
            Row::Project(at, ..) if at == path => return Some(section.to_owned()),
            _ => {}
        }
    }
    None
}

fn register_worktree(app: &mut Conversation, worktree: &str, custom: &str) {
    app.product.worktrees.cache.replace(
        worktree,
        0,
        arco_proto::rpc::WorktreesResult {
            is_repo: true,
            main_root: Some("C:/repo".into()),
            worktrees: [worktree, custom]
                .into_iter()
                .map(|path| arco_proto::rpc::WorktreeInfo {
                    path: path.into(),
                    branch: None,
                    head: Some("0123459".into()),
                    is_main: false,
                    is_current: path == worktree,
                    detached: true,
                })
                .collect(),
        },
    );
}

#[test]
fn quick_chats_do_not_exhaust_the_worktree_prefetch_candidates() {
    let mut projects: Vec<_> = (0..24)
        .map(|id| {
            let mut project = project(&format!("C:/Users/a/.arco/scratch/session-{id}"), 1, 1);
            project.added = false;
            project
        })
        .collect();
    projects.push(project("C:/repo", 1, 1));
    assert_eq!(
        worktree_candidates(&projects, None),
        vec!["C:/repo".to_owned()]
    );
}
