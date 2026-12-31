use super::*;

#[cfg(windows)]
#[test]
fn right_click_copies_across_markdown_and_diff_rows_without_line_numbers() {
    struct Page(Conversation, bool);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.1 {
                self.0.diff_ui(ui)
            } else {
                self.0.source_ui(ui)
            }
        }
    }
    for diff in [false, true] {
        let mut app = trace_fixture();
        if diff {
            app.trace_source_line(2);
            app.receive_reply(app.product.next, trace_result());
            app.receive_reply(app.product.next,json!({"path":"old/name.rs","oldPath":null,"binary":false,"truncated":false,"notes":[],"snapshot":"commit",
                "rows":[{"kind":"removed","oldLine":7,"newLine":null,"text":"first row"},
                {"kind":"added","oldLine":null,"newLine":7,"text":"second row"}]}));
            app.workspace.note_jump = None;
        } else {
            app.read_file("doc.md".into());
            let mut doc = file(
                "doc.md",
                FilePreviewContent::Text {
                    text: "**first** row\n\nsecond row".into(),
                    language: Some("markdown".into()),
                    truncated: false,
                },
            );
            doc["review"] = json!({"snapshot":"file","lastLine":3,"notes":[]});
            app.receive_reply(app.product.next, doc);
        }
        let mut d = crate::test_driver::Driver::with_size(Page(app, diff), 720., 530.);
        d.frame();
        let row = |text: &str| {
            d.nodes()
                .into_iter()
                .find(|(_, n)| n.value() == Some(text))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let a = row("first row");
        let b = row("second row");
        let y = ((b.y0 + b.y1) * 0.5) as f32;
        let actual = d.drag_copy_menu(
            (a.x0 as f32 + 0.1, ((a.y0 + a.y1) * 0.5) as f32),
            (b.x1 as f32 - 1., y),
            (b.x0 as f32 + 5., y),
            assets::t("common.copy"),
        );
        assert_eq!(
            actual.as_deref(),
            Some("first row\nsecond row"),
            "diff={diff}"
        );
    }
}

#[cfg(windows)]
#[test]
fn right_click_copies_a_source_selection_after_pressing_the_menu_item() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    let mut d = crate::test_driver::Driver::with_size(Page(trace_fixture()), 700., 500.);
    d.frame();
    let r = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.value() == Some("second row"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let x = r.x0 as f32;
    let y = ((r.y0 + r.y1) * 0.5) as f32;
    assert_eq!(
        d.drag_copy_menu(
            (x + 0.1, y),
            (x + 7., y),
            (x + 3., y),
            assets::t("common.copy")
        )
        .as_deref(),
        Some("s")
    );
}

#[test]
fn a_file_the_user_stays_on_is_blamed_ahead_once_and_blame_or_another_file_cancels_it() {
    let mut app = trace_fixture();
    if !spare_cores() {
        assert!(app.workspace.blame_prefetch.is_none());
        return;
    }
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    let opened = std::time::Instant::now();
    assert!(app.prefetch_blame_at(opened).is_some());
    assert!(commands.try_recv().is_err());
    let due = opened + BLAME_PREFETCH_DELAY;
    assert_eq!(app.prefetch_blame_at(due), None);
    let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) =
        commands.try_recv().unwrap()
    else {
        panic!("Expected the blame prefetch RPC");
    };
    assert_eq!(
        params,
        json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":1,"endLine":400,"prefetch":true})
    );
    assert_eq!(app.prefetch_blame_at(due), None);
    assert!(commands.try_recv().is_err());
    for leave in ["blame", "file"] {
        let mut app = trace_fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        if leave == "blame" {
            app.workspace.detail = Detail::File { blame: true };
        } else {
            app.workspace.detail_revision += 1;
        }
        assert_eq!(app.prefetch_blame_at(due + BLAME_PREFETCH_DELAY), None);
        assert!(commands.try_recv().is_err());
        assert!(app.workspace.blame_prefetch.is_none());
    }
}

#[test]
fn trace_line_uses_repository_paths_rename_offsets_and_original_file_navigation() {
    let mut app = trace_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.trace_source_line(2);
    let request = app.product.next;
    let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) =
        commands.try_recv().unwrap()
    else {
        panic!("Expected a line blame RPC");
    };
    assert_eq!(
        params,
        json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":2,"endLine":2})
    );
    app.receive_reply(request, trace_result());
    assert_eq!(app.workspace.path, "old/name.rs");
    assert_eq!(
        app.workspace.detail,
        Detail::CommitDiff("abcdef0123456789abcdef0123456789abcdef01".into())
    );
    assert_eq!(app.workspace.note_jump, Some(("new".into(), 101)));
    let crate::backend::Command::Rpc(_, "workspace.gitCommitDiff", params) =
        commands.try_recv().unwrap()
    else {
        panic!("Expected the traced commit file diff RPC");
    };
    assert_eq!(params["cwd"], "C:/repo/sub");
    assert_eq!(params["path"], "old/name.rs");
    assert_eq!(params["id"], "abcdef0123456789abcdef0123456789abcdef01");
    app.back_detail();
    app.back_detail();
    assert_eq!(app.workspace.detail, Detail::File { blame: false });
    assert_eq!(app.workspace.path, "file.rs");
}

#[test]
fn trace_line_rejects_old_snapshots_other_files_uncommitted_lines_and_late_replies() {
    for failure in ["snapshot", "path", "uncommitted"] {
        let mut app = trace_fixture();
        app.trace_source_line(2);
        let request = app.product.next;
        let mut result = trace_result();
        match failure {
            "snapshot" => result["fileSnapshot"] = json!("older"),
            "path" => result["path"] = json!("other/file.rs"),
            _ => result["ranges"][0]["commit"] = Value::Null,
        }
        app.receive_reply(request, result);
        assert_eq!(app.workspace.detail, Detail::File { blame: false });
        assert_eq!(app.product.next, request);
        assert!(!app.workspace.error.is_empty());
    }
    let mut app = trace_fixture();
    app.trace_source_line(2);
    let request = app.product.next;
    app.show_workspace_at("files", "D:/another-repo".into());
    app.receive_reply(request, trace_result());
    assert_eq!(app.workspace.cwd, "D:/another-repo");
    assert_eq!(app.workspace.detail, Detail::Empty);
    assert!(app.workspace.trace_line.is_none());
    let mut app = trace_fixture();
    app.trace_source_line(1);
    let old = app.product.next;
    app.trace_source_line(3);
    let newest = app.product.next;
    app.receive_reply(old, trace_result());
    assert_eq!(app.workspace.detail, Detail::File { blame: false });
    assert_eq!(app.workspace.trace_line, Some(3));
    app.receive_reply(newest, trace_result());
    assert_eq!(app.workspace.note_jump, Some(("new".into(), 102)));
}

#[cfg(windows)]
#[test]
fn source_row_context_menu_traces_its_line_without_enabling_blame() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    for highlighted in [true, false] {
        for target in ["body", "gutter"] {
            let mut app = trace_fixture();
            if !highlighted {
                app.workspace.code.source.clear();
            }
            let (backend, mut commands) = crate::backend::Backend::recording();
            app.backend = Some(backend);
            let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
            let row = if target == "body" {
                d.nodes()
                    .into_iter()
                    .find(|(_, node)| {
                        node.label() == Some("second row") || node.value() == Some("second row")
                    })
                    .unwrap()
                    .1
            } else {
                d.node(cpui::accesskit::Role::Button, "2")
            }
            .bounds()
            .unwrap();
            assert!(row.x1 > row.x0 && row.y1 > row.y0);
            d.ctx.input.pointer =
                Some(((row.x0 + row.x1) as f32 / 2., (row.y0 + row.y1) as f32 / 2.));
            d.ctx.input.secondary = true;
            d.frame();
            d.ctx.input.secondary = false;
            d.frame();
            d.click(
                cpui::accesskit::Role::MenuItem,
                &assets::t("git.traceLine").replace("{line}", "2"),
            );
            let mut traced = None;
            while let Ok(command) = commands.try_recv() {
                if let crate::backend::Command::Rpc(_, "workspace.gitBlame", params) = command {
                    traced = Some(params);
                }
            }
            assert_eq!(
                traced.unwrap(),
                json!({"cwd":"C:/repo/sub","path":"sub/file.rs","startLine":2,"endLine":2})
            );
        }
    }
}

/// A right click offers a comment on the line of a file, the block of a document or the line of a
/// change, also where no repository can say who wrote it.
#[cfg(windows)]
#[test]
fn a_right_click_comments_on_what_is_there() {
    struct Page(Conversation, bool);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.1 {
                self.0.diff_ui(ui);
            } else {
                self.0.source_ui(ui);
            }
            self.0.review_composer(ui);
        }
    }
    let comment = |app: Conversation, diff: bool, text: &str| {
        let mut d = crate::test_driver::Driver::with_size(Page(app, diff), 700., 600.);
        d.frame();
        let nodes = d.nodes().into_iter();
        let named = |name: Option<&str>| name.is_some_and(|name| name.starts_with(text));
        let mut row = nodes.filter(|(_, node)| named(node.label()) || named(node.value()));
        let row = row.next().expect(text).1.bounds().unwrap();
        d.ctx.input.pointer = Some((row.x0 as f32 + 6., ((row.y0 + row.y1) / 2.) as f32));
        d.ctx.input.secondary = true;
        d.frame();
        d.ctx.input.secondary = false;
        d.frame();
        d.click(cpui::accesskit::Role::MenuItem, assets::t("review.add"));
        for _ in 0..3 {
            d.frame();
        }
        // The form is open and takes what is typed.
        d.ctx.input.text.push_str("为什么？");
        d.frame();
        assert_eq!(d.app.0.workspace.note, "为什么？", "{text}");
        d.app.0.workspace.selection.clone().unwrap()
    };
    let mut app = trace_fixture();
    app.workspace.status = Value::Null;
    assert!(app.workspace.repo_file_path().is_none());
    assert_eq!(comment(app, false, "second row"), ("source".into(), 2, 2));

    let mut app = Conversation::default();
    app.read_file("doc.md".into());
    let text = "# Title\n\nfirst\nsecond\n".into();
    let language = Some("markdown".into());
    let mut document = file(
        "doc.md",
        FilePreviewContent::Text {
            text,
            language,
            truncated: false,
        },
    );
    document["review"] = json!({"snapshot":"file","lastLine":4,"notes":[]});
    app.receive_reply(app.product.next, document);
    assert_eq!(comment(app, false, "first"), ("source".into(), 3, 4));

    for (text, side) in [("removed line", "old"), ("added line", "new")] {
        let mut app = trace_fixture();
        app.trace_source_line(2);
        app.receive_reply(app.product.next, trace_result());
        let rows = json!([
            {"kind":"removed","oldLine":7,"newLine":null,"text":"removed line"},
            {"kind":"added","oldLine":null,"newLine":7,"text":"added line"}]);
        app.receive_reply(
            app.product.next,
            json!({"path":"old/name.rs","oldPath":null,"binary":false,
            "truncated":false,"notes":[],"snapshot":"commit","rows":rows}),
        );
        app.workspace.note_jump = None;
        assert_eq!(comment(app, true, text), (side.into(), 7, 7));
    }
}

#[cfg(windows)]
#[test]
fn traced_commit_file_opens_at_its_original_source_line() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.diff_ui(ui);
        }
    }
    let mut app = trace_fixture();
    app.trace_source_line(2);
    app.receive_reply(app.product.next, trace_result());
    app.receive_reply(app.product.next,json!({"path":"old/name.rs","oldPath":null,"binary":false,"truncated":false,"notes":[],
            "rows":(1..=300).map(|line|json!({"kind":"added","oldLine":null,"newLine":line,"text":format!("traced line {line}")})).collect::<Vec<_>>()}));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
    d.frame();
    assert!(d.app.0.workspace.note_jump.is_none());
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some("traced line 101")
                || node.value() == Some("traced line 101"))
    );
    d.app.0.workspace.note_jump = Some(("new".into(), 301));
    d.app.0.workspace.context_pending = true;
    d.frame();
    assert!(d.app.0.workspace.note_jump.is_some());
    d.app.0.workspace.context_pending = false;
    d.frame();
    assert!(d.app.0.workspace.note_jump.is_none());
}

/// A long file shows at once, and a worker then colors it from its first line on. That moves
/// neither the rows nor the selection, and also reaches rows after a jump and in a narrow window.
#[cfg(windows)]
#[test]
fn a_long_file_gets_its_colors_in_order_without_moving_rows_or_the_selection() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    type Driver = crate::test_driver::Driver<Page>;
    fn colored(d: &mut Driver, row: usize) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            d.frame();
            if let Some(role) = d.app.0.workspace.code.source.read_role(row) {
                assert_eq!(role, 1, "row {row} is inside a comment");
                return;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    fn bounds(d: &Driver, text: &str) -> cpui::accesskit::Rect {
        let mut nodes = d.nodes().into_iter();
        let row = nodes.find(|(_, n)| n.label() == Some(text) || n.value() == Some(text));
        row.expect(text).1.bounds().unwrap()
    }
    if !spare_cores() {
        return;
    }
    let mut text = String::from("/* opening\n");
    for i in 1..3000 {
        text.push_str(&["let inside", &i.to_string(), "\n"].concat());
    }
    for width in [260., 900.] {
        let mut app = Conversation::default();
        app.read_file("long.rs".into());
        let content = FilePreviewContent::Text {
            text: text.clone(),
            language: Some("rust".into()),
            truncated: false,
        };
        app.receive_reply(app.product.next, file("long.rs", content));
        let mut d = Driver::with_size(Page(app), width, 400.);
        let before = bounds(&d, "let inside3");
        let middle = ((before.y0 + before.y1) / 2.) as f32;
        d.ctx.input.pointer = Some((before.x0 as f32 + 1., middle));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pointer = Some((before.x0 as f32 + 60., middle));
        d.frame();
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();

        // The file starts over with the selection in place, however fast its first worker was.
        d.app.0.workspace.code.source(&text, "rust");
        colored(&mut d, 3);
        let after = bounds(&d, "let inside3");
        assert_eq!((before.x0, before.y0), (after.x0, after.y0), "{width}");
        d.ctx.input.keys.push(cpui::Key::Copy);
        let copy = d.frame().clipboard.or(d.frame().clipboard);
        assert!(
            copy.as_deref().is_some_and(|text| text.contains("ins")),
            "{width}: {copy:?}"
        );

        d.ctx.input.pointer = Some((width / 2., 200.));
        d.ctx.input.scroll = 30_000.;
        d.frame();
        d.frame();
        let shown = d.nodes().into_iter().filter_map(|(_, n)| {
            let text = n.label().or(n.value())?;
            text.strip_prefix("let inside")?.parse::<usize>().ok()
        });
        let row = shown.max().expect("rows after the jump");
        assert!(row > 500, "{width}: {row}");
        colored(&mut d, row);
    }
}

#[test]
fn selecting_a_commit_reopens_hidden_details() {
    let mut app = Conversation::default();
    app.show_workspace_at("history", "C:/repo".into());
    app.workspace.side_hidden = true;
    app.open_commit("abc".into());
    assert!(!app.workspace.side_hidden);
    app.workspace.side_hidden = true;
    app.workspace.find_epoch = app.workspace.detail_revision;
    app.commit_found(json!({"id":"def"}));
    assert!(!app.workspace.side_hidden);
}

#[test]
fn changing_tabs_releases_a_stale_commit_lookup() {
    let mut app = Conversation::default();
    app.show_workspace_at("history", "C:/repo".into());
    app.workspace.find_pending = true;
    app.workspace.find_epoch = app.workspace.detail_revision;
    app.workspace_fetch(
        "workspace.gitCommit",
        json!({"cwd":"C:/repo","id":"main"}),
        "workspace:find-commit",
    );
    let old = app.product.next;
    app.show_workspace_at("files", "C:/repo".into());
    app.show_workspace_at("history", "C:/repo".into());
    app.receive_reply(old, json!({"id":"old"}));
    assert!(!app.workspace.find_pending);
    assert_eq!(app.workspace.detail, Detail::Empty);
}

#[cfg(windows)]
#[test]
fn truncated_source_marks_the_limit_and_only_complete_lines_allow_notes() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.read_file("large.rs".into());
    let mut preview = file(
        "large.rs",
        FilePreviewContent::Text {
            text: "complete\npartial".into(),
            language: Some("rust".into()),
            truncated: true,
        },
    );
    preview["review"] = json!({"snapshot":"prefix","lastLine":1,"notes":[]});
    app.receive_reply(app.product.next, preview);
    let d = crate::test_driver::Driver::new(Page(app));
    let warning = d
        .nodes()
        .into_iter()
        .find(|(_, node)| {
            node.role() == cpui::accesskit::Role::Label
                && node.value() == Some(assets::t("preview.truncated"))
        })
        .expect("The truncation notice must be exposed as text")
        .1;
    let bounds = warning
        .bounds()
        .expect("The truncation notice must be laid out");
    assert!(
        bounds.x1 > bounds.x0
            && bounds.y1 > bounds.y0
            && bounds.x0 >= 0.
            && bounds.y0 >= 0.
            && bounds.x1 <= 400.
            && bounds.y1 <= 300.
    );
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == cpui::accesskit::Role::Button
                && node.label() == Some("1"))
    );
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == cpui::accesskit::Role::Button
                && node.label() == Some("2"))
    );
}

#[cfg(windows)]
#[test]
fn rendered_markdown_review_uses_the_whole_original_source_block() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
            self.0.review_composer(ui);
        }
    }
    let mut app = Conversation::default();
    app.read_file("doc.md".into());
    let mut preview = file(
        "doc.md",
        FilePreviewContent::Text {
            text: "# Title\n\nfirst\nsecond\n".into(),
            language: Some("markdown".into()),
            truncated: false,
        },
    );
    preview["review"] = json!({"snapshot":"file","lastLine":4,"notes":[]});
    app.receive_reply(app.product.next, preview);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
    d.click(
        cpui::accesskit::Role::Button,
        &format!("{} · 3–4", assets::t("review.add")),
    );
    assert_eq!(d.app.0.workspace.selection, Some(("source".into(), 3, 4)));
    d.app.0.workspace.note = "unsent review".into();
    d.key(cpui::Key::Escape);
    d.frame();
    assert!(d.app.0.workspace.selection.is_none());
    assert_eq!(d.app.0.workspace.note, "unsent review");
}

#[test]
fn file_history_and_blame_paths_are_relative_to_the_repository_not_thread_subdirectory() {
    assert_eq!(
        repo_file_path("C:\\repo", "C:\\repo\\src", "C:\\repo\\src\\中文.rs").as_deref(),
        Some("src/中文.rs")
    );
    assert_eq!(
        repo_file_path("C:\\repo", "C:\\repo\\src", "中文.rs").as_deref(),
        Some("src/中文.rs")
    );
    assert!(repo_file_path("C:\\repo", "C:\\repo", "D:\\elsewhere.rs").is_none());
    assert!(repo_file_path("C:\\repo", "C:\\repo", "C:\\repository\\other.rs").is_none());
    assert!(repo_file_path("/repo", "/repo", "/Repo/other.rs").is_none());
    assert_eq!(
        repo_file_path("C:/repo", "C:/repo", "c:/Repo/file.rs").as_deref(),
        Some("file.rs")
    );
    let mut app = Conversation::default();
    app.workspace.cwd = "C:\\repo\\src".into();
    app.workspace.path = "中文.rs".into();
    app.workspace.detail = Detail::File { blame: false };
    app.workspace.file = json!({"resolvedPath":"C:\\repo\\src\\中文.rs"});
    app.workspace.status = json!({"root":"C:\\repo"});
    app.history(true);
    assert_eq!(
        app.workspace.log_params(0).path.as_deref(),
        Some("src/中文.rs")
    );
}

#[test]
fn preview_file_history_follows_the_previewed_file_and_blame() {
    let mut app = Conversation::default();
    app.workspace.tab = "files".into();
    app.workspace.path = "a.rs".into();
    app.workspace.detail = Detail::File { blame: false };
    app.toggle_file_history();
    assert!(app.file_history_open());
    assert_eq!(app.workspace.tab, "files");
    assert_eq!(app.workspace.log_params(0).path.as_deref(), Some("a.rs"));
    app.workspace.detail = Detail::Commit("c".into());
    assert!(!app.file_history_open());
    app.workspace.detail = Detail::File { blame: false };
    assert!(app.file_history_open());
    app.workspace.path = "b.rs".into();
    assert!(!app.file_history_open());
    app.toggle_file_history();
    assert!(app.file_history_open());
    app.toggle_file_history();
    assert!(!app.file_history_open());
    app.toggle_file_history();
    app.toggle_blame();
    assert!(!app.file_history_open());
    app.toggle_file_history();
    assert!(app.file_history_open());
    assert_eq!(app.workspace.detail, Detail::File { blame: false });
    app.workspace.detail = Detail::File { blame: true };
    assert!(!app.file_history_open());
}
