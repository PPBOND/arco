use super::*;

fn legacy_rows(content: &ToolContent) -> Vec<Value> {
    let mut rows = Vec::new();
    let (mut old, mut new) = (1u32, 1u32);
    tool_diff::visit(content, |change, text| {
        let mut row = match change {
            Change::Hunk => {
                let mut fields = text.split_whitespace().skip(1);
                old = start(fields.next(), '-').unwrap_or(old);
                new = start(fields.next(), '+').unwrap_or(new);
                json!({"kind":"hunk"})
            }
            Change::Context if text.starts_with("\\ No newline") => json!({"kind":"meta"}),
            Change::Context => json!({"kind":"context","oldLine":old,"newLine":new}),
            Change::Add => json!({"kind":"added","newLine":new}),
            Change::Delete => json!({"kind":"removed","oldLine":old}),
        };
        if row["oldLine"].is_number() {
            old = old.saturating_add(1);
        }
        if row["newLine"].is_number() {
            new = new.saturating_add(1);
        }
        row["text"] = Value::String(text.into());
        rows.push(row);
    });
    rows
}

#[test]
fn typed_turn_rows_preserve_mixed_hunks_and_numbering() {
    let mut seed = 17u32;
    let mut patch = String::new();
    let parts = [
        "@@ -5,3 +9,3 @@",
        "-del",
        "+add",
        " common",
        " ",
        "\\ No newline at end of file",
        "@@ -4294967295 +4 @@",
        "-中",
        "+👋",
    ];
    for _ in 0..80 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        patch.push_str(parts[seed as usize % parts.len()]);
        patch.push('\n');
        let diff = ToolContent::Diff {
            path: "x".into(),
            old_text: None,
            new_text: None,
            unified: Some(patch.clone()),
        };
        let full: Vec<GitReviewRow> =
            serde_json::from_value(Value::Array(legacy_rows(&diff))).unwrap();
        assert_eq!(rows(&diff), full);
    }
}

#[cfg(windows)]
#[test]
#[ignore]
fn perf_native_turn_rows() {
    for (n, replaced) in [(1000, false), (12000, true)] {
        let data = (0..n)
            .map(|i| format!("let result_{i:06} = demo.call_method({i:06}, \"field\");"))
            .collect::<Vec<_>>()
            .join("\n");
        let diff = ToolContent::Diff {
            path: "a".into(),
            old_text: replaced.then(|| data.replace("method", "legacy")),
            new_text: Some(data),
            unified: None,
        };
        let expected = rows(&diff);
        crate::conversation_perf_tests::compare(&format!("turn_{n}"), |fast| {
            let start = std::time::Instant::now();
            if fast {
                let current = super::super::Patch::new(rows(&diff));
                let elapsed = start.elapsed();
                assert_eq!(current.rows, expected);
                assert_eq!(current.largest[1], n);
                elapsed
            } else {
                let before = legacy_rows(&diff);
                let elapsed = start.elapsed();
                assert_eq!(
                    serde_json::from_value::<Vec<GitReviewRow>>(Value::Array(before)).unwrap(),
                    expected
                );
                elapsed
            }
        });
    }
}

#[test]
fn final_separator_is_not_a_line_but_blank_context_is() {
    for (patch, count) in [
        ("@@ -0,0 +1 @@\n+new\n", 2),
        ("@@ -1 +0,0 @@\n-old\n", 2),
        ("@@ -1 +1 @@\n-a\n+b\n", 3),
        ("@@ -1,2 +1,2 @@\n-a\n+b\n \n", 4),
    ] {
        let diff = ToolContent::Diff {
            path: "a".into(),
            old_text: None,
            new_text: None,
            unified: Some(patch.into()),
        };
        let result = rows(&diff);
        assert_eq!(result.len(), count, "{patch}");
        for row in result {
            assert_ne!(row.old_line, Some(0));
            assert_ne!(row.new_line, Some(0));
        }
    }
}

#[test]
fn hunk_offsets_and_both_sides_remain_distinct() {
    let diff = ToolContent::Diff {
        path: "src/api.rs".into(),
        old_text: None,
        new_text: None,
        unified: Some("--- a/src/api.rs\n+++ b/src/api.rs\n@@ -14,2 +18,2 @@\n common\n-old\n+new\n@@ -100 +125 @@\n-removed\n+added".into()),
    };
    let rows = rows(&diff);
    assert_eq!(rows[1].old_line, Some(14));
    assert_eq!(rows[1].new_line, Some(18));
    assert_eq!(rows[2].old_line, Some(15));
    assert!(rows[2].new_line.is_none());
    assert_eq!(rows[3].new_line, Some(19));
    assert_eq!(rows[5].old_line, Some(100));
    assert_eq!(rows[6].new_line, Some(125));
}

#[test]
fn a_turn_leaving_history_respects_the_shared_draft_limit() {
    use crate::workspace::review::MAX_DRAFTS;
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.review_notes_bar(ui);
            self.0.review_gutter(ui, "new", 1, 40.);
            self.0.note_drag_end(ui);
        }
    }
    let mut app = Conversation::default();
    app.selected = "owner".into();
    let tools = imbl::Vector::from(vec![(5, "tool".to_owned())]);
    let begin = |app: &mut Conversation, end| {
        let mut files = Files::new();
        files
            .entry("file.rs".into())
            .or_default()
            .parts
            .push((0, 0));
        app.workspace.turn = Some(Review::new(
            "owner", "C:/root", end, files, "file.rs", &tools,
        ));
        app.workspace.preview_thread = app.selected.clone();
        app.workspace.open = true;
        app.workspace
            .begin_detail(Detail::Empty, "file.rs".into(), None);
        app.workspace.review = json!({"snapshot":format!("turn:{end}:5:0")});
        app.workspace.restore_note();
    };
    for i in 0..MAX_DRAFTS {
        begin(&mut app, 6 + i as u64);
        app.workspace.selection = Some(("new".into(), 1, 1));
        app.workspace.note = format!("draft {i}");
        app.refresh_turn_review();
        assert!(app.workspace.turn.is_none() && app.workspace.note.is_empty());
    }
    begin(&mut app, 100);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 600., 500.);
    d.click(Role::Button, "1");
    assert!(d.app.0.workspace.selection.is_none() && d.app.0.workspace.drafts_open);
    d.app.0.refresh_turn_review();
    assert_eq!(d.app.0.workspace.parked_notes.len(), MAX_DRAFTS);
    begin(&mut d.app.0, 6);
    assert_eq!(d.app.0.workspace.note, "draft 0");
    assert_eq!(d.app.0.workspace.parked_notes.len(), MAX_DRAFTS - 1);
}

#[test]
fn folders_keep_distinct_files_and_fold_only_their_subtree() {
    let mut files = Files::new();
    for path in ["lib/x.rs", "lib/tests/x.rs", "lib2/x.rs"] {
        files.entry(path.into()).or_default().parts.push((0, 0));
    }
    let tools = imbl::Vector::from(vec![(5, "tool".to_owned())]);
    let mut review = Review::new("owner", "C:/root", 8, files, "lib2/x.rs", &tools);
    assert_eq!(review.files[review.selected].path, "lib2/x.rs");
    assert_eq!(review.rows.len(), 6);
    review.folded.insert("lib".into());
    review.rebuild();
    assert_eq!(
        review
            .rows
            .iter()
            .map(|r| r.path.as_str())
            .collect::<Vec<_>>(),
        ["lib", "lib2", "lib2/x.rs"]
    );
}

#[test]
fn tree_counts_leave_space_for_scrollbar_on_deep_paths() {
    struct Tree(Conversation);
    impl cpui::App for Tree {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace.tree_width = Some(ui.window_size().0);
            self.0.turn_tree(ui);
        }
    }
    let mut files = Files::new();
    let path = "src/a/b/c/d/e/a-very-long-filename.cpp";
    let file = files.entry(path.into()).or_default();
    file.added = 190;
    file.deleted = 249;
    file.parts.push((0, 0));
    files
        .entry("short.rs".into())
        .or_default()
        .parts
        .push((0, 0));
    let tools = imbl::Vector::from(vec![(5, "tool".to_owned())]);
    let mut app = Conversation::default();
    app.workspace.turn = Some(Review::new("owner", "C:/root", 8, files, path, &tools));
    let mut d = crate::test_driver::Driver::with_size(Tree(app), 320., 300.);
    for width in [320., 176., 120.] {
        d.r = cpui::Offscreen::new(width, 300., 1.).unwrap();
        for _ in 0..3 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("tree-counts-{width}"));
        // action_row publishes a single accessible node for the file.
        // Measure the last painted red digit on both the flat and nested row.
        let frame = d.r.snapshot();
        for path in ["short.rs", path] {
            let row = d
                .node(cpui::accesskit::Role::Button, path)
                .bounds()
                .unwrap();
            let right = (0..frame.width)
                .rev()
                .find(|x| {
                    (row.y0 as u32..row.y1 as u32).any(|y| {
                        let p = frame.pixels[(y * frame.width + x) as usize];
                        let red = (p >> 16) & 255;
                        red > ((p >> 8) & 255) + 50 && red > (p & 255) + 50
                    })
                })
                .unwrap();
            let gap = frame.width - right - 1;
            assert!((15..=19).contains(&gap), "{width} {path}: {gap}");
        }
    }
}
