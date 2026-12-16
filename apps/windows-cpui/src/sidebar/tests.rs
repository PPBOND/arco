#[test]
fn section_titles_leave_their_count_to_the_count_slot() {
    assert_eq!(
        super::section_title("Older projects ({n})"),
        "Older projects"
    );
    assert_eq!(super::section_title("较早的项目（{n}）"), "较早的项目");
    assert_eq!(super::section_title("Archived"), "Archived");
}
