use super::*;
use crate::application::WorkspaceRequest;

fn repository(app: &mut Conversation) {
    app.product.connected = true;
    app.product.cwd = "C:/repo".into();
    app.product.catalogue.projects = vec![serde_json::from_value(json!({"path":"C:/repo","name":"repo","exists":true,"pinned":false,"hidden":false,"added":true,"threadCount":1,"lastActivityAt":1})).unwrap()];
    app.product.worktrees.cache.replace(
        "C:/repo",
        0,
        WorktreesResult {
            is_repo: true,
            main_root: Some("C:/repo".into()),
            worktrees: vec![WorktreeInfo {
                path: "C:/repo".into(),
                branch: Some("main".into()),
                head: None,
                is_main: true,
                is_current: true,
                detached: false,
            }],
        },
    );
}

#[test]
fn worktree_labels_prefer_the_branch_then_the_short_commit_then_the_folder() {
    let mut worktree = WorktreeInfo {
        path: "C:/x/.arco/worktrees/1a2b/repo".into(),
        branch: Some("feature".into()),
        head: Some("0123456789".into()),
        is_main: false,
        is_current: false,
        detached: false,
    };
    assert_eq!(worktree_label(&worktree), "feature");
    worktree.branch = None;
    worktree.detached = true;
    assert_eq!(worktree_label(&worktree), "0123456");
    worktree.head = None;
    assert_eq!(worktree_label(&worktree), "repo");
}

#[test]
fn new_worktree_mode_needs_a_repository_and_resets_its_base_with_the_project() {
    let mut app = Conversation::default();
    app.product.worktrees.draft.new = true;
    assert!(!app.wants_new_worktree());
    repository(&mut app);
    assert!(app.wants_new_worktree());
    let previous = app.worktree_info("C:/repo").unwrap().clone();
    app.product
        .worktrees
        .cache
        .replace("C:/repo", 0, WorktreesResult::default());
    assert!(!app.wants_new_worktree());
    app.product.worktrees.cache.replace("C:/repo", 0, previous);
    app.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: String::new(),
        protocol_version: 0,
        platform: "windows".into(),
        hostname: String::new(),
        home_dir: String::new(),
        data_dir: String::new(),
        remote_client: true,
        full_access: true,
        content_connections: false,
        relay_actions_v1: false,
    });
    assert!(app.wants_new_worktree());
    app.product.host.app_info.as_mut().unwrap().full_access = false;
    assert!(
        !app.wants_new_worktree(),
        "an older host keeps this to itself"
    );
    app.product.host.app_info = None;
    app.product.worktrees.draft.base = Some("dev".into());
    app.product.worktrees.draft.error = Some("old".into());
    app.select_new_cwd(String::new());
    assert!(!app.wants_new_worktree());
    assert_eq!(app.product.worktrees.draft.base, None);
    assert_eq!(app.product.worktrees.draft.error, None);
}

#[test]
fn a_new_conversation_from_another_projects_menu_drops_the_base_branch() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.product.worktrees.draft.new = true;
    app.product.worktrees.draft.base = Some("release-a".into());
    app.new_thread(Some("C:/repo".into()));
    assert_eq!(
        app.product.worktrees.draft.base.as_deref(),
        Some("release-a"),
        "the same project keeps its choice"
    );
    assert_eq!(app.new_worktree_path(), None);
    let creating = app.product.next;
    assert_eq!(app.product.worktrees.draft.creating, Some(creating));
    app.product.worktrees.draft.error = Some("old".into());
    app.new_thread(Some("C:/other".into()));
    assert_eq!(app.product.cwd, "C:/other");
    assert_eq!(app.product.worktrees.draft.creating, None);
    assert_eq!(app.product.worktrees.draft.base, None);
    assert_eq!(app.product.worktrees.draft.error, None);
    app.receive_reply(creating, json!({"path":"C:/created","head":"abc"}));
    assert!(app.product.worktrees.draft.created.is_none());
    assert!(app.product.worktrees.pending["c:/repo"] > creating);
}

#[test]
fn a_pending_worktree_does_not_block_sending_in_an_existing_conversation() {
    let mut app = crate::render_tests::conversation_fixture();
    repository(&mut app);
    let id = app.selected.clone();
    app.new_thread(Some("C:/repo".into()));
    app.product.worktrees.draft.new = true;
    assert_eq!(app.new_worktree_path(), None);
    let creating = app.product.next;
    assert!(app.creating_worktree());
    app.open(id.clone());
    assert!(!app.creating_worktree());
    app.opening = false;
    app.drafts.insert(id.clone(), "Continue".into());
    app.send_draft();
    assert!(app.product.pending_sends.contains(&id));
    app.receive_reply(creating, json!({"path":"C:/created","head":"abc"}));
    assert_eq!(app.selected, id);
    assert!(app.product.worktrees.draft.created.is_none());
}

#[test]
fn a_superseded_worktree_reply_cannot_cancel_a_refresh_or_restore_a_deleted_tree() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.request_worktrees("C:/repo");
    let old = app.product.next;
    app.product.worktrees.pending.remove("c:/repo");
    app.request_worktrees(r"C:\REPO");
    let new = app.product.next;
    app.receive_reply(old, json!({"isRepo": false, "worktrees": []}));
    assert!(app.worktree_info("C:/repo").unwrap().is_repo);
    assert_eq!(app.product.worktrees.pending["c:/repo"], new);
    app.receive_reply(new, json!({"isRepo":false,"worktrees":[]}));
    assert!(!app.worktree_info("C:/repo").unwrap().is_repo);
    assert!(app.product.worktrees.pending.is_empty());
}

#[test]
fn a_failed_worktree_question_keeps_the_last_answer_and_a_new_conversation_asks_again() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.request_worktrees("C:/repo");
    let id = app.product.next;
    app.reject_reply(id, "git".into(), "index.lock exists".into());
    assert!(
        app.worktree_info("C:/repo")
            .is_some_and(|info| info.is_repo)
    );
    assert!(app.product.worktrees.pending.is_empty());
    app.new_thread(Some("C:/repo".into()));
    assert!(
        app.product
            .pending
            .values()
            .any(|pending| matches!(pending, Pending::Workspace(WorkspaceRequest::Worktrees(cwd)) if cwd == "C:/repo"))
    );
}

#[test]
fn closing_does_not_leave_worktree_or_branch_reads_pending() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.shutdown = crate::Shutdown::Failed("closing".into());
    app.request_worktrees("C:/repo");
    app.request_branches(false);
    assert!(app.product.pending.is_empty());
    assert!(app.product.worktrees.pending.is_empty());
    assert!(app.product.worktrees.draft.branches_pending.is_none());
}

#[test]
fn returning_to_a_project_ignores_its_older_branch_list() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.request_branches(false);
    let stale = app.product.next;
    app.product.worktrees.draft.project_changed();
    app.request_branches(false);
    let fresh = app.product.next;
    assert_ne!(fresh, stale);
    app.reject_reply(stale, "offline".into(), "stale".into());
    assert!(app.product.worktrees.draft.branches.is_none());
    app.receive_reply(
        fresh,
        json!({"isRepo":true,"branches":["main"],"current":"main"}),
    );
    assert!(
        app.product
            .worktrees
            .draft
            .branches
            .as_ref()
            .unwrap()
            .1
            .is_ok()
    );
}

#[test]
fn creation_keeps_its_requested_base_when_the_picker_changes() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.product.worktrees.draft.new = true;
    app.product.worktrees.draft.base = Some("dev".into());
    app.new_worktree_path();
    let id = app.product.next;
    app.product.worktrees.draft.base = Some("release".into());
    app.receive_reply(id, json!({"path":"C:/created","head":"abc"}));
    assert!(app.product.worktrees.draft.creating.is_none());
    assert_eq!(
        app.product
            .worktrees
            .draft
            .created
            .as_ref()
            .unwrap()
            .base
            .as_deref(),
        Some("dev")
    );
    assert!(app.new_worktree_path().is_none());
}

#[test]
fn a_retried_start_reuses_the_worktree_made_for_the_same_folder_and_base() {
    let mut app = Conversation::default();
    repository(&mut app);
    app.product.worktrees.draft.new = true;
    app.product.worktrees.draft.base = Some("dev".into());
    assert_eq!(app.new_worktree_path(), None);
    let id = app.product.next;
    assert!(matches!(
        &app.product.pending[&id],
        Pending::Workspace(WorkspaceRequest::CreateWorktree { cwd, .. }) if cwd == "C:/repo"
    ));
    assert_eq!(app.product.worktrees.draft.creating, Some(id));
    app.product.pending.remove(&id);
    app.worktree_created(
        id,
        "C:/repo".into(),
        Some("dev".into()),
        app.generation,
        Ok(json!({"path":"C:/home/.arco/worktrees/1a2b/repo","head":"abc"})),
    );
    assert!(app.product.worktrees.draft.creating.is_none());
    assert_eq!(
        app.new_worktree_path().as_deref(),
        Some("C:/home/.arco/worktrees/1a2b/repo"),
        "the start failed; the retry reuses the worktree"
    );
    app.product.worktrees.draft.base = None;
    assert_eq!(app.new_worktree_path(), None, "another base makes another");
    app.product.worktrees.draft.creating = None;
    app.product.worktrees.draft.base = Some("dev".into());
    app.product
        .worktrees
        .draft
        .started(Some("C:/home/.arco/worktrees/1a2b/repo"));
    assert!(!app.product.worktrees.draft.new);
    assert_eq!(app.product.worktrees.draft.base, None);
    assert!(app.product.worktrees.draft.created.is_none());
    app.product.worktrees.draft.new = true;
    assert_eq!(app.new_worktree_path(), None);
    let id = app.product.next;
    app.worktree_created(
        id,
        "C:/repo".into(),
        None,
        app.generation,
        Err("bad base".into()),
    );
    assert_eq!(
        app.product.worktrees.draft.error.as_deref(),
        Some("bad base")
    );
}
