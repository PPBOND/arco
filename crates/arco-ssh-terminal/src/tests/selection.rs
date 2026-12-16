use super::*;

#[test]
fn selection_copies_terminal_cells_without_ansi_or_duplicate_wide_characters() {
    let (input, _) = mpsc::sync_channel(16);
    let mut screen = Screen::new(Size::new(20, 4), TEST_BG, input);
    let mut parser = Parser::new();
    screen.advance(
        &mut parser,
        "A\x1b[32m界🙂e\u{301}\x1b[0mZ\r\nsecond line".as_bytes(),
    );
    let revision = screen.frame(None, 0).unwrap().revision;
    screen.start_selection(0, 2, false, SelectionKind::Simple);
    screen.update_selection(0, 5, true);
    assert_eq!(screen.selection_text().as_deref(), Some("界🙂e\u{301}"));
    let frame = screen.frame(Some(revision), 0).unwrap();
    assert_eq!(frame.selection, vec![(0, 1, 5)]);
    assert!(screen.frame(Some(frame.revision), 0).is_none());
    assert!(!screen.update_selection(0, 5, true));
    screen.start_selection(1, 6, false, SelectionKind::Simple);
    screen.update_selection(0, 0, false);
    assert_eq!(
        screen.selection_text().as_deref(),
        Some("A界🙂e\u{301}Z\nsecond")
    );
    assert!(screen.clear_selection());
    assert!(!screen.clear_selection());
    assert!(screen.selection_text().is_none());
    assert!(
        screen
            .frame(Some(frame.revision), 0)
            .unwrap()
            .selection
            .is_empty()
    );
}

#[test]
fn selection_preserves_soft_wraps_and_uses_scrollback_coordinates() {
    let (input, _) = mpsc::sync_channel(16);
    let mut screen = Screen::new(Size::new(8, 3), TEST_BG, input);
    let mut parser = Parser::new();
    screen.advance(&mut parser, b"abcdefghijkl\r\nrow2\r\nrow3\r\nrow4");
    assert_eq!(screen.frame(None, 5000).unwrap().offset, 2);
    screen.start_selection(0, 0, false, SelectionKind::Simple);
    screen.update_selection(1, 3, true);
    assert_eq!(screen.selection_text().as_deref(), Some("abcdefghijkl"));
    assert_eq!(screen.frame(None, -1).unwrap().selection, vec![(0, 0, 4)]);
    screen.resize(Size::new(12, 3));
    let frame = screen.frame(None, 0).unwrap();
    assert!(
        frame
            .selection
            .iter()
            .all(|&(row, col, count)| row < 3 && col + count <= 12)
    );
    screen.start_selection(usize::MAX, usize::MAX, true, SelectionKind::Word);
    assert!(screen.frame(None, 0).is_some());
}

#[test]
fn word_and_line_selection_use_terminal_semantic_boundaries() {
    let (input, _) = mpsc::sync_channel(16);
    let mut screen = Screen::new(Size::new(24, 3), TEST_BG, input);
    let mut parser = Parser::new();
    screen.advance(&mut parser, "alpha 界🙂 end\r\nnext".as_bytes());
    screen.start_selection(0, 2, false, SelectionKind::Word);
    assert_eq!(screen.selection_text().as_deref(), Some("alpha"));
    screen.start_selection(0, 7, false, SelectionKind::Word);
    assert_eq!(screen.selection_text().as_deref(), Some("界🙂"));
    screen.start_selection(0, 3, false, SelectionKind::Line);
    assert_eq!(screen.selection_text().as_deref(), Some("alpha 界🙂 end\n"));
    screen.advance(&mut parser, b"\x1b[?1049hnew screen");
    assert!(screen.selection_text().is_none());
}

#[test]
fn an_offscreen_selection_remains_copyable_without_a_visible_highlight() {
    let (input, _) = mpsc::sync_channel(16);
    let mut screen = Screen::new(Size::new(20, 3), TEST_BG, input);
    let mut parser = Parser::new();
    screen.advance(
        &mut parser,
        b"keep selected\r\none\r\ntwo\r\nthree\r\nfour\r\nfive",
    );
    screen.frame(None, 5000).unwrap();
    screen.start_selection(0, 0, false, SelectionKind::Word);
    let top = screen.frame(None, 0).unwrap();
    assert!(top.has_selection);
    assert!(!top.selection.is_empty());
    let bottom = screen.frame(None, -5000).unwrap();
    assert!(bottom.selection.is_empty());
    assert!(bottom.has_selection);
    assert_eq!(screen.selection_text().as_deref(), Some("keep"));
}

#[test]
fn resolved_word_boundaries_stay_fixed_as_a_long_soft_wrapped_word_streams() {
    let (input, _) = mpsc::sync_channel(16);
    let mut screen = Screen::new(Size::new(80, 4), TEST_BG, input);
    let mut parser = Parser::new();
    let word = "abcd".repeat(1000);
    screen.advance(&mut parser, word.as_bytes());
    screen.frame(None, 5000).unwrap();
    screen.start_selection(0, 2, false, SelectionKind::Word);
    assert_eq!(screen.selection_text().as_deref(), Some(word.as_str()));
    for _ in 0..32 {
        screen.advance(&mut parser, b"abcdefghijklmnop");
        screen.frame(None, -1).unwrap();
    }
    assert_eq!(screen.selection_text().as_deref(), Some(word.as_str()));
}
