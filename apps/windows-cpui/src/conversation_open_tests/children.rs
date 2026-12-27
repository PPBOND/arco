use super::*;

#[test]
fn child_open_rejection_retry_and_late_replies_keep_their_own_epoch() {
    let mut driver = fixture(true, 900.);
    assert!(!progress(&driver).is_empty());
    assert!(!has_button(&driver, "Retry"));
    let old_epoch = driver.app.conversation.child.epoch;
    let rejected = driver.app.conversation.product.next;
    pump(
        &mut driver,
        [Update::Rejected(
            rejected,
            "timeout".into(),
            "Child history timed out.".into(),
        )],
    );
    assert!(has_text(&driver, "Child history timed out."));
    assert!(progress(&driver).is_empty());
    driver.click(Role::Button, "Retry");
    driver.frame();
    let epoch = driver.app.conversation.child.epoch;
    assert!(epoch > old_epoch);
    assert!(!has_text(&driver, "Child history timed out."));
    assert!(!progress(&driver).is_empty());
    let child = driver.app.conversation.child.id.clone();
    let result = opened(&driver.app.conversation, &child);
    driver.app.conversation.child_rejected(
        old_epoch,
        child::Read::Open,
        "timeout",
        "Obsolete child failure".into(),
    );
    driver.app.conversation.child_reply(
        old_epoch,
        child::Read::Open,
        serde_json::to_value(&result).unwrap(),
    );
    driver.frame();
    assert!(!has_text(&driver, "Obsolete child failure"));
    assert!(!progress(&driver).is_empty());
    let reply = driver.app.conversation.product.next;
    pump(
        &mut driver,
        [Update::Reply(reply, serde_json::to_value(result).unwrap())],
    );
    assert!(progress(&driver).is_empty());
    assert!(!has_button(&driver, "Retry"));
    assert!(driver.app.conversation.open_error.is_none());
    assert_eq!(driver.app.conversation.child.epoch, epoch);
}

#[test]
fn a_partial_final_snapshot_keeps_the_unseen_bookmark_until_its_row_arrives() {
    let mut driver = fixture(false, 900.);
    let selected = driver.app.conversation.selected.clone();
    driver
        .app
        .conversation
        .bookmarks
        .insert(selected.clone(), crate::reading::Place::item(63, 0, -4.));
    driver.app.conversation.reopen();
    let generation = driver.app.conversation.generation;
    let mut result = opened(&driver.app.conversation, &driver.app.conversation.selected);
    populate_partial_page(&mut result);
    result.has_more = false;
    driver
        .app
        .conversation
        .update_model(Update::opened(generation, result));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while driver.app.conversation.timeline.rows.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "history worker did not prepare the first frame"
        );
        // A clock that spends the whole budget on the first row keeps the snapshot partial.
        let start = std::time::Instant::now();
        let mut reads = 0;
        driver
            .app
            .conversation
            .poll_history_with_clock(cpui::Waker::new(|| {}), || {
                reads += 1;
                start + std::time::Duration::from_millis(if reads > 1 { 5 } else { 0 })
            });
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(driver.app.conversation.opening);
    assert!(!driver.app.conversation.timeline.projection.contains(63));
    driver.frame();
    assert_eq!(
        driver.app.conversation.restore,
        Some(crate::reading::Place::item(63, 0, -4.))
    );
    driver.app.conversation.finish_history_for_test();
    for _ in 0..6 {
        driver.frame();
    }
    assert!(!driver.app.conversation.opening);
    assert!(driver.app.conversation.restore.is_none());
    assert!(has_text(&driver, "Restored bookmark target"));
}

fn populate_partial_page(result: &mut arco_proto::rpc::ThreadOpenResult) {
    result.items = (0..64)
        .map(|ordinal| arco_proto::Item {
            id: format!("bookmark-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::AgentMessage {
                text: if ordinal == 63 {
                    "Restored bookmark target".into()
                } else {
                    format!("History row {ordinal}")
                },
                streaming: false,
            },
        })
        .collect();
}

fn child_message(ordinal: u64) -> arco_proto::Item {
    let text = format!("Child message {ordinal}. ").repeat(12);
    let content = vec![arco_proto::ContentBlock::Text { text }];
    live_item(
        &format!("child-{ordinal}"),
        ordinal,
        arco_proto::ItemKind::user(content),
    )
}

/// Where the messages of the child stand.
fn child_messages(driver: &Driver<Page>) -> Vec<(u64, i64)> {
    let nodes = driver.nodes();
    let shown = nodes.iter().filter_map(|(_, node)| {
        let text = node.label().or(node.value())?;
        let rest = text.strip_prefix("Child message ")?;
        let number = rest.split('.').next()?.parse().ok()?;
        Some((number, node.bounds()?.y0.round() as i64))
    });
    let mut shown: Vec<_> = shown.collect();
    shown.sort_unstable();
    shown.dedup();
    shown
}

/// The way back to where the reader was in a child leads through a page that does not load.
#[test]
fn a_failed_page_of_a_child_waits_for_the_reader() {
    let mut driver = fixture(true, 900.);
    let child = driver.app.conversation.child.id.clone();
    let answer = |driver: &mut Driver<Page>, range: std::ops::Range<u64>| {
        let mut result = opened(&driver.app.conversation, &child);
        result.items = range.map(child_message).collect();
        result.has_more = true;
        let app = &mut driver.app.conversation;
        app.receive_reply(app.product.next, serde_json::to_value(result).unwrap());
        app.finish_history_for_test();
        for _ in 0..6 {
            driver.frame();
        }
    };
    answer(&mut driver, 50..100);
    let at = child_messages(&driver)[1];
    let nodes = driver.nodes();
    let node = nodes.iter().map(|(_, node)| node).find(|node| {
        let text = node.label().or(node.value());
        text.is_some_and(|text| text.starts_with(&format!("Child message {}.", at.0)))
    });
    let center = crate::test_driver::center(node.unwrap());
    driver.ctx.input.pointer = Some(center);
    for _ in 0..3 {
        driver.ctx.input.scroll = -600.;
        driver.frame();
    }
    for _ in 0..6 {
        driver.frame();
    }
    driver.app.conversation.reload_child();
    // This page does not reach what was there.
    answer(&mut driver, 300..330);
    let app = &mut driver.app.conversation;
    let earlier = app.product.next;
    app.reject_reply(earlier, "busy".into(), "Disk is busy".into());
    for _ in 0..20 {
        driver.frame();
    }
    let next = driver.app.conversation.product.next;
    assert_eq!(next, earlier, "it asks again and again");
    assert!(has_text(&driver, "Disk is busy"));
    driver.app.conversation.child_earlier();
    assert_eq!(driver.app.conversation.product.next, earlier + 1);
}

#[test]
fn a_reader_at_the_top_of_a_child_stays_there_whatever_comes_in() {
    let mut driver = fixture(true, 900.);
    let child = driver.app.conversation.child.id.clone();
    let answer = |driver: &mut Driver<Page>, value: serde_json::Value| {
        let app = &mut driver.app.conversation;
        let request = app.product.next;
        app.receive_reply(request, value);
        app.finish_history_for_test();
        for _ in 0..6 {
            driver.frame();
        }
    };
    let page = |driver: &Driver<Page>, range: std::ops::Range<u64>, seq: u64| {
        let mut result = opened(&driver.app.conversation, &child);
        result.items = range.map(child_message).collect();
        (result.has_more, result.seq) = (true, seq);
        serde_json::to_value(result).unwrap()
    };
    let first = page(&driver, 50..100, 0);
    answer(&mut driver, first);
    let at = child_messages(&driver)[1];
    let node = driver.nodes().into_iter().map(|(_, node)| node);
    let mut node = node.filter(|node| {
        let text = node.label().or(node.value());
        text.is_some_and(|text| text.starts_with(&format!("Child message {}.", at.0)))
    });
    driver.ctx.input.pointer = Some(crate::test_driver::center(&node.next().unwrap()));
    for _ in 0..200 {
        driver.ctx.input.scroll = -600.;
        driver.frame();
    }
    let still = |driver: &Driver<Page>, before: &[(u64, i64)], what: &str| {
        let now = child_messages(driver);
        let place = |rows: &[(u64, i64)]| rows.iter().find(|row| row.0 == 51).copied();
        assert!(place(before).is_some(), "{before:?}");
        assert_eq!(place(before), place(&now), "{what}: {now:?}");
    };
    let before = child_messages(&driver);
    let earlier = driver.app.conversation.product.next;
    assert!(driver.app.conversation.child_history_cursor().1);

    let event = ThreadEvent::ItemAdded {
        item: child_message(100),
    };
    driver.app.conversation.child_event(1, event);
    for _ in 0..4 {
        driver.frame();
    }
    still(&driver, &before, "new output");

    let items: Vec<_> = (20..50).map(child_message).collect();
    driver
        .app
        .conversation
        .receive_reply(earlier, json!({"items":items, "hasMore":true}));
    driver.app.conversation.finish_history_for_test();
    for _ in 0..6 {
        driver.frame();
    }
    assert!(
        driver
            .app
            .conversation
            .child_history_timeline()
            .item_count()
            == 81
    );
    still(&driver, &before, "the page before");

    // A missed event: it is read again, and what was read stays meanwhile.
    let event = ThreadEvent::ItemAdded {
        item: child_message(103),
    };
    driver.app.conversation.child_event(9, event);
    for _ in 0..4 {
        driver.frame();
    }
    still(&driver, &before, "while it is read again");
    let again = page(&driver, 60..104, 9);
    answer(&mut driver, again);
    assert_eq!(
        driver.app.conversation.child_history_cursor(),
        (Some(20), true)
    );
    still(&driver, &before, "read again");
}
