use super::*;

#[test]
fn reopening_a_diff_shows_the_recent_result_and_reuses_rows_for_its_snapshot() {
    let mut app = Conversation::default();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.workspace.cwd = "C:/repo".into();
    let rows = json!([{"kind":"added","text":"x","oldLine":null,"newLine":1}]);
    let gaps = json!([{"beforeRow":0,"oldLine":1,"newLine":1,"count":4}]);
    app.read_diff("a.rs".into(), None, None);
    let crate::backend::Command::Rpc(_, "workspace.gitReview", params) =
        commands.try_recv().unwrap()
    else {
        panic!("Expected a review RPC");
    };
    assert!(params.get("knownSnapshot").is_none());
    app.receive_reply(
        app.product.next,
        json!({"path":"a.rs","snapshot":"s1","rows":rows,"gaps":gaps,"notes":[]}),
    );
    for path in ["b.rs", "c.rs", "d.rs"] {
        app.read_diff(path.into(), None, None);
        app.receive_reply(
            app.product.next,
            json!({"path":path,"snapshot":path,"rows":[],"gaps":[]}),
        );
    }
    app.read_diff("a.rs".into(), None, None);
    assert!(app.workspace.review.is_null());
    for path in ["c.rs", "d.rs", "a.rs"] {
        app.read_diff(path.into(), None, None);
        app.receive_reply(
            app.product.next,
            json!({"path":path,"snapshot":"s1","rows":rows,"gaps":gaps,"notes":[]}),
        );
    }
    app.read_file("other.rs".into());
    while commands.try_recv().is_ok() {}
    app.read_diff("a.rs".into(), None, None);
    assert_eq!(app.workspace.review["rows"], rows);
    assert_eq!(app.workspace.gaps.len(), 1);
    let crate::backend::Command::Rpc(_, "workspace.gitReview", params) =
        commands.try_recv().unwrap()
    else {
        panic!("Expected a review RPC");
    };
    assert_eq!(params["knownSnapshot"], "s1");
    app.receive_reply(
        app.product.next,
        json!({"path":"a.rs","snapshot":"s1","rows":[],"gaps":[],"notes":[],"truncated":true}),
    );
    assert_eq!(app.workspace.review["rows"], rows);
    assert_eq!(app.workspace.review["truncated"], true);
    app.read_diff("a.rs".into(), None, None);
    assert_eq!(app.workspace.review["truncated"], true);
    let changed = json!([{"kind":"removed","text":"y","oldLine":1,"newLine":null}]);
    app.receive_reply(
        app.product.next,
        json!({"path":"a.rs","snapshot":"s2","rows":changed,"gaps":[]}),
    );
    assert_eq!(app.workspace.review["rows"], changed);
}

#[test]
fn cached_patch_restores_latest_notes_and_original_rows_after_expansion() {
    let mut app = Conversation::default();
    app.read_diff("a".into(), None, None);
    let base = json!({"snapshot":"s","rows":[{"text":"base"}],"gaps":[{"beforeRow":0}]});
    app.receive_reply(app.product.next, base.clone());
    let expanded = json!({"snapshot":"s","rows":[{"text":"expanded"}],"gaps":[]});
    app.workspace.install_expanded_review(expanded, 1);
    let notes = json!([{"id":"recent","text":"look here"}]);
    app.workspace_reply(
        "workspace:review",
        app.workspace.detail_revision,
        json!({"snapshot":"s","rows":[],"gaps":[],"notes":notes,"truncated":true}),
    );
    assert_eq!(app.workspace.review["rows"][0]["text"], "expanded");
    app.read_file("other".into());
    app.read_diff("a".into(), None, None);
    assert_eq!(app.workspace.review["notes"], notes);
    assert_eq!(app.workspace.review["rows"], base["rows"]);
    assert_eq!(app.workspace.review["gaps"], base["gaps"]);
    assert_eq!(app.workspace.context_rows, 0);
    assert_eq!(app.workspace.gaps.len(), 1);
}

#[test]
fn reopening_a_patch_promotes_it_before_the_next_eviction() {
    let mut app = Conversation::default();
    for path in ["a", "b", "c", "a", "d"] {
        app.read_diff(path.into(), None, None);
        app.receive_reply(
            app.product.next,
            json!({"snapshot":path,"rows":[],"gaps":[]}),
        );
    }
    app.read_diff("a".into(), None, None);
    assert_eq!(app.workspace.review["snapshot"], "a");
    app.read_diff("b".into(), None, None);
    assert!(app.workspace.review.is_null());
}

#[test]
fn blame_receipts_and_errors_cannot_cross_a_toggle_or_file_change() {
    let mut app = Conversation::default();
    app.workspace.detail = Detail::File { blame: true };
    app.workspace.lines = vec![String::new(); 3000];
    app.workspace.file["review"] = json!({"snapshot":"file"});
    app.request_blame_range(2500, 2520);
    let old = app.product.next;
    app.workspace.blame.reset();
    app.request_blame_range(2500, 2520);
    let current = app.product.next;
    let response = json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":3000,
            "ranges":[{"startLine":2201,"lineCount":600,"sourceLine":1}],"commits":[]});
    app.receive_reply(old, response.clone());
    assert!(app.workspace.blame.line(2500).is_none());
    app.receive_reply(current, response);
    assert!(app.workspace.blame.line(2500).is_some());
    app.request_blame_range(0, 20);
    let old = app.product.next;
    app.read_file("other.rs".into());
    app.reject_reply(old, "fixture".into(), "late failure".into());
    assert!(app.workspace.error.is_empty() && app.workspace.blame.error.is_empty());
}

#[test]
fn file_and_image_origins_return_after_commit_details_and_ignore_late_replies() {
    for preview in [
        text("file.rs"),
        file(
            "picture.png",
            FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: "opaque".into(),
                full_size: None,
            },
        ),
    ] {
        let mut app = Conversation::default();
        let path = preview["path"].as_str().unwrap().to_owned();
        app.read_file(path.clone());
        app.receive_reply(app.product.next, preview);
        app.history(true);
        let history = app.product.next;
        app.open_commit("commit-a".into());
        let commit = app.product.next;
        assert_eq!(app.workspace.detail, Detail::Commit("commit-a".into()));
        assert!(app.workspace.file.is_null() && app.workspace.image.is_none());
        app.receive_reply(
            history,
            json!({"snapshot":"history","commits":[{"id":"a"}],"start":0}),
        );
        assert_eq!(app.workspace.log.snapshot.as_deref(), Some("history"));
        app.back_detail();
        assert_eq!(app.workspace.detail, Detail::File { blame: false });
        assert_eq!(app.workspace.path, path);
        assert_eq!(last_key(&app), "workspace:file");
        app.receive_reply(commit, json!({"id":"commit-a","message":"late"}));
        assert!(app.workspace.commit.is_null());
        assert!(matches!(app.workspace.detail, Detail::File { .. }));
    }
}

#[test]
fn commit_diff_returns_by_level_and_preserves_the_renamed_worktree_target() {
    let mut app = Conversation::default();
    app.read_diff("new.rs".into(), Some("old.rs".into()), None);
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"worktree","rows":[],"gaps":[]}),
    );
    app.open_commit("short".into());
    app.receive_reply(
        app.product.next,
        json!({"id":"full-id","message":"commit","files":[]}),
    );
    app.open_commit("parent".into());
    app.receive_reply(
        app.product.next,
        json!({"id":"parent-full","message":"parent","files":[]}),
    );
    app.read_diff(
        "commit.rs".into(),
        Some("before.rs".into()),
        Some("parent-full".into()),
    );
    assert_eq!(last_key(&app), "workspace:commit-diff");
    app.receive_reply(app.product.next, json!({"rows":[],"gaps":[]}));
    assert_eq!(app.workspace.review["snapshot"], "parent-full");
    app.reload_detail();
    assert_eq!(last_key(&app), "workspace:commit-diff");
    app.back_detail();
    assert_eq!(app.workspace.detail, Detail::Commit("parent-full".into()));
    assert_eq!(app.workspace.commit["message"], "parent");
    app.reload_detail();
    assert_eq!(last_key(&app), "workspace:commit");
    let late = app.product.next;
    app.back_detail();
    assert_eq!(app.workspace.detail, Detail::WorktreeReview);
    assert_eq!(app.workspace.path, "new.rs");
    assert_eq!(app.workspace.old_path.as_deref(), Some("old.rs"));
    assert_eq!(last_key(&app), "workspace:review");
    app.receive_reply(late, json!({"id":"parent-full","message":"late"}));
    assert!(app.workspace.commit.is_null());
}

#[test]
fn unchanged_refresh_preserves_expanded_rows_and_changed_snapshot_resets_them() {
    let mut app = Conversation::default();
    app.workspace.cwd = "C:/repo".into();
    app.read_diff("a.rs".into(), None, None);
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"old","rows":[],"gaps":[],"notes":[]}),
    );
    app.workspace.context_rows = 12;
    app.workspace.review["rows"] = json!([{"text":"expanded"}]);
    app.refresh_git();
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"old","rows":[],"gaps":[],"notes":[]}),
    );
    assert_eq!(app.workspace.review["rows"][0]["text"], "expanded");
    assert_eq!(app.workspace.context_rows, 12);
    app.refresh_open_workspace();
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"new","rows":[],"gaps":[],"notes":[]}),
    );
    assert_eq!(app.workspace.context_rows, 0);
    assert_eq!(app.workspace.review["rows"], json!([]));
}

#[test]
fn switching_history_scope_keeps_the_pending_status_and_rejects_old_finder() {
    let mut app = Conversation::default();
    app.show_workspace_at("history", "C:/repo".into());
    let status = app.product.next;
    app.workspace_fetch("workspace.gitCommit", json!({}), "workspace:find-commit");
    let find = app.product.next;
    app.history(false);
    app.receive_reply(find, json!({"id":"stale"}));
    app.receive_reply(
        status,
        json!({"isRepo":true,"root":"C:/repo","dirty":false,"files":[],"branch":"main"}),
    );
    assert_eq!(app.workspace.status["branch"], "main");
    assert!(app.workspace.commit.is_null());
    assert!(!app.workspace.files.status_pending());
}

#[test]
fn a_new_rename_source_replaces_the_inflight_comparison() {
    let mut app = Conversation::default();
    app.workspace.tab = "changes".into();
    app.read_diff("b.rs".into(), Some("a.rs".into()), None);
    let old = app.product.next;
    app.workspace.status = json!({"isRepo":true,"root":"C:/repo","dirty":true,"files":[{"path":"b.rs","status":"untracked"}]});
    app.workspace_files_status();
    assert!(app.workspace.old_path.is_none());
    app.reject_reply(old, "bad_request".into(), "stale".into());
    assert!(app.workspace.error.is_empty());
    assert_ne!(old, app.product.next);
}

#[test]
fn external_refresh_retains_the_note_and_blocks_a_stale_anchor_only_on_change() {
    let mut app = Conversation::default();
    app.workspace.open = true;
    app.workspace.cwd = "C:/project".into();
    app.read_file("note.rs".into());
    let mut preview = text("note.rs");
    preview["review"] = json!({"snapshot":"s1","lastLine":1,"notes":[]});
    app.receive_reply(app.product.next, preview.clone());
    app.workspace.note = "keep this".into();
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.refresh_open_workspace();
    app.receive_reply(app.product.next, preview.clone());
    assert!(!app.workspace.note_blocked);
    app.refresh_open_workspace();
    preview["review"]["snapshot"] = json!("s2");
    app.receive_reply(app.product.next, preview);
    assert_eq!(app.workspace.note, "keep this");
    assert_eq!(app.workspace.selection, Some(("source".into(), 1, 1)));
    assert!(app.workspace.note_blocked);
}

#[test]
fn old_detail_requests_cannot_replace_a_new_target_or_its_notes() {
    let mut app = Conversation::default();
    app.read_file("old.rs".into());
    let old = app.product.next;
    app.open_commit("a".into());
    app.receive_reply(old, text("old.rs"));
    assert!(app.workspace.file.is_null());
    app.read_diff("diff.rs".into(), None, None);
    let old = app.product.next;
    app.open_commit("b".into());
    app.receive_reply(old, json!({"snapshot":"old","rows":[{}]}));
    assert!(app.workspace.review.is_null());
    app.read_file("note.rs".into());
    let mut preview = text("note.rs");
    preview["review"] = json!({"snapshot":"note","lastLine":1,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app.workspace.note = "old note".into();
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.save_note();
    let old = app.product.next;
    app.read_file("new.rs".into());
    app.receive_reply(app.product.next, text("new.rs"));
    app.receive_reply(old, json!({"text":"old note"}));
    assert!(app.workspace.file["review"].is_null());
}
