use super::*;

#[test]
fn selection_order_survives_a_move_to_a_lower_numbered_pane() {
    let (Fixture(mut app), mut wire) = fixture("en", false);
    add_other(&mut app);
    app.open_beside(OTHER.into());
    app.open_side_chat();
    assert!(app.ask_side("First", None));
    let (first, _) = question(&mut wire);
    app.deliver(Update::Reply(first, json!({"answer":"One"})));
    app.close_split_of(OTHER);
    app.open(OTHER.into());
    assert!(app.ask_side("Second", None));
    let (second, _) = question(&mut wire);
    assert!(second < first);
    let entries = &app.product.side_questions.panel.as_ref().unwrap().entries;
    assert!(entries[0].id < entries[1].id);
}

#[test]
fn a_queued_steer_is_consumed_once_and_can_be_copied() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    app.0.ask_side("Question", None);
    question(&mut wire);
    app.0.ask_side("Added context", None);
    app.0.control_side(SideAction::SteerQueued);
    let calls = rpcs(&mut wire);
    let [(id, "threads.controlSideChat", _)] = calls.as_slice() else {
        panic!()
    };
    app.0.receive_reply(*id, json!({}));
    assert!(
        app.0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .queue
            .is_empty()
    );
    let mut d = Driver::with_size(app, 1440., 900.);
    assert_eq!(
        select_and_copy(&mut d, "Added context"),
        "Question\nAdded context"
    );
}

#[test]
fn a_cancelled_side_question_copies_its_visible_status() {
    let (mut app, _wire) = fixture("zh", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("Cancel me", None));
    app.0.close_side_chat();
    app.0.open_side_chat();
    let cancelled = words(&app.0.product.prefs).cancelled;
    let mut d = Driver::with_size(app, 1440., 900.);
    assert_eq!(select_and_copy(&mut d, cancelled), cancelled);
}

#[test]
fn select_all_in_a_side_answer_includes_every_markdown_block() {
    let (mut app, mut wire) = fixture("en", false);
    app.0.open_side_chat();
    assert!(app.0.ask_side("Question stays outside the answer", None));
    let (id, _) = question(&mut wire);
    app.0.receive_reply(id, json!({"answer":"# Final judgement\n\nFirst paragraph.\n\n**Second** paragraph.\n\n1. One\n2. Two\n\nLast paragraph."}));
    let mut d = Driver::with_size(app, 1440., 900.);
    let copy = select_and_copy(&mut d, "First paragraph.");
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

fn select_and_copy(d: &mut Driver<Fixture>, text: &str) -> String {
    for _ in 0..6 {
        d.frame();
    }
    let first = visible_text(d, text).bounds().unwrap();
    d.ctx.input.pointer = Some(((first.x0 + 0.1) as f32, ((first.y0 + first.y1) / 2.) as f32));
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some(((first.x1 - 0.1) as f32, ((first.y0 + first.y1) / 2.) as f32));
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.key(cpui::Key::SelectAll);
    d.ctx.input.keys.push(cpui::Key::Copy);
    d.frame().clipboard.or_else(|| d.frame().clipboard).unwrap()
}
