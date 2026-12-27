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
