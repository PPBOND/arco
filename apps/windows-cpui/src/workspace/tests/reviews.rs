use super::*;

#[test]
fn expanded_notes_virtualize_mixed_heights_and_keep_actions_on_their_rows() {
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.review_notes_bar(ui);
        }
    }
    let mut app = Conversation::default();
    app.selected = "chat".into();
    app.workspace.detail = Detail::File { blame: false };
    app.workspace.path = "a.rs".into();
    app.workspace.notes_open = true;
    let mut notes: Vec<_> = (1..=500)
        .map(|n| {
            json!({
                "id":format!("n{n}"), "snapshot":"now", "side":"source", "path":"a.rs",
                "startLine":n, "endLine":n, "text":"note\n".repeat(if n % 3 == 1 { 6 } else { 1 })
            })
        })
        .collect();
    notes[0]["snapshot"] = json!("old");
    app.workspace.file["review"] = json!({"snapshot":"now","notes":notes});
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 400.);
    let stage = assets::t("review.toComposer");
    assert!(d.node(Role::Button, "1").is_disabled());
    assert!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.label() == Some(stage))
            .count()
            < 12
    );
    d.click(Role::Button, stage);
    assert_eq!(d.app.0.product.composer.reviews["chat"][0].id(), "n1");

    d.ctx.input.pointer = Some((300., 100.));
    d.ctx.input.scroll = 100_000.;
    d.frame();
    d.frame();
    d.click(Role::Button, "500");
    assert_eq!(d.app.0.workspace.note_jump, Some(("source".into(), 500)));
}

#[test]
fn upper_confirmation_owns_escape_before_file_and_git_notes() {
    use cpui::{Key, accesskit::Role};
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.review_composer(ui);
            self.0.dialogs(ui);
        }
    }
    for git in [false, true] {
        let mut app = trace_fixture();
        if git {
            app.read_diff("file.rs".into(), None, None);
            app.receive_reply(
                app.product.next,
                json!({"snapshot":"diff","notes":[],"gaps":[],"rows":[]}),
            );
        }
        let selection = (if git { "new" } else { "source" }.into(), 1, 1);
        app.workspace.selection = Some(selection.clone());
        app.workspace.note = "Unsent note".into();
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
        d.app.0.product.dialogs.confirm = Some(("quit", json!({"work":[]}), "Quit?".into()));
        for _ in 0..3 {
            d.frame();
        }
        assert_eq!(d.last(Role::Dialog).label(), Some("Quit?"));
        d.key(Key::Escape);
        d.frame();
        assert!(d.app.0.product.dialogs.confirm.is_none());
        assert_eq!(d.app.0.workspace.selection, Some(selection));
        assert_eq!(d.app.0.workspace.note, "Unsent note");
        d.key(Key::Escape);
        d.frame();
        assert!(d.app.0.workspace.selection.is_none());
        assert_eq!(d.app.0.workspace.note, "Unsent note");
    }
}

#[test]
fn review_click_waits_for_save_but_not_for_agent_or_background_reads() {
    use cpui::accesskit::Role;
    struct Lines(Conversation);
    impl cpui::App for Lines {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            for line in 1..=3 {
                self.0.review_gutter(ui, "source", line, 40.);
            }
            self.0.note_drag_end(ui);
        }
    }
    let mut app = trace_fixture();
    let mut thread = crate::render_tests::conversation_fixture()
        .product
        .thread
        .take()
        .unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    app.product.thread = Some(thread);
    app.refresh_open_workspace();
    let mut d = crate::test_driver::Driver::new(Lines(app));
    d.click(Role::Button, "1");
    assert_eq!(d.app.0.workspace.selection.as_ref().unwrap().1, 1);
    d.app.0.workspace.note = "saving".into();
    d.app.0.save_note();
    let id = d.app.0.product.next;
    d.click(Role::Button, "2");
    assert_eq!(d.app.0.workspace.selection.as_ref().unwrap().1, 1);
    assert_eq!(d.app.0.workspace.after_save.as_ref().unwrap().1, 2);
    d.app
        .0
        .receive_reply(id, json!({"id":"n1","text":"saving"}));
    assert_eq!(d.app.0.workspace.selection.as_ref().unwrap().1, 2);
    assert!(d.app.0.workspace.note.is_empty());
    d.app.0.workspace.note = "keep".into();
    d.app.0.save_note();
    let retry = d.app.0.product.next;
    d.click(Role::Button, "3");
    d.app.0.reject_reply(retry, "busy".into(), "failed".into());
    assert_eq!(d.app.0.workspace.selection.as_ref().unwrap().1, 2);
    assert_eq!(d.app.0.workspace.note, "keep");
    assert!(d.app.0.workspace.after_save.is_none());
}

#[test]
fn note_receipts_clear_only_the_submitted_draft_and_prevent_duplicate_sends() {
    let mut app = Conversation::default();
    app.read_file("file.rs".into());
    let mut preview = text("file.rs");
    preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "first".into();
    app.save_note();
    let first = app.product.next;
    assert!(app.note_pending());
    app.save_note();
    assert_eq!(app.product.next, first);
    app.workspace.note = "second".into();
    app.workspace.selection = Some(("source".into(), 2, 2));
    app.receive_reply(first, json!({"id":"first","text":"first"}));
    assert_eq!(app.workspace.note, "second");
    assert_eq!(app.workspace.selection, Some(("source".into(), 2, 2)));
    assert_eq!(
        app.workspace.file["review"]["notes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    app.save_note();
    app.receive_reply(app.product.next, json!({"id":"second","text":"second"}));
    assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
    assert_eq!(
        app.workspace.file["review"]["notes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn an_unchanged_note_retry_keeps_its_idempotency_identifier() {
    let mut app = Conversation::default();
    app.read_file("file.rs".into());
    let mut preview = text("file.rs");
    preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "note".into();
    app.save_note();
    let first = app.workspace.note_attempt.as_ref().unwrap().1.clone();
    app.reject_reply(
        app.product.next,
        "delivery_unknown".into(),
        "timeout".into(),
    );
    assert_eq!(app.workspace.note, "note");
    app.save_note();
    assert_eq!(app.workspace.note_attempt.as_ref().unwrap().1, first);
    app.reject_reply(app.product.next, "fixture".into(), "failed".into());
    app.workspace.note = "edited".into();
    app.save_note();
    assert_ne!(app.workspace.note_attempt.as_ref().unwrap().1, first);
}

#[test]
fn expanded_context_notes_map_the_first_line_on_either_side_in_both_directions() {
    for (side, base, other) in [("old", 41, 48), ("new", 48, 41)] {
        for (start, end) in [(base, base), (base, base + 1), (base + 1, base)] {
            let mut app = Conversation::default();
            app.read_diff("file.rs".into(), None, None);
            app.receive_reply(
                app.product.next,
                json!({"snapshot":"context","notes":[],"gaps":[],"rows":[
                    {"kind":"context","oldLine":41,"newLine":48,"text":"expanded first"},
                    {"kind":"context","oldLine":42,"newLine":49,"text":"expanded second"}
                ]}),
            );
            app.workspace.selection = Some((side.into(), start, end));
            app.workspace.note = "context note".into();
            app.save_note();
            let params = &app.workspace.note_attempt.as_ref().unwrap().0;
            assert_eq!(params["contextLine"], other);
            assert_eq!(params["startLine"], start.min(end));
            assert_eq!(params["endLine"], start.max(end));
            let id = app.product.next;
            app.receive_reply(id, json!({"text":"context note"}));
            assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        }
    }
}

#[test]
fn an_acknowledged_attempt_is_not_reused_after_the_draft_was_edited() {
    let mut app = Conversation::default();
    app.read_file("file.rs".into());
    let mut preview = text("file.rs");
    preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "first".into();
    app.save_note();
    let first = app.workspace.note_attempt.as_ref().unwrap().1.clone();
    app.workspace.note = "second".into();
    app.receive_reply(app.product.next, json!({"id":first,"text":"first"}));
    assert_eq!(app.workspace.note, "second");
    assert!(app.workspace.note_attempt.is_none());
    app.workspace.note = "first".into();
    app.save_note();
    assert_ne!(app.workspace.note_attempt.as_ref().unwrap().1, first);
}

#[cfg(windows)]
#[test]
fn returning_from_a_file_preview_keeps_the_tree_and_discards_its_late_reply() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.open = true;
    app.workspace.tab = "files".into();
    app.workspace.cwd = "C:/fixture".into();
    app.read_file("src/file.rs".into());
    let old_request = app.product.next;
    let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
    d.click(cpui::accesskit::Role::Button, assets::t("files.back"));
    assert!(d.app.0.workspace.open);
    assert_eq!(d.app.0.workspace.tab, "files");
    assert_eq!(d.app.0.workspace.cwd, "C:/fixture");
    assert_eq!(d.app.0.workspace.detail, Detail::Empty);
    d.app.0.receive_reply(old_request, text("src/file.rs"));
    assert!(d.app.0.workspace.file.is_null());
    assert_eq!(d.app.0.workspace.detail, Detail::Empty);
}

#[cfg(windows)]
#[test]
fn failed_details_keep_the_reload_control_and_current_target() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_ui(ui);
        }
    }
    for target in 0..3 {
        let mut app = Conversation::default();
        match target {
            0 => app.read_file("file.rs".into()),
            1 => app.read_diff("file.rs".into(), None, None),
            _ => app.open_commit("commit".into()),
        }
        app.reject_reply(app.product.next, "fixture".into(), "fixture failure".into());
        let mode = app.workspace.detail.clone();
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.label() == Some("fixture failure")
                    || n.value() == Some("fixture failure"))
        );
        let before = d.app.0.product.next;
        d.click(
            cpui::accesskit::Role::Button,
            crate::assets::t("git.reload"),
        );
        assert!(d.app.0.product.next > before);
        assert_eq!(d.app.0.workspace.detail, mode);
        assert!(d.app.0.workspace.error.is_empty());
    }
}

#[test]
fn directory_browsing_skips_status_and_file_switches_share_one_query() {
    let mut app = Conversation::default();
    app.show_workspace_at("files", "C:/work".into());
    assert!(!app.status_in_flight());
    app.refresh_workspace_after_turn(Some("C:/work"));
    assert!(!app.status_in_flight());
    app.read_file("one.rs".into());
    app.read_file("two.rs".into());
    assert_eq!(
        app.product
            .pending
            .values()
            .filter(|p| matches!(p, Pending::Data("workspace:status", ..)))
            .count(),
        1
    );
}

#[test]
fn a_turn_ending_in_the_open_folder_reads_its_status_and_shown_file_again_in_place() {
    let mut app = Conversation::default();
    app.show_workspace_at("files", "C:/work".into());
    app.read_file("a.rs".into());
    app.receive_reply(app.product.next, text("a.rs"));
    let revision = app.workspace.detail_revision;
    let keys = |app: &Conversation| {
        app.product
            .pending
            .values()
            .filter_map(|pending| match pending {
                Pending::Data(key, ..) => Some(*key),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let before = app.product.pending.len();
    app.refresh_workspace_after_turn(Some("C:/elsewhere"));
    app.refresh_workspace_after_turn(None);
    assert_eq!(app.product.pending.len(), before);
    app.refresh_workspace_after_turn(Some("c:\\work\\"));
    let keys = keys(&app);
    assert!(keys.contains(&"workspace:status"), "{keys:?}");
    assert!(keys.contains(&"workspace:file"), "{keys:?}");
    assert_eq!(app.workspace.detail_revision, revision);
    assert!(!app.workspace.lines.is_empty());
}

#[cfg(not(windows))]
#[test]
fn a_workspace_without_a_watcher_resumes_once_after_side_chat() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_ui(ui);
        }
    }
    let mut app = trace_fixture();
    app.workspace.tab = "files".into();
    app.workspace.open = true;
    app.selected = "codex:fixture".into();
    app.open_side_chat();
    assert!(app.workspace.side_paused);
    app.close_side_chat();
    let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
    assert!(!d.app.0.workspace.side_paused);
    d.frame();
    let reads = d
        .app
        .0
        .product
        .pending
        .values()
        .filter(|request| matches!(request, Pending::Data("workspace:file", ..)));
    assert_eq!(reads.count(), 1);
}

#[cfg(windows)]
#[test]
fn btw_pauses_workspace_reads_and_refreshes_once_after_the_watch_is_rearmed() {
    let mut app = Conversation::default();
    app.selected = "codex:fixture".into();
    app.drafts.insert(app.selected.clone(), "Main draft".into());
    app.workspace.open = true;
    app.workspace.tab = "changes".into();
    app.workspace.cwd = "C:/repo".into();
    app.workspace.path = "a.rs".into();
    app.workspace.detail = Detail::WorktreeReview;
    app.workspace.note = "Unsent review note".into();
    app.workspace.selection = Some(("new".into(), 1, 1));
    app.workspace.review = json!({"snapshot":"shown"});
    let everything = || Some(crate::workspace_watch::Changed::everything());
    let revision = app.workspace.detail_revision;
    app.open_side_chat();
    assert!(app.workspace.open && app.workspace.side_paused);
    app.workspace_watch_update(everything(), true);
    app.refresh_workspace_after_turn(Some("C:/repo"));
    app.refresh_workspace_after_history("C:/repo");
    app.workspace_reply("workspace:status", app.workspace.revision,
            json!({"isRepo":true,"root":"C:/repo","dirty":true,"files":[{"path":"b.rs","status":"untracked"}]}));
    assert!(app.product.pending.is_empty());
    assert_eq!(app.workspace.path, "a.rs");
    app.close_side_chat();
    app.workspace_watch_update(None, true);
    assert!(app.product.pending.is_empty());
    app.workspace_watch_update(everything(), false);
    assert!(!app.workspace.side_paused);
    let count = app
        .product
        .pending
        .values()
        .filter(|pending| {
            matches!(
                pending,
                Pending::Data("workspace:status" | "workspace:review", ..)
            )
        })
        .count();
    assert_eq!(count, 2);
    let after = app.product.next;
    app.workspace_watch_update(None, false);
    assert_eq!(app.product.next, after);
    assert_eq!(app.workspace.detail_revision, revision);
    assert_eq!(app.workspace.path, "a.rs");
    assert_eq!(app.workspace.note, "Unsent review note");
    assert_eq!(
        app.workspace
            .selection
            .as_ref()
            .map(|selection| selection.1),
        Some(1)
    );
    assert_eq!(app.drafts[&app.selected], "Main draft");
}

#[test]
fn review_enter_saves_once_and_respects_composition_and_line_breaks() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
            self.0.workspace.note_anchor = Some(ui.button("25").ghost().small().response());
            self.0.review_composer(ui);
        }
    }
    let mut app = Conversation::default();
    app.read_diff("file.rs".into(), None, None);
    app.receive_reply(
        app.product.next,
        json!({"snapshot":"diff","notes":[],"gaps":[],"rows":[
            {"kind":"add","newLine":25,"text":"bool not_applied = false;"}
        ]}),
    );
    app.workspace.selection = Some(("new".into(), 25, 25));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 440., 300.);
    d.ctx.set_window_focused(true);
    d.frame();
    d.key(cpui::Key::Enter);
    assert!(d.app.0.workspace.note_attempt.is_none());
    d.type_text("这里是否有必要？");
    assert_eq!(d.app.0.workspace.note, "这里是否有必要？");
    d.ctx.input.preedit = "pin".to_owned();
    d.key(cpui::Key::Enter);
    assert!(d.app.0.workspace.note_attempt.is_none());
    d.ctx.input.preedit.clear();
    d.frame();
    d.ctx.input.shift = true;
    d.key(cpui::Key::Enter);
    d.ctx.input.shift = false;
    assert!(d.app.0.workspace.note_attempt.is_none());
    d.type_text("io_result 承担了太多责任。");
    d.frame();
    let body = "这里是否有必要？\nio_result 承担了太多责任。";
    assert_eq!(d.app.0.workspace.note, body);
    crate::render_tests::save(&d.r, "diff-comment");
    d.ctx.set_theme(cpui::Theme {
        motion: 0.,
        ..cpui::Theme::dark()
    });
    d.frame();
    crate::render_tests::save(&d.r, "diff-comment-dark");
    d.app.0.workspace.note_blocked = true;
    d.key(cpui::Key::Enter);
    assert!(d.app.0.workspace.note_attempt.is_none());
    d.app.0.workspace.note_blocked = false;
    d.key(cpui::Key::Enter);
    let params = &d.app.0.workspace.note_attempt.as_ref().unwrap().0;
    assert_eq!(params["text"], body);
    assert_eq!(params["startLine"], 25);
    assert_eq!(params["side"], "new");
    let sent = d.app.0.product.next;
    d.key(cpui::Key::Enter);
    assert_eq!(d.app.0.product.next, sent);
}
