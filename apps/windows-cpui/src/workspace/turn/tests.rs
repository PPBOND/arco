use super::*;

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
            assert_ne!(row["oldLine"], 0);
            assert_ne!(row["newLine"], 0);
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
    assert_eq!(rows[1]["oldLine"], 14);
    assert_eq!(rows[1]["newLine"], 18);
    assert_eq!(rows[2]["oldLine"], 15);
    assert!(rows[2]["newLine"].is_null());
    assert_eq!(rows[3]["newLine"], 19);
    assert_eq!(rows[5]["oldLine"], 100);
    assert_eq!(rows[6]["newLine"], 125);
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
