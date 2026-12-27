use super::*;

#[cfg(windows)]
#[test]
#[ignore]
fn perf_native_context() {
    let line = |n: u32| json!({"kind":"context","text":format!("review line {n:06} with a little more context"),"oldLine":n,"newLine":n});
    for n in [1053, 12000] {
        let before = n / 2;
        let at = before + 1;
        let rows: Vec<_> = (1..=n)
            .map(|i| line(if i <= before { i } else { i + 100 }))
            .collect();
        let base = json!({"snapshot":"test","path":"a","binary":false,"truncated":false,"notes":[],"rows":rows,"gaps":[{"beforeRow":before,"oldLine":at,"newLine":at,"count":100}]});
        let additions = json!((at..at + 100).map(line).collect::<Vec<_>>());
        let mut expected: GitReviewResult = serde_json::from_value(base.clone()).unwrap();
        expand_context(
            &mut expected,
            at,
            at,
            100,
            serde_json::from_value(additions.clone()).unwrap(),
        )
        .unwrap();
        crate::conversation_perf_tests::compare(&format!("expand_{n}"), |fast| {
            let mut workspace = Workspace::default();
            workspace.set_review(base.clone());
            let extra = additions.clone();
            let start = std::time::Instant::now();
            if fast {
                workspace.insert_context(at, at, 100, extra).unwrap();
            } else {
                let mut review: GitReviewResult = serde_json::from_value(base.clone()).unwrap();
                let add: Vec<GitReviewRow> = serde_json::from_value(extra).unwrap();
                workspace.code.inserted(&add);
                expand_context(&mut review, at, at, 100, add).unwrap();
                workspace.review = json!(review);
                workspace.index_gaps();
            }
            let elapsed = start.elapsed();
            let mut value = workspace.review;
            if fast {
                value["rows"] = json!(workspace.patch.rows);
            }
            assert!(
                value == json!(expected),
                "review mismatch after expanding {n} rows, fast={fast}"
            );
            elapsed
        });
    }
}

#[test]
fn invalid_patch_stays_readable_but_rejects_context_like_the_full_decoder() {
    let mut workspace = Workspace::default();
    let value = json!({"path":"a","snapshot":"s","binary":false,"truncated":false,"notes":[],"rows":[{"text":"legacy"}],"gaps":[{"beforeRow":0,"oldLine":1,"newLine":1,"count":1}]});
    let error = serde_json::from_value::<GitReviewResult>(value.clone())
        .unwrap_err()
        .to_string();
    workspace.set_review(value);
    assert_eq!(workspace.insert_context(1, 1, 1, json!([])), Err(error));
    assert_eq!(workspace.patch.rows[0].text, "legacy");
    assert_eq!(workspace.context_rows, 0);
}

#[test]
fn typed_context_matches_full_rebuild_and_restores_the_cached_base() {
    use arco_proto::rpc::{GitReviewResult, GitReviewRow, GitReviewRowKind};
    let row = |n| GitReviewRow {
        old_line: Some(n),
        new_line: Some(n + 7),
        text: format!("内容 {n}"),
        kind: GitReviewRowKind::Context,
    };
    let mut seed = 29u32;
    for round in 0..8 {
        let mut app = Conversation::default();
        app.read_diff("a".into(), None, None);
        let base = json!({"snapshot":"test","path":"a","binary":false,"truncated":false,"notes":[],"rows":[row(1),row(82)],"gaps":[{"beforeRow":1,"oldLine":2,"newLine":9,"count":80}]});
        app.receive_reply(app.product.next, base.clone());
        let mut full: GitReviewResult = serde_json::from_value(base.clone()).unwrap();
        for step in 0..48 {
            if full.gaps.is_empty() {
                break;
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let gap = &full.gaps[seed as usize % full.gaps.len()];
            let remaining = gap.count.unwrap();
            let at = (seed >> 8) % remaining;
            let start = gap.old_line + at;
            let count = (1 + (seed >> 16) % 7).min(remaining - at);
            let mut additions: Vec<_> = (start..start + count).map(row).collect();
            if (step + round) % 5 == 0 {
                additions[0].new_line = None;
            }
            let result = app
                .workspace
                .insert_context(start, start + 7, count, json!(additions));
            let expected = expand_context(&mut full, start, start + 7, count, additions);
            assert_eq!(result, expected.map(|_| ()));
            assert_eq!(app.workspace.patch.rows, full.rows);
            assert_eq!(app.workspace.patch.largest, largest_lines(&full.rows));
            assert_eq!(app.workspace.review["gaps"], json!(full.gaps));
            if step % 3 == 0 {
                app.workspace_reply("workspace:review",app.workspace.detail_revision,json!({"snapshot":"test","path":"a","binary":false,"truncated":true,"rows":[],"gaps":[],"notes":[]}));
                assert_eq!(app.workspace.patch.rows, full.rows);
            }
        }
        app.read_file("b".into());
        app.read_diff("a".into(), None, None);
        assert_eq!(json!(app.workspace.patch.rows), base["rows"]);
        assert_eq!(app.workspace.review["gaps"], base["gaps"]);
        assert_eq!(app.workspace.patch.largest, [82, 89]);
    }
}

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
    assert_eq!(json!(app.workspace.patch.rows), rows);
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
    assert_eq!(json!(app.workspace.patch.rows), rows);
    assert_eq!(app.workspace.review["truncated"], true);
    app.read_diff("a.rs".into(), None, None);
    assert_eq!(app.workspace.review["truncated"], true);
    let changed = json!([{"kind":"removed","text":"y","oldLine":1,"newLine":null}]);
    app.receive_reply(
        app.product.next,
        json!({"path":"a.rs","snapshot":"s2","rows":changed,"gaps":[]}),
    );
    assert_eq!(json!(app.workspace.patch.rows), changed);
}

#[test]
fn reopening_a_folded_context_keeps_the_first_saves_other_line() {
    for (side, line, other) in [("old", 41, 48), ("new", 48, 41)] {
        let mut app = Conversation::default();
        app.read_diff("a".into(), None, None);
        let patch = json!({"path":"a","snapshot":"s","binary":false,"truncated":false,"notes":[],
            "rows":[{"kind":"context","text":"base","oldLine":42,"newLine":49}],
            "gaps":[{"beforeRow":0,"oldLine":41,"newLine":48,"count":1}]});
        app.receive_reply(app.product.next, patch);
        app.workspace
            .insert_context(
                41,
                48,
                1,
                json!([
                    {"kind":"context","text":"expanded","oldLine":41,"newLine":48}
                ]),
            )
            .unwrap();
        app.workspace.selection = Some((side.into(), line, line));
        app.workspace.note = "unsent".into();
        app.read_file("other".into());
        app.read_diff("a".into(), None, None);
        assert_eq!(app.workspace.context_rows, 0);
        assert_eq!(app.workspace.patch.rows.len(), 1);
        assert!(app.workspace.note_attempt.is_none());
        app.save_note();
        let params = &app.workspace.note_attempt.as_ref().unwrap().0;
        assert_eq!(params["contextLine"], other);
        assert_eq!(params["startLine"], line);
    }
}

#[test]
fn cached_patch_restores_latest_notes_and_original_rows_after_expansion() {
    let mut app = Conversation::default();
    app.read_diff("a".into(), None, None);
    let base = json!({"path":"a","snapshot":"s","rows":[{"kind":"context","text":"base","oldLine":2,"newLine":2}],"gaps":[{"beforeRow":0,"oldLine":1,"newLine":1,"count":1}],"binary":false,"truncated":false,"notes":[]});
    app.receive_reply(app.product.next, base.clone());
    app.workspace
        .insert_context(
            1,
            1,
            1,
            json!([{"kind":"context","text":"expanded","oldLine":1,"newLine":1}]),
        )
        .unwrap();
    let notes = json!([{"id":"recent","text":"look here"}]);
    app.workspace_reply(
        "workspace:review",
        app.workspace.detail_revision,
        json!({"snapshot":"s","rows":[],"gaps":[],"notes":notes,"truncated":true}),
    );
    assert_eq!(app.workspace.patch.rows[0].text, "expanded");
    app.read_file("other".into());
    app.read_diff("a".into(), None, None);
    assert_eq!(app.workspace.review["notes"], notes);
    assert_eq!(json!(app.workspace.patch.rows), base["rows"]);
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
    app.workspace.set_review(json!({"snapshot":"old","rows":[{"kind":"context","text":"expanded"}],"gaps":[],"notes":[]}));
    let selection = app.workspace.selection_generation();
    app.refresh_git();
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"old","rows":[],"gaps":[],"notes":[]}),
    );
    assert_eq!(app.workspace.patch.rows[0].text, "expanded");
    assert_eq!(app.workspace.context_rows, 12);
    assert_eq!(app.workspace.selection_generation(), selection);
    app.workspace.note_jump = Some(("new".into(), 12));
    app.refresh_open_workspace();
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"new","rows":[],"gaps":[],"notes":[]}),
    );
    assert_eq!(app.workspace.context_rows, 0);
    assert!(app.workspace.patch.rows.is_empty());
    assert_ne!(app.workspace.selection_generation(), selection);
    assert!(app.workspace.note_jump.is_none());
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
    assert_eq!(app.workspace.prepared, 1);
    app.save_note();
    assert!(!app.note_pending());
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
