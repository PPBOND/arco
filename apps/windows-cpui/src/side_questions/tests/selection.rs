use super::*;

#[test]
fn select_all_in_a_side_answer_includes_every_markdown_block() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("Question stays outside the answer", None));
    let (id, _) = question(&mut wire);
    app.0.receive_reply(id, json!({"answer":"# Final judgement\n\nFirst paragraph.\n\n**Second** paragraph.\n\n1. One\n2. Two\n\nLast paragraph."}));
    let mut d = Driver::with_size(app, 1440., 900.);
    for _ in 0..6 {
        d.frame();
    }
    let first = visible_text(&d, "First paragraph.").bounds().unwrap();
    d.ctx.input.pointer = Some(((first.x0 + 0.1) as f32, ((first.y0 + first.y1) / 2.) as f32));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some(((first.x1 - 0.1) as f32, ((first.y0 + first.y1) / 2.) as f32));
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.key(cpui::Key::SelectAll);
    d.ctx.input.keys.push(cpui::Key::Copy);
    let copy = d.frame().clipboard.or_else(|| d.frame().clipboard).unwrap();
    for text in [
        "Final judgement",
        "First paragraph.",
        "Second paragraph.",
        "One",
        "Two",
        "Last paragraph.",
    ] {
        assert!(copy.contains(text), "missing {text}: {copy}");
    }
    assert!(!copy.contains("Question stays outside"));
    assert!(!copy.contains("**"));
}
