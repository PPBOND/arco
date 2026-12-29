#[test]
fn section_titles_leave_their_count_to_the_count_slot() {
    assert_eq!(
        super::section_title("Older projects ({n})"),
        "Older projects"
    );
    assert_eq!(super::section_title("较早的项目（{n}）"), "较早的项目");
    assert_eq!(super::section_title("Archived"), "Archived");
}

#[test]
fn the_lines_beside_child_sessions_know_whether_a_sibling_follows() {
    let row = |depth| {
        let thread = serde_json::from_value(serde_json::json!({"id": "t", "agentId": "codex",
            "nativeId": "t", "title": "t", "updatedAt": 0, "source": "cli", "status": "idle",
            "live": false, "resumable": true, "childCount": 0, "archived": false}));
        super::Row::Thread(Box::new(thread.unwrap()), depth, 2, None, true)
    };
    let more = super::Row::Remote(
        crate::catalogue::Scope::Children("t".into()),
        super::PageInfo {
            count: 1,
            pending: false,
            failed: false,
        },
        2,
        true,
        2,
    );
    // Two children, the first with two of its own and more to load, and then another family.
    let rows = [row(0), row(1), row(2), row(2), more, row(1), row(0), row(1)];
    assert_eq!(
        super::branches(&rows),
        [0, 0b10, 0b110, 0b10, 0b10, 0, 0, 0]
    );
}

#[test]
fn only_visible_rows_claim_a_running_session_once_per_frame() {
    let marks = super::Marks::default();
    let ids = ["parent".to_owned(), "child".to_owned()];
    let index = super::HashMap::from([(ids[0].clone(), 0), (ids[1].clone(), 1)]);
    let row = cpui::Rect::new(0., 10., 200., 34.);
    marks.end(cpui::Rect::new(0., 0., 200., 100.));
    marks.begin();
    assert!(!marks.claim(cpui::Rect::new(0., 110., 200., 34.), &index, &ids));
    assert!(marks.claim(row, &index, &ids[1..]));
    assert!(marks.claim(row, &index, &ids));
    assert!(!marks.claim(row, &index, &ids));
    marks.begin();
    assert!(marks.claim(row, &index, &ids));
}
