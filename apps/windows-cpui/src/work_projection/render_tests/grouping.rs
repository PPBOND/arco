use super::*;

#[test]
fn closing_or_replacing_a_search_cancels_its_pending_history_reveal() {
    for close in [true, false] {
        let mut f = opened_fixture(
            vec![item(
                100,
                ItemKind::AgentMessage {
                    text: "recent".into(),
                    streaming: false,
                },
            )],
            true,
        );
        let (backend, mut requests) = crate::backend::Backend::recording();
        f.0.backend = Some(backend);
        f.0.product.finder.open = true;
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
        d.app.0.product.finder.results =
            crate::application::FindResults::from_reply(&json!({"matches":[{"ordinal":1}]}));
        d.app.0.find_target();
        d.frame();
        assert!(d.app.0.loading);
        assert_history_request(&mut requests, d.app.0.generation);
        if close {
            d.click(Role::Button, "关闭查找");
            d.frame();
        } else {
            d.app.0.product.finder.query = "missing".into();
            d.app.0.submit_find();
            let id = d.app.0.product.next;
            d.app.0.receive_reply(id, json!({"matches":[]}));
        }
        assert!(d.app.0.find_reveal.is_none());
        assert!(d.app.0.restore.is_none());
        let older = earlier_messages();
        d.app.0.update_model(crate::backend::Update::Earlier(
            d.app.0.generation,
            arco_proto::rpc::ThreadItemsResult {
                items: older,
                has_more: true,
            },
        ));
        d.app.0.finish_history_for_test();
        d.frame();
        d.frame();
        assert!(!has(&d, "older hidden preamble"), "close={close}");
        assert!(!d.app.0.loading, "close={close}");
        assert!(d.app.0.has_more);
    }
}

fn earlier_messages() -> Vec<arco_proto::Item> {
    let older = vec![
        item(
            1,
            ItemKind::AgentMessage {
                text: "older hidden preamble".into(),
                streaming: false,
            },
        ),
        tool(2),
        item(
            3,
            ItemKind::AgentMessage {
                text: "older final".into(),
                streaming: false,
            },
        ),
    ];
    older
}

#[test]
fn closing_a_search_cancels_its_restore_while_an_event_pin_delays_it() {
    let mut f = fixture();
    f.0.timeline.set(item(
        100,
        ItemKind::AgentMessage {
            text: "recent".into(),
            streaming: false,
        },
    ));
    f.0.has_more = true;
    f.0.product.finder.open = true;
    let mut d = crate::test_driver::Driver::with_size(f, 1000., 720.);
    d.app.0.product.finder.results =
        crate::application::FindResults::from_reply(&json!({"matches":[{"ordinal":1}]}));
    d.app.0.find_target();
    d.frame();
    let older = older_messages();
    d.app.0.update_model(crate::backend::Update::Earlier(
        d.app.0.generation,
        arco_proto::rpc::ThreadItemsResult {
            items: older,
            has_more: true,
        },
    ));
    d.app.0.finish_history_for_test();
    d.app.0.bookmarks.insert("fixture".into(), (100, 0, 0.));
    d.app.0.event(
        1,
        arco_proto::ThreadEvent::ItemUpdated {
            item: item(
                100,
                ItemKind::AgentMessage {
                    text: "recent update".into(),
                    streaming: false,
                },
            ),
        },
    );
    assert!(d.app.0.pinned.is_some());
    d.frame();
    assert!(d.app.0.restore.is_some());
    assert_eq!(d.app.0.find_reveal, Some(1));
    d.app.0.close_find();
    assert!(d.app.0.restore.is_none());
    for _ in 0..3 {
        d.frame();
    }
    assert!(d.app.0.find_reveal.is_none());
    assert!(!d.app.0.loading);
}

fn older_messages() -> Vec<arco_proto::Item> {
    let older = vec![
        item(
            1,
            ItemKind::AgentMessage {
                text: "older preamble".into(),
                streaming: false,
            },
        ),
        tool(2),
        item(
            3,
            ItemKind::AgentMessage {
                text: "older final".into(),
                streaming: false,
            },
        ),
    ];
    older
}
