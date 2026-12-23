use super::*;

#[test]
fn switching_workspace_resets_an_inflight_context_lock() {
    let mut app = Conversation::default();
    app.workspace.cwd = "old".into();
    app.product.cwd = "new".into();
    app.workspace.context_pending = true;
    app.workspace.revision = 5;
    app.show_workspace("changes");
    assert!(!app.workspace.context_pending);
    assert_eq!(app.workspace.revision, 6);
}

#[test]
fn changing_the_list_tab_keeps_an_inflight_detail_context_request() {
    let mut app = Conversation::default();
    app.workspace.cwd = "same".into();
    app.product.cwd = "same".into();
    app.workspace.context_pending = true;
    app.workspace.detail_revision = 7;
    app.show_workspace("history");
    assert!(app.workspace.context_pending);
    assert_eq!(app.workspace.detail_revision, 7);
}

#[test]
fn file_history_keeps_its_query_and_discards_older_pages() {
    let mut app = Conversation::default();
    app.workspace.path = "renamed.rs".into();
    app.workspace_fetch("workspace.gitLog", json!({}), "workspace:log");
    let old = app.product.next;
    app.workspace.log.snapshot = Some("old".into());
    app.history(true);
    let new = app.product.next;
    assert!(app.workspace.log.snapshot.is_none());
    assert_eq!(
        app.workspace.log_params(100).path.as_deref(),
        Some("renamed.rs")
    );
    app.receive_reply(old, json!({"snapshot":"old","start":100,"commits":[{}]}));
    assert!(app.workspace.log.snapshot.is_none());
    app.receive_reply(
        new,
        json!({"snapshot":"new","start":0,"commits":[{"id":"first"}],"complete":false}),
    );
    assert_eq!(app.workspace.log.row(0).unwrap().0["id"], "first");
}

#[test]
fn history_snapshot_replaces_cached_pages_at_absolute_offsets() {
    let mut app = Conversation::default();
    app.workspace.cwd = "C:/fixture".into();
    app.workspace.path = "renamed.rs".into();
    app.history(true);
    app.receive_reply(app.product.next, log_page("A", 0, 100));
    app.workspace_fetch(
        "workspace.gitLog",
        json!(app.workspace.log_params(100)),
        "workspace:log",
    );
    app.receive_reply(app.product.next, log_page("B", 100, 200));
    assert!(app.workspace.log.row(0).is_none());
    assert_eq!(app.workspace.log.row(100).unwrap().0["id"], "B-100");
    assert_eq!(
        app.workspace.log_params(0).path.as_deref(),
        Some("renamed.rs")
    );
    assert!(app.workspace.log_params(0).scope.is_none());
    app.workspace.log.first = 0;
    app.workspace.log.end = 20;
    assert_eq!(app.workspace.log.wanted(Default::default()).unwrap().0, 0);
}

#[test]
fn history_pages_preserve_absolute_positions_across_unloaded_gaps() {
    let mut app = Conversation::default();
    app.history(false);
    app.receive_reply(app.product.next, log_page("A", 0, 100));
    app.workspace_fetch(
        "workspace.gitLog",
        json!(app.workspace.log_params(200)),
        "workspace:log",
    );
    app.receive_reply(app.product.next, log_page("A", 200, 300));
    assert!(app.workspace.log.row(100).is_none());
    assert_eq!(app.workspace.log.row(0).unwrap().0["id"], "A-0");
    assert_eq!(app.workspace.log.row(200).unwrap().0["id"], "A-200");
}

#[cfg(windows)]
#[test]
fn history_loading_indicator_stops_after_a_failed_request() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_tree(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.tab = "history".into();
    app.product.connected = true;
    app.history(false);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 500., 500.);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::ProgressIndicator)
    );
    let request = d.app.0.product.next;
    d.app
        .0
        .reject_reply(request, "fixture".into(), "History failed".into());
    d.frame();
    assert_eq!(d.app.0.workspace.log.error, "History failed");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::ProgressIndicator)
    );
}

#[test]
fn file_preview_uses_the_serialized_core_content() {
    let mut app = Conversation::default();
    app.read_file("readme.md".into());
    let mut file = WorkspaceFileResult {
        path: "readme.md".into(),
        resolved_path: "C:/readme.md".into(),
        size_bytes: 8,
        content: FilePreviewContent::Text {
            text: "# Title\n中文".into(),
            language: Some("markdown".into()),
            truncated: false,
        },
        review: None,
    };
    app.receive_reply(app.product.next, json!(&file));
    assert_eq!(app.workspace.lines, ["# Title", "中文"]);
    assert!(!app.workspace.markdown.is_empty());
    file.content = FilePreviewContent::Image {
        mime_type: "image/png".into(),
        base64: "data".into(),
        full_size: None,
    };
    app.read_file("readme.md".into());
    app.receive_reply(app.product.next, json!(file));
    assert!(app.workspace.image.is_some());
    assert!(app.workspace.lines.is_empty());
}

#[test]
fn context_expansion_moves_other_gaps_and_consumes_the_trailing_gap() {
    use arco_proto::rpc::{GitReviewGap, GitReviewResult, GitReviewRow, GitReviewRowKind};
    let row = |line| GitReviewRow {
        kind: GitReviewRowKind::Context,
        text: format!("line {line}"),
        old_line: Some(line),
        new_line: Some(line),
    };
    let mut review = GitReviewResult {
        path: "file".into(),
        old_path: None,
        snapshot: "same".into(),
        rows: vec![row(3)],
        gaps: vec![
            GitReviewGap {
                before_row: 0,
                old_line: 1,
                new_line: 1,
                count: Some(2),
            },
            GitReviewGap {
                before_row: 1,
                old_line: 4,
                new_line: 4,
                count: None,
            },
        ],
        binary: false,
        truncated: false,
        notes: Vec::new(),
    };
    expand_context(&mut review, 1, 1, 2, vec![row(1), row(2)]).unwrap();
    assert_eq!(review.gaps.len(), 1);
    assert_eq!(review.gaps[0].before_row, 3);
    expand_context(&mut review, 4, 4, 100, vec![row(4)]).unwrap();
    assert!(review.gaps.is_empty());
    assert_eq!(review.rows.len(), 4);
    assert!(expand_context(&mut review, 4, 4, 100, vec![row(4)]).is_err());
}

#[test]
fn default_workspace_uses_visible_chat_width() {
    assert_eq!(super::git_chat_width(1016., 736., None), 442.);
    assert_eq!(super::git_chat_width(1016., 736., Some(510.)), 510.);
    assert_eq!(super::git_chat_width(768., 960., Some(900.)), 327.);
    assert_eq!(super::markdown_split(1100., 640., None), 480.);
    assert_eq!(super::markdown_split(900., 368., None), 320.);
    assert_eq!(super::markdown_split(900., 520., Some(408.)), 408.);
    assert_eq!(super::chat_width(1600., 736., None), 368.);
    assert_eq!(super::chat_width(700., 736., None), 350.);
    assert_eq!(super::chat_width(900., 736., Some(420.)), 420.);
}

#[cfg(windows)]
#[test]
fn code_preview_sits_on_the_theme_background_and_selected_lines_use_info_in_light_and_dark() {
    check_preview_pixels()
}

#[cfg(windows)]
fn check_preview_pixels() {
    let near = |pixel: u32, color: cpui::Color| {
        let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
        channels
            .iter()
            .zip([color.r, color.g, color.b])
            .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 3.)
    };
    for dark in [false, true] {
        let mut app = Conversation::default();
        app.product.prefs["themeId"] = json!("default");
        app.read_file("file.rs".into());
        app.receive_reply(
            app.product.next,
            file(
                "file.rs",
                FilePreviewContent::Text {
                    text: "fn a() {}\nlet b = c;\n".into(),
                    language: Some("rust".into()),
                    truncated: false,
                },
            ),
        );
        app.workspace.selection = Some(("source".into(), 2, 2));
        let mut d = crate::test_driver::Driver::with_size(PreviewPage(app, dark), 400., 200.);
        d.frame();
        let theme = assets::theme(&d.app.0.product.prefs, dark);
        let info = assets::color(&assets::current_palette()["info"]);
        let image = d.r.snapshot();
        let pixel = |line: &str| {
            let bounds = d
                .nodes()
                .into_iter()
                .find(|(_, n)| n.role() == cpui::accesskit::Role::Label && n.value() == Some(line))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let y = ((bounds.y0 + bounds.y1) / 2.) as usize;
            image.pixels[y * image.width as usize + 300]
        };
        assert!(
            near(pixel("1"), theme.background),
            "dark={dark}: code rows must not paint their own dark surface"
        );
        let selected = theme.background.mix(info, 0.15);
        assert!(
            near(pixel("2"), selected) && !near(pixel("2"), theme.accent),
            "dark={dark}: a selected source line uses Web's bg-info/15"
        );
    }
}

#[cfg(windows)]
struct PreviewPage(Conversation, bool);
#[cfg(windows)]
impl cpui::App for PreviewPage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.0.product.prefs, self.1);
        let theme = assets::theme(&self.0.product.prefs, self.1);
        ui.with_theme(theme, |ui| {
            ui.column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children(|ui| self.0.source_ui(ui));
        });
    }
}

#[cfg(windows)]
#[test]
fn code_views_keep_a_visible_draggable_scrollbar_at_the_viewport_edge() {
    let mut report = Vec::new();
    let mut failed = false;
    for view in ["source", "diff", "markdown"] {
        for wrap in [true, false] {
            if view == "markdown" && !wrap {
                continue;
            }
            for dark in [false, true] {
                let (ok, description) = scrollbar::check(view, wrap, dark);
                failed |= !ok;
                report.push(description);
            }
        }
    }
    println!("{}", report.join("\n"));
    assert!(
        !failed,
        "Each code view needs Web's always-visible thumb at its right edge, in the theme's \
             scrollbar color, that drags the content:\n{}",
        report.join("\n")
    );
}

#[path = "layout/scrollbar.rs"]
mod scrollbar;
