use super::*;

#[test]
fn long_user_messages_fold_at_the_original_height_and_open_one_at_a_time() {
    let long = |name: &str| {
        (1..=16)
            .map(|line| format!("{name} line {line} of a long pasted prompt"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (first, second) = (long("First"), long("Second"));
    let mut page = fixture(false, 1.);
    page.conversation.timeline.set(user(163, &first));
    page.conversation.timeline.set(user(164, &second));
    let d = driver(page, 900., 900.);
    verify_message_folding(d, first, second)
}

fn verify_message_folding(
    mut d: crate::test_driver::Driver<crate::conversation_layout_tests::Page>,
    first: String,
    second: String,
) {
    let prefs = d.app.conversation.product.prefs.clone();
    let (show, less) = (
        assets::text(&prefs, "item.showFull"),
        assets::text(&prefs, "item.showLess"),
    );
    // A one-line message keeps its plain bubble.
    assert!(
        buttons(&d, &show).len() == 2 && buttons(&d, &less).is_empty(),
        "Only the two long messages fold"
    );
    for (message, toggle) in [
        (&first, buttons(&d, &show)[0]),
        (&second, buttons(&d, &show)[1]),
    ] {
        let body = text(&d, message).bounds().unwrap();
        assert!(
            (toggle.y0 - body.y0 - (user_message::FOLDED + 4.) as f64).abs() < 1.5,
            "The control must sit 4 pixels below the 176-pixel fold: text={body:?}, button={toggle:?}"
        );
        assert!(
            (toggle.x0 - body.x0).abs() < 1.,
            "The control starts at the text's edge: text={body:?}, button={toggle:?}"
        );
    }
    let second_toggle = buttons(&d, &show)[1];
    d.click_at(middle(second_toggle));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(
        buttons(&d, &show).len(),
        1,
        "The first message stays folded"
    );
    let open = buttons(&d, &less);
    assert_eq!(open.len(), 1);
    let body = text(&d, &second).bounds().unwrap();
    assert!(
        body.y1 - body.y0 > 16. * 20.,
        "The opened message shows all 16 lines: {body:?}"
    );
    assert!(
        open[0].y0 >= body.y1 + 3.,
        "Show less follows the whole text: text={body:?}, button={open:?}"
    );
    d.click_at(middle(open[0]));
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(buttons(&d, &show).len(), 2);
    assert!(buttons(&d, &less).is_empty());
}

#[test]
fn dragging_the_scrollbar_to_the_top_loads_older_history() {
    let mut page = fixture(false, 1.);
    let c = &mut page.conversation;
    (c.has_more, c.history_before, c.snapshot_ready) = (true, Some(0), true);
    // Nothing is asked of a host that is gone.
    c.product.connected = true;
    let mut d = driver(page, 900., 900.);
    assert!(
        !d.app.conversation.loading,
        "Opening at the latest message must not page in older history"
    );
    let input = d
        .node(
            Role::MultilineTextInput,
            &assets::text(&d.app.conversation.product.prefs, "native.messageLabel"),
        )
        .bounds()
        .unwrap();
    // The viewport ends 26 pixels above the input; at the end, the 24-pixel thumb sits 2 pixels
    // above that, 2 pixels from the right edge.
    let thumb = (900. - 5., input.y0 as f32 - 26. - 2. - 12.);
    d.ctx.input.pointer = Some(thumb);
    d.frame();
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    for y in [600., 300., 60.] {
        d.ctx.input.pointer = Some((thumb.0, y));
        d.frame();
    }
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    assert!(
        d.app.conversation.loading,
        "A scrollbar drag to the top must ask for the previous page without the wheel"
    );
}

pub(super) fn text(d: &Driver<Page>, value: &str) -> Node {
    d.nodes()
        .into_iter()
        .find(|(_, node)| node.role() == Role::Label && node.value() == Some(value))
        .unwrap_or_else(|| panic!("Missing actual rendered text {value}"))
        .1
}
