use super::*;
use crate::workspace::preview::RECENT_FILES;

fn document(path: &str, text: &str, language: &str) -> Value {
    let mut value = file(
        path,
        FilePreviewContent::Text {
            text: text.into(),
            language: Some(language.into()),
            truncated: false,
        },
    );
    value["resolvedPath"] = json!(["C:/repo/", path].concat());
    value["review"] = json!({"snapshot":text,"lastLine":text.lines().count(),"notes":[]});
    value
}
fn source(path: &str, text: &str) -> Value {
    document(path, text, "rust")
}
fn versioned(path: &str, text: &str, language: &str) -> Value {
    let mut file = document(path, text, language);
    file["review"]["snapshot"] = json!("s1");
    file
}
fn confirmation(mut file: Value) -> Value {
    file["review"]["textOmitted"] = json!(true);
    file["content"]["text"] = json!("");
    file
}
fn repository() -> Conversation {
    let mut app = Conversation::default();
    app.workspace.open = true;
    app.workspace.tab = "files".into();
    app.workspace.cwd = "C:/repo".into();
    app.workspace.status = json!({"isRepo":true,"root":"C:/repo"});
    app
}
fn show(app: &mut Conversation, value: Value) {
    app.read_file(value["path"].as_str().unwrap().into());
    app.receive_reply(app.product.next, value);
}
/// Long enough for a worker, with a heading that only this version has.
fn long(version: &str) -> String {
    let body = "Some words to read.\n\n".repeat(400);
    ["# Intro\n\n", &body, "## ", version, "\n\nlast\n"].concat()
}

#[test]
fn a_file_confirmation_moves_the_text_and_updates_the_review() {
    let mut app = repository();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let mut request = || {
        let crate::backend::Command::Rpc(_, "workspace.readFile", params) =
            commands.try_recv().unwrap()
        else {
            panic!("expected a file read");
        };
        assert!(commands.try_recv().is_err(), "one request per open");
        params
    };
    let body = long("First");
    let first = versioned("a.md", &body, "markdown");
    show(&mut app, first.clone());
    app.finish_preview();
    assert!(request().get("knownSnapshot").is_none());
    let ptr = app.workspace.file["content"]["text"]
        .as_str()
        .unwrap()
        .as_ptr();
    show(&mut app, source("b.rs", "b"));
    assert!(request().get("knownSnapshot").is_none());
    app.read_file("a.md".into());
    assert_eq!(
        request(),
        json!({"cwd":"C:/repo","path":"a.md","knownSnapshot":"s1"})
    );
    let mut current = confirmation(first.clone());
    current["resolvedPath"] = json!("C:/repo/renamed.md");
    current["sizeBytes"] = json!(body.len());
    current["review"]["notes"] = json!([{"id":"n","snapshot":"s1","side":"source",
        "path":"a.md","startLine":1,"endLine":1,"text":"new"}]);
    app.receive_reply(app.product.next, current);
    let file = &app.workspace.file;
    assert_eq!(file["content"]["text"].as_str().unwrap().as_ptr(), ptr);
    assert_eq!(file["content"]["text"], body);
    assert_eq!(file["resolvedPath"], "C:/repo/renamed.md");
    assert_eq!(file["sizeBytes"], body.len() as u64);
    assert!(file["review"].get("textOmitted").is_none());
    assert!(app.workspace.note_marks.contains("source", 1));
    assert!(app.workspace.heading_row("first").is_some());
    assert!(!app.workspace.file_unsettled());
    assert_eq!(app.workspace.prepared, 2);
    // Older hosts ignore the hint and send the whole file.
    app.read_file("a.md".into());
    assert_eq!(request()["knownSnapshot"], "s1");
    app.receive_reply(app.product.next, first);
    assert_eq!(app.workspace.prepared, 2);
    assert_eq!(app.workspace.file["content"]["text"], body);
    assert!(commands.try_recv().is_err());
}

#[test]
fn a_file_confirmation_rebuilds_the_view_when_the_language_changes() {
    let mut app = repository();
    let body = long("New");
    show(&mut app, versioned("a.md", &body, "rust"));
    show(&mut app, source("b.rs", "other"));
    app.read_file("a.md".into());
    let reply = confirmation(versioned("a.md", &body, "markdown"));
    app.receive_reply(app.product.next, reply);
    assert!(app.workspace.preparing.is_some());
    assert_eq!(app.workspace.file["content"]["text"], body);
    assert!(app.workspace.markdown.is_empty());
    // The worker can replace the view between the next request and its reply.
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.request_file_preview();
    let crate::backend::Command::Rpc(_, "workspace.readFile", params) =
        commands.try_recv().unwrap()
    else {
        panic!("expected a file read");
    };
    assert!(params.get("knownSnapshot").is_none());
    app.finish_preview();
    app.receive_reply(app.product.next, versioned("a.md", &body, "markdown"));
    assert!(app.workspace.markdown_open());
    assert!(app.workspace.heading_row("new").is_some());
    assert_eq!(app.workspace.file["content"]["text"], body);
}

#[test]
fn only_versioned_text_larger_than_the_confirmation_sends_a_snapshot() {
    let mut app = repository();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let mut legacy = text("legacy");
    legacy["content"]["text"] = json!("x".repeat(1024));
    let mut sample = |file: Value| {
        show(&mut app, file);
        let crate::backend::Command::Rpc(_, "workspace.readFile", params) =
            commands.try_recv().unwrap()
        else {
            panic!("expected a file read");
        };
        params
    };
    for file in [versioned("empty", "", "rust"), legacy] {
        sample(file.clone());
        assert!(sample(file).get("knownSnapshot").is_none());
    }
    let snapshot = "a".repeat(64);
    for size in [102, 103] {
        let mut file = source("a.rs", &"x".repeat(size));
        file["review"]["snapshot"] = json!(snapshot);
        sample(file.clone());
        assert_eq!(sample(file).get("knownSnapshot").is_some(), size > 102);
    }
}

#[test]
fn late_or_mismatched_file_confirmations_cannot_install_cached_text() {
    let mut app = repository();
    let file = |path: &str| versioned(path, &"same".repeat(100), "rust");
    show(&mut app, file("a.rs"));
    show(&mut app, file("b.rs"));
    app.read_file("a.rs".into());
    let late = app.product.next;
    app.read_file("b.rs".into());
    app.receive_reply(late, confirmation(file("a.rs")));
    assert!(app.workspace.file_unconfirmed);
    assert_eq!(app.workspace.file["path"], "b.rs");
    app.receive_reply(app.product.next, confirmation(file("a.rs")));
    assert!(app.workspace.file.is_null() && !app.workspace.error.is_empty());
    app.read_file("a.rs".into());
    app.receive_reply(app.product.next, confirmation(source("a.rs", "different")));
    assert!(app.workspace.file.is_null() && !app.workspace.error.is_empty());
    app.read_file("a.rs".into());
    app.receive_reply(app.product.next, source("a.rs", ""));
    assert!(app.workspace.lines.is_empty() && app.workspace.error.is_empty());
}

#[test]
fn an_account_change_discards_remembered_files_and_late_confirmations() {
    let mut app = repository();
    app.product.agent = "codex".into();
    app.product.agents = serde_json::from_value(json!([{
        "id":"codex","name":"Codex","kind":"codex","installed":true,
        "auth":{"state":"ok","methods":[],"account":"one"},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    }]))
    .unwrap();
    let first = versioned("a.rs", &"first".repeat(100), "rust");
    show(&mut app, first.clone());
    show(&mut app, source("b.rs", "second"));
    app.read_file("a.rs".into());
    assert!(app.workspace.file_unconfirmed);
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.agents[0].auth.account = Some("two".into());
    app.receive_reply(app.product.next, confirmation(first));
    assert!(app.workspace.file.is_null() && app.workspace.recent_files.is_empty());
    let crate::backend::Command::Rpc(_, "workspace.readFile", params) =
        commands.try_recv().unwrap()
    else {
        panic!("expected a read for the new account");
    };
    assert_eq!(params, json!({"cwd":"C:/repo","path":"a.rs"}));
    assert!(commands.try_recv().is_err());
    let late = app.product.next;
    app.read_file("b.rs".into());
    app.receive_reply(late, source("a.rs", "wrong file"));
    assert!(!app.workspace.file_unconfirmed && app.workspace.lines.is_empty());
    app.receive_reply(app.product.next, source("b.rs", "new"));
    app.product.agents[0].auth.email = Some("other@example.invalid".into());
    app.read_file("b.rs".into());
    assert!(app.workspace.file.is_null());
}

#[test]
fn first_agent_rechecks_the_preview_without_losing_the_link_destination() {
    for markdown in [false, true] {
        let mut app = repository();
        app.workspace.cwd.clear();
        app.product.agent.clear();
        let path = "C:/repo/doc.md";
        app.read_file(path.into());
        let late = app.product.next;
        let mut file = document(path, &long("Destination"), "markdown");
        file["resolvedPath"] = json!(path);
        if markdown {
            app.workspace.markdown_anchor = Some("destination".into());
            app.receive_reply(late, file.clone());
            assert!(app.workspace.preparing.is_some());
        } else {
            app.workspace.note_jump = Some(("source".into(), 17));
        }
        app.product.agent = "codex".into();
        assert!(!app.ensure_preview_owner());
        let fresh = app.product.next;
        assert_ne!(fresh, late);
        if !markdown {
            app.receive_reply(late, source(path, "wrong"));
        }
        assert!(app.workspace.file.is_null());
        app.receive_reply(fresh, file);
        app.finish_preview();
        if markdown {
            assert_eq!(
                app.workspace.markdown_anchor.as_deref(),
                Some("destination")
            );
            assert!(app.workspace.heading_row("destination").is_some());
        } else {
            assert_eq!(app.workspace.note_jump, Some(("source".into(), 17)));
        }
        app.selected = "another".into();
        assert!(!app.ensure_preview_owner());
        assert!(app.workspace.markdown_anchor.is_none() && app.workspace.note_jump.is_none());
    }
}

#[test]
fn switching_agents_rechecks_the_file_before_restoring_its_draft() {
    let mut app = repository();
    app.product.agent = "codex".into();
    let original = versioned("a.rs", &"a".repeat(120), "rust");
    show(&mut app, original.clone());
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "only on a".into();
    app.request_file_preview();
    let late = app.product.next;
    app.product.agent = "other".into();
    app.refresh_open_workspace();
    let fresh = app.product.next;
    assert_eq!(last_key(&app), "workspace:file");
    assert_eq!(app.workspace.path, "a.rs");
    assert!(app.workspace.file.is_null() && app.workspace.lines.is_empty());
    app.receive_reply(late, confirmation(original.clone()));
    assert!(app.workspace.file.is_null());
    app.receive_reply(fresh, original.clone());
    assert_eq!(app.workspace.note, "only on a");
    assert_eq!(app.workspace.selection, Some(("source".into(), 1, 1)));
    show(&mut app, versioned("b.rs", "a", "rust"));
    assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
    show(&mut app, source("a.rs", "new snapshot"));
    assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
    show(&mut app, original);
    assert_eq!(app.workspace.note, "only on a");
}

fn linked_file(target: &str) -> Value {
    let mut file = versioned("link.rs", &"same text\n".repeat(12), "rust");
    file["resolvedPath"] = json!(format!("C:/repo/{target}.rs"));
    file
}

fn save_source_note(app: &mut Conversation, line: u32) -> Value {
    app.workspace.selection = Some(("source".into(), line, line));
    app.workspace.note = "why".into();
    app.save_note();
    let (params, id) = app.workspace.note_attempt.as_ref().unwrap();
    assert_eq!(params["path"], "link.rs");
    assert_eq!(params["resolvedPath"], "C:/repo/a.rs");
    json!({"id":id,"path":"a.rs","snapshot":"s1","side":"source","startLine":line,"endLine":line,"text":"why"})
}

#[test]
fn a_same_text_redirect_blocks_the_draft_even_on_a_cache_confirmation() {
    for cached in [false, true] {
        let mut app = repository();
        show(&mut app, linked_file("a"));
        if cached {
            app.read_file("link.rs".into());
        } else {
            app.request_file_preview();
        }
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.workspace.note = "keep for a".into();
        let read = app.product.next;
        app.receive_reply(read, confirmation(linked_file("b")));
        assert!(app.workspace.note_blocked);
        assert_eq!(app.workspace.note, "keep for a");
        app.save_note();
        assert_eq!(app.product.next, read);
        app.reload_detail();
        app.receive_reply(app.product.next, linked_file("b"));
        assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        show(&mut app, linked_file("a"));
        assert_eq!(app.workspace.note, "keep for a");
        assert!(!app.workspace.note_blocked);
    }
}

#[test]
fn a_source_save_receipt_stays_on_the_original_target_in_both_reply_orders() {
    for save_first in [false, true] {
        let mut app = repository();
        app.selected = "codex:fixture".into();
        show(&mut app, linked_file("a"));
        app.request_file_preview();
        let read = app.product.next;
        let note = save_source_note(&mut app, 1);
        let save = app.product.next;
        let redirected = confirmation(linked_file("b"));
        if save_first {
            app.receive_reply(save, note);
            assert!(app.workspace.note_marks.contains("source", 1));
            app.receive_reply(read, redirected);
        } else {
            app.receive_reply(read, redirected);
            assert!(app.workspace.note_blocked);
            app.receive_reply(save, note);
        }
        assert_eq!(app.workspace.file["resolvedPath"], "C:/repo/b.rs");
        assert_eq!(app.workspace.file["review"]["notes"], json!([]));
        assert!(!app.workspace.note_marks.contains("source", 1));
        assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        let staged = &app.product.composer.reviews["codex:fixture"];
        assert_eq!(staged.len(), 1);
        assert!(staged[0].label(true).starts_with("C:/repo/a.rs:"));
    }
}

#[test]
fn a_rejected_source_save_keeps_the_draft_bound_to_the_confirmed_path() {
    for reject_first in [false, true] {
        let mut app = repository();
        show(&mut app, linked_file("a"));
        app.request_file_preview();
        let read = app.product.next;
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        save_source_note(&mut app, 1);
        let crate::backend::Command::Rpc(save, "workspace.saveReview", params) =
            commands.try_recv().unwrap()
        else {
            panic!("expected a source save");
        };
        assert_eq!(params["resolvedPath"], "C:/repo/a.rs");
        let reject = |app: &mut Conversation| {
            app.reject_reply(
                save,
                "bad_request".into(),
                "The reviewed file target changed. Reopen the file before saving".into(),
            );
        };
        if reject_first {
            reject(&mut app);
            assert_eq!(app.workspace.note, "why");
            assert!(app.workspace.note_blocked);
            app.save_note();
            assert!(commands.try_recv().is_err());
        }
        app.receive_reply(read, linked_file("b"));
        if !reject_first {
            reject(&mut app);
        }
        assert!(app.workspace.note_blocked);
        assert_eq!(app.workspace.note, "why");
        assert_eq!(app.workspace.selection, Some(("source".into(), 1, 1)));
        app.save_note();
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn source_drafts_survive_a_round_trip_and_refuse_to_overwrite_a_full_set() {
    use crate::workspace::review::MAX_DRAFTS;
    use cpui::accesskit::Role;
    struct Line(Conversation);
    impl cpui::App for Line {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.review_gutter(ui, "source", 1, 40.);
            self.0.note_drag_end(ui);
        }
    }
    let mut d = crate::test_driver::Driver::new(Line(repository()));
    let open = |app: &mut Conversation, i| show(app, versioned(&format!("{i}.rs"), "same", "rust"));
    for i in 0..MAX_DRAFTS {
        open(&mut d.app.0, i);
        assert!(d.app.0.workspace.note.is_empty());
        d.click(Role::Button, "1");
        assert!(d.app.0.workspace.selection.is_some());
        d.app.0.workspace.note = format!("draft {i}");
    }
    open(&mut d.app.0, MAX_DRAFTS);
    d.click(Role::Button, "1");
    assert!(d.app.0.workspace.selection.is_none());
    for i in 0..MAX_DRAFTS {
        open(&mut d.app.0, i);
        assert_eq!(d.app.0.workspace.note, format!("draft {i}"));
        assert_eq!(d.app.0.workspace.selection, Some(("source".into(), 1, 1)));
    }
}

#[test]
fn stale_drafts_can_be_copied_and_removed_at_capacity() {
    use crate::test_driver::{Driver, center};
    use crate::workspace::review::MAX_DRAFTS;
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.review_notes_bar(ui);
            self.0.review_gutter(ui, "source", 1, 40.);
            self.0.note_drag_end(ui);
        }
    }
    let mut app = repository();
    show(&mut app, source("a.rs", "initial"));
    for i in 0..MAX_DRAFTS {
        app.workspace.selection = Some(("source".into(), 1, 1));
        app.workspace.note = format!("draft {i}");
        let changed = source("a.rs", &format!("version {i}"));
        app.request_file_preview();
        app.receive_reply(app.product.next, changed.clone());
        assert!(app.workspace.note_blocked);
        app.reload_detail();
        app.receive_reply(app.product.next, changed);
        assert!(app.workspace.note.is_empty());
    }
    let mut d = Driver::with_size(Page(app), 520., 500.);
    d.click(Role::Button, "1");
    d.frame();
    assert!(d.app.0.workspace.selection.is_none() && d.app.0.workspace.drafts_open);
    let copy = d.node(Role::Button, assets::t("common.copy"));
    let copied = d.click_at(center(&copy)).clipboard.or(d.frame().clipboard);
    assert_eq!(copied.as_deref(), Some("draft 0"));
    assert_eq!(d.app.0.workspace.parked_notes.len(), MAX_DRAFTS);
    let remove = if assets::current_language().starts_with("zh") {
        "移除草稿"
    } else {
        "Remove draft"
    };
    d.click(Role::Button, remove);
    d.frame();
    assert_eq!(d.app.0.workspace.parked_notes.len(), MAX_DRAFTS - 1);
    d.click(Role::Button, "1");
    assert!(d.app.0.workspace.selection.is_some());
    assert!(d.app.0.workspace.note.is_empty());
    show(&mut d.app.0, source("a.rs", "version 0"));
    assert_eq!(d.app.0.workspace.note, "draft 1");
}

#[test]
fn git_and_source_retries_stay_with_their_targets() {
    for commit in [None, Some("s1".to_owned())] {
        let mut app = repository();
        app.selected = "codex:one".into();
        let diff = |app: &mut Conversation, old: &str, rows: Value| {
            app.read_diff("link.rs".into(), Some(old.into()), commit.clone());
            app.receive_reply(
                app.product.next,
                json!({"snapshot":"s1","notes":[],"gaps":[],"rows":rows}),
            );
        };
        diff(
            &mut app,
            "old.rs",
            json!([
                {"kind":"context","oldLine":3,"newLine":5,"text":"line"}
            ]),
        );
        app.workspace.selection = Some(("old".into(), 3, 3));
        app.workspace.note = "git".into();
        app.save_note();
        let git = app.workspace.note_attempt.clone().unwrap();
        assert_eq!(git.0["contextLine"], 5);
        app.reject_reply(
            app.product.next,
            "delivery_unknown".into(),
            "timeout".into(),
        );
        show(&mut app, linked_file("a"));
        assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        let source = save_source_note(&mut app, 1);
        app.reject_reply(
            app.product.next,
            "delivery_unknown".into(),
            "timeout".into(),
        );

        // The same destination can be renamed from a different file.
        diff(&mut app, "other.rs", json!([]));
        assert!(app.workspace.note.is_empty() && app.workspace.note_attempt.is_none());
        app.workspace.recent_reviews.clear();
        diff(&mut app, "old.rs", json!([]));
        assert_eq!(app.workspace.note, "git");
        assert_eq!(app.workspace.selection, Some(("old".into(), 3, 3)));
        app.save_note();
        assert_eq!(app.workspace.note_attempt.as_ref(), Some(&git));
        let saved = app.product.next;
        show(&mut app, linked_file("a"));
        assert_eq!(app.workspace.note, "why");
        app.save_note();
        assert_eq!(source["id"], app.workspace.note_attempt.as_ref().unwrap().1);
        app.receive_reply(saved, json!({"id":git.1,"text":"git"}));
        assert!(app.note_pending());
        assert_eq!(app.workspace.note, "why");
        assert!(app.workspace.parked_notes.is_empty());
    }
}

#[test]
fn late_git_receipts_cannot_settle_another_threads_draft() {
    for success in [false, true] {
        let mut app = repository();
        app.selected = "codex:one".into();
        app.read_diff("a.rs".into(), None, None);
        app.receive_reply(
            app.product.next,
            json!({"snapshot":"s1","notes":[],"gaps":[],"rows":[]}),
        );
        let submit = |app: &mut Conversation| {
            app.workspace.selection = Some(("new".into(), 1, 1));
            app.workspace.note = "same".into();
            app.save_note();
            (
                app.product.next,
                app.workspace.note_attempt.as_ref().unwrap().1.clone(),
            )
        };
        let (request, first) = submit(&mut app);
        let revision = app.workspace.detail_revision;
        app.selected = "codex:two".into();
        app.show_workspace_at("changes", "C:/repo".into());
        assert_eq!(app.workspace.detail_revision, revision);
        assert!(app.workspace.note.is_empty() && !app.note_pending());
        let (_, second) = submit(&mut app);
        assert_ne!(first, second);
        if success {
            app.receive_reply(request, json!({"id":first,"text":"same"}));
        } else {
            app.reject_reply(request, "bad_request".into(), "snapshot changed".into());
        }
        assert_eq!(app.workspace.note, "same");
        assert!(app.note_pending() && !app.workspace.note_blocked);
        assert_eq!(app.workspace.note_attempt.as_ref().unwrap().1, second);
        assert_eq!(app.workspace.parked_notes.is_empty(), success);
    }
}

#[test]
fn an_old_owner_receipt_cannot_clear_an_identical_new_thread_draft() {
    let mut app = repository();
    app.selected = "codex:one".into();
    show(&mut app, linked_file("a"));
    let old = save_source_note(&mut app, 1);
    let save = app.product.next;
    app.selected = "codex:two".into();
    app.refresh_open_workspace();
    app.receive_reply(app.product.next, linked_file("a"));
    assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
    let new = save_source_note(&mut app, 1);
    assert_ne!(old["id"], new["id"]);
    app.receive_reply(save, old);
    assert_eq!(app.workspace.note, "why");
    assert!(app.note_pending());
    assert!(app.workspace.parked_notes.is_empty());
    app.receive_reply(app.product.next, new);
    assert!(app.workspace.note.is_empty());
}

#[test]
fn a_save_during_an_owner_change_does_not_reopen_the_submitted_draft() {
    for save_first in [false, true] {
        let mut app = repository();
        app.product.agent = "codex".into();
        show(&mut app, linked_file("a"));
        let note = save_source_note(&mut app, 1);
        let save = app.product.next;
        app.product.agent = "other".into();
        app.refresh_open_workspace();
        let read = app.product.next;
        if save_first {
            app.receive_reply(save, note.clone());
            assert!(app.workspace.file.is_null());
            assert_ne!(app.product.next, read);
            app.receive_reply(read, linked_file("a"));
            assert!(app.workspace.file.is_null());
        } else {
            app.receive_reply(read, linked_file("a"));
            assert_eq!(app.workspace.note, "why");
            assert!(app.note_pending());
            app.save_note();
            assert_eq!(app.product.next, read, "the first save is still pending");
            app.receive_reply(save, note.clone());
            assert!(!app.workspace.note_marks.contains("source", 1));
            assert_ne!(app.product.next, read);
        }
        let mut current = linked_file("a");
        current["review"]["notes"] = json!([note]);
        app.receive_reply(app.product.next, current);
        assert!(app.workspace.note.is_empty() && app.workspace.selection.is_none());
        assert!(app.workspace.note_marks.contains("source", 1));
    }
}

#[test]
fn an_older_file_read_keeps_confirmed_saves_and_other_windows_notes_once() {
    let mut app = repository();
    show(&mut app, linked_file("a"));
    app.request_file_preview();
    let read = app.product.next;
    let first = save_source_note(&mut app, 1);
    app.receive_reply(app.product.next, first.clone());
    let second = save_source_note(&mut app, 2);
    app.receive_reply(app.product.next, second.clone());
    let mut reply = confirmation(linked_file("a"));
    let other = json!({"id":"other","path":"a.rs","snapshot":"s1","side":"source","startLine":3,"endLine":3,"text":"other"});
    reply["review"]["notes"] = json!([first, other]);
    app.receive_reply(read, reply);
    assert_eq!(
        app.workspace.file["review"]["notes"],
        json!([first, other, second])
    );
    for line in 1..=3 {
        assert!(app.workspace.note_marks.contains("source", line));
    }
}

#[test]
fn returning_to_a_file_reuses_its_content_and_still_asks_the_core() {
    let mut app = repository();
    show(&mut app, source("a.rs", "let a = 1;\n"));
    show(&mut app, source("b.rs", "let b = 2;\n"));
    app.read_file("a.rs".into());
    assert_eq!(app.workspace.lines, ["let a = 1;"]);
    assert_eq!(app.workspace.file["path"], "a.rs");
    assert!(app.workspace.file_unconfirmed);
    assert_eq!(last_key(&app), "workspace:file");
    // Notes can come from another window. They do not need the text prepared again.
    let mut current = source("a.rs", "let a = 1;\n");
    current["review"]["notes"] = json!([{"id":"n","snapshot":"let a = 1;\n","side":"source",
        "path":"a.rs","startLine":1,"endLine":1,"text":"why"}]);
    app.receive_reply(app.product.next, current);
    assert!(!app.workspace.file_unconfirmed);
    assert!(app.workspace.note_marks.contains("source", 1));
    assert_eq!(app.workspace.blame_prefetch.is_some(), spare_cores());
    assert_eq!(app.workspace.prepared, 2, "a.rs and b.rs, each once");
}

#[test]
fn returning_during_highlighting_reuses_the_visible_source_rows() {
    let mut app = repository();
    let body = "let value = 1;\n".repeat(300);
    show(&mut app, source("a.rs", &body));
    let view = &mut app.workspace.code.source;
    view.get(0, "let value = 1;").unwrap();
    assert_eq!(view.on_demand, 1);
    show(&mut app, source("b.rs", "other"));
    show(&mut app, source("a.rs", &body));
    assert!(!app.workspace.code_pending);
    let view = &mut app.workspace.code.source;
    assert_eq!(view.on_demand, 1);
    view.get(0, "let value = 1;").unwrap();
    assert_eq!(view.on_demand, 1);
    show(&mut app, source("b.rs", "other"));
    show(&mut app, source("a.rs", "changed"));
    assert_eq!(app.workspace.lines, ["changed"]);
    assert_eq!(app.workspace.code.source.on_demand, 0);
}

#[test]
fn a_remembered_file_gives_way_to_what_the_core_reads() {
    let mut app = repository();
    show(&mut app, source("a.rs", "old"));
    show(&mut app, source("b.rs", "b"));
    app.read_file("a.rs".into());
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.receive_reply(app.product.next, source("a.rs", "new"));
    assert_eq!(app.workspace.lines, ["new"]);
    assert!(app.workspace.note_blocked, "the selected line may be gone");
    app.read_file("b.rs".into());
    assert_eq!(app.workspace.lines, ["b"]);
    app.reject_reply(app.product.next, "bad_request".into(), "gone".into());
    assert!(app.workspace.file.is_null() && app.workspace.lines.is_empty());
    assert_eq!(app.workspace.error, "gone");
}

#[test]
fn remembered_files_keep_to_their_folder_path_and_reload() {
    let mut app = repository();
    show(&mut app, source("a.rs", "a"));
    app.read_file("sub/a.rs".into());
    assert!(app.workspace.file.is_null() && app.workspace.lines.is_empty());
    app.read_file("a.rs".into());
    let late = app.product.next;
    app.reload_detail();
    assert!(app.workspace.file.is_null(), "a reload starts empty");
    app.receive_reply(late, source("a.rs", "late"));
    assert!(app.workspace.file.is_null());
    app.receive_reply(app.product.next, source("a.rs", "a"));
    app.show_workspace_at("files", "C:/other".into());
    app.read_file("a.rs".into());
    assert!(app.workspace.file.is_null() && app.workspace.recent_files.is_empty());
}

#[test]
fn remembered_files_stay_within_their_count_and_bytes() {
    let mut app = repository();
    for path in ["a", "b", "c", "d", "e"] {
        show(&mut app, source(path, path));
    }
    assert_eq!(app.workspace.recent_files.len(), RECENT_FILES);
    app.read_file("a".into());
    assert!(app.workspace.file.is_null(), "the oldest is gone");
    // The largest text the core sends, in lines of 64 bytes: two of them fit.
    let large = [&"x".repeat(63), "\n"].concat().repeat(4096);
    for path in ["f", "g", "h", "i"] {
        show(&mut app, source(path, &large));
    }
    assert_eq!(app.workspace.recent_files.len(), 2);
    // Few bytes, but an entry for each of its lines.
    show(&mut app, source("lines", &"\n".repeat(50_000)));
    app.read_file("i".into());
    assert!(
        app.workspace.file_unconfirmed,
        "the oversized file spared the others"
    );
    assert_eq!(app.workspace.recent_files.len(), 1);
    // While the source list draws it holds the lines, and a click in it can leave the file.
    app.receive_reply(app.product.next, source("i", "n"));
    app.workspace.lines.clear();
    app.open_commit("c".into());
    assert_eq!(
        app.workspace.recent_files.len(),
        1,
        "no incomplete preview was added"
    );
}

#[test]
fn pictures_are_never_remembered() {
    let mut app = repository();
    show(
        &mut app,
        file(
            "a.png",
            FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: "data".into(),
                full_size: None,
            },
        ),
    );
    show(&mut app, document("doc.md", "![art](a.png)", "markdown"));
    assert!(app.workspace.recent_files.is_empty());
    // A document names its pictures. What they decode to stays with the conversation.
    let holds = |block: &Block| matches!(block.content(), Block::Image(_));
    assert!(!app.workspace.markdown.iter().any(holds));
    assert!(
        app.workspace
            .markdown
            .iter()
            .any(|block| matches!(block.content(), Block::InlineImage { .. }))
    );
}

#[test]
fn a_comment_waits_until_the_core_has_confirmed_the_text() {
    let mut app = repository();
    show(&mut app, source("a.rs", "a"));
    show(&mut app, source("b.rs", "b"));
    app.read_file("a.rs".into());
    let read = app.product.next;
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "why".into();
    app.save_note();
    assert_eq!(app.product.next, read, "nothing was sent");
    assert_eq!(app.workspace.note, "why");
    app.receive_reply(read, source("a.rs", "a"));
    app.save_note();
    assert!(app.note_pending());
}

#[test]
fn a_failed_read_outlives_an_older_reply_still_being_prepared() {
    let mut app = repository();
    // First with nothing on show, then with an older version there.
    for shown in [false, true] {
        if shown {
            show(&mut app, document("doc.md", "# Old", "markdown"));
        } else {
            app.read_file("doc.md".into());
        }
        app.refresh_open_workspace();
        app.receive_reply(
            app.product.next,
            document("doc.md", &long("First"), "markdown"),
        );
        assert!(app.workspace.preparing.is_some());
        app.refresh_open_workspace();
        app.reject_reply(app.product.next, "bad_request".into(), "gone".into());
        app.finish_preview();
        assert!(app.workspace.heading_row("first").is_none());
        assert_eq!(app.workspace.file.is_null(), !shown);
        assert_eq!(app.workspace.error, "gone");
        app.read_file("other.rs".into());
        assert!(app.workspace.recent_files.is_empty(), "it may be gone");
    }
}

#[test]
fn invalid_preview_cancels_pending_markdown_and_blocks_the_cached_selection() {
    let mut app = repository();
    show(&mut app, document("doc.md", "# Old", "markdown"));
    show(&mut app, source("other.rs", "other"));
    app.read_file("doc.md".into());
    app.workspace.selection = Some(("source".into(), 1, 1));
    app.workspace.note = "keep".into();
    app.receive_reply(
        app.product.next,
        document("doc.md", &long("Late"), "markdown"),
    );
    assert!(app.workspace.preparing.is_some() && app.workspace.file_unconfirmed);
    app.refresh_open_workspace();
    app.receive_reply(app.product.next, json!({"content":{"kind":"invalid"}}));
    app.finish_preview();
    assert!(app.workspace.file.is_null() && app.workspace.lines.is_empty());
    assert!(app.workspace.note_blocked && !app.workspace.error.is_empty());
    assert_eq!(app.workspace.note, "keep");
}

#[test]
fn long_markdown_arrives_whole_and_leaves_its_source_for_later() {
    let mut app = repository();
    let text = long("First");
    show(&mut app, document("doc.md", &text, "markdown"));
    assert!(app.workspace.preparing.is_some() && app.workspace.file.is_null());
    assert_eq!(app.workspace.prepared, 0);
    app.finish_preview();
    let (blocks, ranges) = crate::document::markdown_with_ranges(&text);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    assert_eq!(app.workspace.markdown.len(), blocks.len());
    assert_eq!(app.workspace.markdown_ranges, ranges);
    assert_eq!(
        app.workspace.markdown_headings,
        markdown_headings(&lines, &ranges)
    );
    assert_eq!(app.workspace.lines, lines);
    assert!(app.workspace.code_pending, "nobody looks at the source yet");
    assert!(app.workspace.code.source.get(0, "# Intro").is_none());
    app.workspace.prepare_source();
    assert!(app.workspace.code.source.get(0, "# Intro").is_some());
}

#[test]
fn a_refresh_swaps_markdown_with_its_lines_and_only_for_the_newest_reply() {
    let mut app = repository();
    show(&mut app, document("doc.md", &long("First"), "markdown"));
    app.finish_preview();
    let refresh = |app: &mut Conversation, version: &str| {
        app.refresh_open_workspace();
        app.receive_reply(
            app.product.next,
            document("doc.md", &long(version), "markdown"),
        );
    };
    refresh(&mut app, "Second");
    let selection = app.workspace.selection_generation();
    // The rows on show keep the snapshot and the anchors that belong to them.
    assert_eq!(app.workspace.file["review"]["snapshot"], long("First"));
    assert!(app.workspace.heading_row("first").is_some());
    refresh(&mut app, "Third");
    app.finish_preview();
    assert_eq!(app.workspace.file["review"]["snapshot"], long("Third"));
    assert!(app.workspace.heading_row("third").is_some());
    assert!(app.workspace.heading_row("first").is_none());
    assert_ne!(app.workspace.selection_generation(), selection);
    assert_eq!(app.workspace.prepared, 2, "the second version was skipped");
    refresh(&mut app, "Fourth");
    refresh(&mut app, "Third");
    assert!(app.workspace.preparing.is_none(), "it is on show already");
    // A file with a newer version on its way is not worth remembering.
    refresh(&mut app, "Fourth");
    app.read_file("other.rs".into());
    assert!(app.workspace.preparing.is_none() && app.workspace.recent_files.is_empty());
}

#[cfg(windows)]
struct Page(Conversation);
#[cfg(windows)]
impl cpui::App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.source_ui(ui);
    }
}

#[cfg(windows)]
#[test]
fn drawing_alone_finishes_long_markdown_and_its_source_keeps_every_word() {
    let mut app = repository();
    show(&mut app, document("doc.md", &long("First"), "markdown"));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 640., 520.);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while d.app.0.workspace.preparing.is_some() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
        d.frame();
    }
    d.frame();
    let shows = |d: &crate::test_driver::Driver<Page>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
    };
    assert!(shows(&d, "Intro"));
    assert!(d.app.0.workspace.code_pending);
    d.app.0.workspace.source = true;
    d.frame();
    assert!(shows(&d, "# Intro") && shows(&d, "Some words to read."));
    assert!(!d.app.0.workspace.code_pending);
}

#[cfg(windows)]
#[test]
fn a_markdown_line_link_leaves_history_and_waits_for_the_requested_line() {
    let mut app = repository();
    show(&mut app, document("doc.md", "# Old", "markdown"));
    app.toggle_file_history();
    app.open_link_at("doc.md#L3", "C:/repo".into());
    assert!(!app.file_history_open());
    let read = app.product.next;
    let mut d = crate::test_driver::Driver::new(Page(app));
    assert!(d.app.0.workspace.source);
    assert_eq!(d.app.0.workspace.note_jump, Some(("source".into(), 3)));
    d.app
        .0
        .receive_reply(read, document("doc.md", "# New\n\nbody", "markdown"));
    d.frame();
    assert!(d.app.0.workspace.note_jump.is_none());
    assert_eq!(d.app.0.workspace.lines[2], "body");
}

#[cfg(windows)]
#[test]
fn an_anchor_waits_for_the_current_text_when_the_remembered_one_lacks_it() {
    let mut app = repository();
    show(&mut app, document("doc.md", "# Old\n\nbody", "markdown"));
    show(&mut app, source("b.rs", "b"));
    app.read_file("doc.md".into());
    app.workspace.markdown_anchor = Some("new".into());
    let mut d = crate::test_driver::Driver::with_size(Page(app), 640., 520.);
    assert_eq!(d.app.0.workspace.markdown_anchor.as_deref(), Some("new"));
    let request = d.app.0.product.next;
    d.app.0.receive_reply(
        request,
        document("doc.md", "# Old\n\nbody\n\n# New", "markdown"),
    );
    d.frame();
    assert!(d.app.0.workspace.markdown_anchor.is_none());
}

#[cfg(windows)]
#[test]
fn a_cached_heading_follows_its_new_position_unless_the_reader_scrolls() {
    for scroll in [false, true] {
        let mut app = repository();
        let old = format!("# Moved\n\n{}", "Older text.\n\n".repeat(80));
        show(&mut app, document("doc.md", &old, "markdown"));
        show(&mut app, source("b.rs", "b"));
        app.read_file("doc.md".into());
        let read = app.product.next;
        app.workspace.markdown_anchor = Some("moved".into());
        let mut d = crate::test_driver::Driver::with_size(Page(app), 640., 520.);
        d.frame();
        assert_eq!(d.app.0.workspace.markdown_anchor.as_deref(), Some("moved"));
        if scroll {
            d.ctx.input.pointer = Some((320., 230.));
            d.ctx.input.scroll = 200.;
            d.frame();
            assert!(d.app.0.workspace.markdown_anchor.is_none());
        }
        d.app
            .0
            .receive_reply(read, document("doc.md", &long("Moved"), "markdown"));
        d.app.0.finish_preview();
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.0.workspace.markdown_anchor.is_none());
        let visible = d
            .nodes()
            .iter()
            .any(|(_, node)| node.label() == Some("Moved") || node.value() == Some("Moved"));
        assert_eq!(visible, !scroll);
    }
}

#[cfg(windows)]
#[test]
fn only_changes_that_reach_the_shown_file_read_it_again() {
    use crate::workspace_watch::Changed;
    let changed = |path: &str, tree: bool| {
        let root = std::path::Path::new("C:/repo");
        let mut changed = Changed::default();
        changed.note(root, &root.join(path), tree);
        Some(changed)
    };
    let mut app = repository();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    show(&mut app, source("src/b.rs", "b"));
    show(&mut app, source("src/c.rs", "c"));
    show(&mut app, source("src/a.rs", "a"));
    let mut methods = || {
        let mut methods = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::Rpc(_, method, _) = command {
                methods.push(method);
            }
        }
        methods
    };
    methods();
    let answer = |app: &mut Conversation| {
        let status =
            json!({"isRepo":true,"root":"C:/repo","dirty":false,"files":[],"branch":"main"});
        let revision = app.workspace.revision;
        app.product.pending.clear();
        app.workspace_reply("workspace:status", revision, status);
    };
    // A save next to the file, of its folder's time and in the repository's own files.
    for (path, tree) in [("src/b.rs", false), ("src", false), (".git/index", true)] {
        app.workspace_watch_update(changed(path, tree), false);
        assert_eq!(methods(), ["workspace.gitStatus"], "{path}");
        answer(&mut app);
    }
    assert_eq!(
        app.workspace.recent_files.len(),
        1,
        "b.rs changed, c.rs did not"
    );
    // The file itself, a rename above it, a lost event and a window that comes to the front.
    for (changed, regained) in [
        (changed("src/a.rs", false), false),
        (changed("src", true), false),
        (Some(Changed::everything()), false),
        (None, true),
    ] {
        app.workspace_watch_update(changed, regained);
        assert_eq!(methods(), ["workspace.gitStatus", "workspace.readFile"]);
        answer(&mut app);
    }
    assert!(app.workspace.recent_files.is_empty());
    // A change during a read waits for its reply, and an unrelated one after it does not undo it.
    app.workspace_watch_update(changed("src/a.rs", false), false);
    methods();
    app.workspace_watch_update(changed("src/a.rs", false), false);
    app.workspace_watch_update(changed("src/b.rs", false), false);
    assert!(methods().is_empty());
    answer(&mut app);
    app.workspace_watch_update(None, false);
    assert_eq!(methods(), ["workspace.gitStatus", "workspace.readFile"]);
}
