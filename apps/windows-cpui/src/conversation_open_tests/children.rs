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
        .insert(selected.clone(), (63, 0, -4.));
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
    assert_eq!(driver.app.conversation.restore, Some((63, 0, -4.)));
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
