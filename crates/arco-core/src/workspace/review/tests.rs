use super::*;

#[test]
fn tracks_independent_hunk_offsets_and_rejects_gaps() {
    let patch = "@@ -10,3 +20,4 @@\n same\n-old\n+new\n+another\n last\n\\ No newline at end of file\n@@ -90 +101 @@\n-other\n+fresh";
    let rows = patch_rows(patch, &mut false);
    assert_eq!((rows[1].old_line, rows[1].new_line), (Some(10), Some(20)));
    assert_eq!((rows[2].old_line, rows[2].new_line), (Some(11), None));
    assert_eq!((rows[4].old_line, rows[4].new_line), (None, Some(22)));
    let result = GitReviewResult {
        path: "new".into(),
        old_path: Some("old".into()),
        snapshot: String::new(),
        rows,
        gaps: vec![],
        binary: false,
        truncated: false,
        notes: vec![],
    };
    assert_eq!(side_path(&result, ReviewSide::Old, 10, 12), Some("old"));
    assert_eq!(side_path(&result, ReviewSide::New, 21, 23), Some("new"));
    assert_eq!(side_path(&result, ReviewSide::New, 23, 101), None);
    assert_eq!(side_path(&result, ReviewSide::Old, 20, 20), None);
}

#[test]
fn excludes_only_the_incomplete_last_line_from_source_anchors() {
    let preview = |text: &str, truncated| FilePreviewContent::Text {
        text: text.into(),
        language: None,
        truncated,
    };
    assert_eq!(
        file_snapshot(&preview("a\r\n非", false)).unwrap().last_line,
        2
    );
    assert_eq!(
        file_snapshot(&preview("a\r\n非", true)).unwrap().last_line,
        1
    );
    assert_eq!(file_snapshot(&preview("a\r\n", true)).unwrap().last_line, 1);
    assert_eq!(file_snapshot(&preview("", false)).unwrap().last_line, 1);
}
