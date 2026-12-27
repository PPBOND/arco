use super::*;

#[tokio::test]
async fn project_and_global_pages_can_finish_out_of_order_on_direct_and_relay_connections() {
    for mut driver in [ChannelDriver::new(), ChannelDriver::relay()] {
        let mut app = crate::Conversation::default();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.catalogue.cursor = Some("global".into());
        app.more_catalogue();
        app.load_project_group("C:/work");
        for _ in 0..2 {
            driver.commands.send(commands.try_recv().unwrap()).unwrap();
        }
        let history = driver.request().await;
        let project = driver.request().await;
        assert_eq!(history["params"]["cursor"], "global");
        assert_eq!(project["params"]["projectPath"], "C:/work");
        assert_eq!(project["method"], "threads.list");
        driver.reply(
            project["id"].as_u64().unwrap(),
            json!({"threads":[open_snapshot("earlier")["thread"]],"nextCursor":"more"}),
        );
        app.update_model(driver.update().await);
        let scope = crate::catalogue::Scope::Project("C:/work".into());
        assert!(app.product.catalogue.ids.contains_key("earlier"));
        assert!(app.catalog_pending);
        driver.reply(
            history["id"].as_u64().unwrap(),
            json!({"threads":[],"nextCursor":null}),
        );
        app.update_model(driver.update().await);
        assert!(!app.catalog_pending && app.product.catalogue.cursor.is_none());
        assert_eq!(
            app.product.catalogue.pages[&scope].cursor.as_deref(),
            Some("more")
        );
        driver.finish().await;
    }
}

#[tokio::test]
async fn malformed_history_replies_keep_their_generation_and_catalog_errors_separate() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["fixture"]);
    for command in [
        Command::Open(41, "fixture".into()),
        Command::Earlier(42, "fixture".into(), 100, 0),
    ] {
        let generation = match &command {
            Command::Open(g, _) | Command::Earlier(g, ..) => *g,
            _ => unreachable!(),
        };
        driver.commands.send(command).unwrap();
        let request = driver.request().await;
        driver.reply(request["id"].as_u64().unwrap(), json!({"items":"invalid"}));
        assert!(
            matches!(driver.update().await, Update::ThreadFailed(g, code, message)
                    if g == generation && code == "invalid_response" && !message.is_empty())
        );
    }
    driver.commands.send(Command::Catalog(json!({}))).unwrap();
    let request = driver.request().await;
    driver.reply(
        request["id"].as_u64().unwrap(),
        json!({"threads":"invalid"}),
    );
    assert!(matches!(driver.update().await, Update::Failed(message) if !message.is_empty()));
    driver
        .commands
        .send(Command::Open(43, "fixture".into()))
        .unwrap();
    let request = driver.request().await;
    driver.reply(request["id"].as_u64().unwrap(), open_snapshot("fixture"));
    let Update::Opened(43, open) = driver.update().await else {
        panic!("missing reply")
    };
    assert!(!open.into_snapshot().await.items.is_empty());
    driver.finish().await;
}

#[tokio::test]
async fn rapid_history_switches_and_reopens_keep_the_latest_body_and_send_receipts() {
    for same_thread in [false, true] {
        let mut driver = ChannelDriver::new();
        driver
            .commands
            .send(Command::Rpc(
                901,
                "threads.send",
                json!({"clientMessageId":"original"}),
            ))
            .unwrap();
        driver
            .commands
            .send(Command::Rpc(
                902,
                "threads.respond",
                json!({"requestId":"approval"}),
            ))
            .unwrap();
        for generation in 1..=72 {
            let id = if same_thread {
                "history".into()
            } else {
                format!("history-{generation}")
            };
            driver.subscriptions(&[&id]);
            driver
                .commands
                .send(Command::Open(generation, id.clone()))
                .unwrap();
            if generation == 1 {
                driver
                    .commands
                    .send(Command::Earlier(generation, id, 100, 0))
                    .unwrap();
            }
        }
        verify_latest_open(&mut driver, same_thread).await;
        assert!(driver.updates.try_recv().is_err());
        driver.finish().await;
    }
}

async fn verify_latest_open(driver: &mut ChannelDriver, same_thread: bool) {
    let (mut opens, mut first, mut earlier, mut latest) = (0, None, None, None);
    let mut control_ids = Vec::new();
    while opens < 72 {
        let request = driver.request().await;
        let id = request["id"].as_u64().unwrap();
        match request["method"].as_str().unwrap() {
            "threads.send" | "threads.respond" => control_ids.push(id),
            "threads.items" => earlier = Some(id),
            "threads.open" => {
                opens += 1;
                first.get_or_insert(id);
                latest = Some((
                    id,
                    request["params"]["threadId"].as_str().unwrap().to_owned(),
                ));
            }
            "threads.close" => assert!(!same_thread),
            other => panic!("Unexpected transport method: {other}"),
        }
    }
    assert_eq!(control_ids.len(), 2);
    driver.reply(first.unwrap(), json!({"stale":"malformed snapshot"}));
    driver.reply(earlier.unwrap(), json!({"stale":"malformed page"}));
    for id in control_ids {
        driver.reply(id, json!({"accepted":true}));
    }
    let (id, thread) = latest.unwrap();
    driver.reply(id, open_snapshot(&thread));
    let mut receipts = std::collections::BTreeSet::new();
    let mut shown = false;
    for _ in 0..3 {
        match driver.update().await {
            Update::Reply(id, value) => {
                assert_eq!(value["accepted"], true);
                receipts.insert(id);
            }
            Update::Opened(generation, open) => {
                assert_eq!(generation, 72);
                let open = open.into_snapshot().await;
                assert_eq!(open.thread.id, thread);
                assert_eq!(open.items.len(), 1);
                assert!(
                    matches!(&open.items[0].kind, arco_proto::ItemKind::AgentMessage { text, .. } if text == "Latest body")
                );
                shown = true;
            }
            _ => panic!("Superseded history must not reject or apply a late reply"),
        }
    }
    assert_eq!(receipts, std::collections::BTreeSet::from([901, 902]));
    assert!(shown);
}

#[tokio::test]
async fn superseded_history_releases_a_full_request_slot_before_the_capacity_check() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["new"]);
    for id in 0..31 {
        driver
            .commands
            .send(Command::Rpc(
                id,
                "threads.send",
                json!({"clientMessageId":id}),
            ))
            .unwrap();
    }
    driver
        .commands
        .send(Command::Earlier(1, "old".into(), 100, 0))
        .unwrap();
    driver
        .commands
        .send(Command::Open(2, "new".into()))
        .unwrap();
    let (mut sends, mut earlier) = (Vec::new(), None);
    let latest = loop {
        let request = driver.request().await;
        let id = request["id"].as_u64().unwrap();
        match request["method"].as_str().unwrap() {
            "threads.send" => sends.push(id),
            "threads.items" => earlier = Some(id),
            "threads.open" => break id,
            other => panic!("Unexpected transport method: {other}"),
        }
    };
    assert_eq!(sends.len(), 31);
    driver.reply(earlier.unwrap(), json!({"stale":"malformed page"}));
    for id in sends {
        driver.reply(id, json!({}));
    }
    driver.reply(latest, open_snapshot("new"));
    let mut receipts = std::collections::BTreeSet::new();
    let mut shown = false;
    for _ in 0..32 {
        match driver.update().await {
            Update::Reply(id, _) => {
                receipts.insert(id);
            }
            Update::Opened(2, open) => {
                assert_eq!(open.snapshot.thread.id, "new");
                shown = true;
            }
            _ => panic!("A replaceable old page must not prevent the current open"),
        }
    }
    assert_eq!(receipts, (0..31).collect::<std::collections::BTreeSet<_>>());
    assert!(shown);
    driver.finish().await;
}

#[tokio::test]
async fn a_new_open_preserves_current_history_and_non_replaceable_requests_at_capacity() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["current"]);
    for id in 0..31 {
        driver
            .commands
            .send(Command::Rpc(id, "threads.respond", json!({})))
            .unwrap();
    }
    driver
        .commands
        .send(Command::Earlier(2, "current".into(), 100, 0))
        .unwrap();
    driver
        .commands
        .send(Command::Open(2, "current".into()))
        .unwrap();
    let mut earlier = None;
    let mut controls = Vec::new();
    for _ in 0..32 {
        let request = driver.request().await;
        let id = request["id"].as_u64().unwrap();
        match request["method"].as_str().unwrap() {
            "threads.respond" => controls.push(id),
            "threads.items" => earlier = Some(id),
            other => panic!("Unexpected transport method: {other}"),
        }
    }
    assert!(matches!(driver.update().await, Update::ThreadFailed(2, code, _) if code == "busy"));
    for id in controls {
        driver.reply(id, json!({}));
    }
    driver.reply(earlier.unwrap(), json!({"items":[],"hasMore":false}));
    let mut receipts = std::collections::BTreeSet::new();
    let mut page = false;
    for _ in 0..32 {
        match driver.update().await {
            Update::Reply(id, _) => {
                receipts.insert(id);
            }
            Update::Earlier(2, _) => page = true,
            _ => panic!("Current requests must survive an unsuccessful admission"),
        }
    }
    assert_eq!(receipts, (0..31).collect::<std::collections::BTreeSet<_>>());
    assert!(page);
    driver.finish().await;
}

#[tokio::test]
async fn retained_hot_and_shared_child_subscriptions_close_only_after_the_last_reference() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["A", "B", "A"]);
    driver.commands.send(Command::Open(1, "A".into())).unwrap();
    let a = driver.request().await;
    assert_eq!(a["method"], "threads.open");
    driver.reply(a["id"].as_u64().unwrap(), open_snapshot("A"));
    assert!(matches!(driver.update().await, Update::Opened(1, _)));
    driver.subscriptions(&["A", "B"]);
    driver.commands.send(Command::Open(2, "B".into())).unwrap();
    let b = driver.request().await;
    assert_eq!(b["method"], "threads.open");
    driver.reply(b["id"].as_u64().unwrap(), open_snapshot("B"));
    assert!(matches!(driver.update().await, Update::Opened(2, _)));
    driver.subscriptions(&["B", "A", "A"]);
    driver
        .commands
        .send(Command::Rpc(99, "app.ping", json!({})))
        .unwrap();
    let ping = driver.request().await;
    assert_eq!(
        ping["method"], "app.ping",
        "cache eviction must retain a child reference"
    );
    driver.reply(ping["id"].as_u64().unwrap(), json!({}));
    assert!(matches!(driver.update().await, Update::Reply(99, _)));
    driver.subscriptions(&["B"]);
    let close = driver.request().await;
    assert_eq!(close["method"], "threads.close");
    assert_eq!(close["params"]["threadId"], "A");
    driver.reply(close["id"].as_u64().unwrap(), json!({}));
    driver.subscriptions(&[]);
    let close = driver.request().await;
    assert_eq!(close["params"]["threadId"], "B");
    driver.finish().await;
}

#[tokio::test]
async fn a_late_superseded_open_cleans_up_only_an_unwanted_subscription() {
    for retained in [false, true] {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A"]);
        driver.commands.send(Command::Open(1, "A".into())).unwrap();
        let a = driver.request().await;
        driver.subscriptions(if retained { &["A", "B"] } else { &["B"] });
        driver.commands.send(Command::Open(2, "B".into())).unwrap();
        if !retained {
            let close = driver.request().await;
            assert_eq!(close["method"], "threads.close");
            assert_eq!(close["params"]["threadId"], "A");
        }
        let b = driver.request().await;
        assert_eq!(b["method"], "threads.open");
        driver.reply(a["id"].as_u64().unwrap(), open_snapshot("A"));
        if !retained {
            let close = driver.request().await;
            assert_eq!(close["method"], "threads.close");
            assert_eq!(close["params"]["threadId"], "A");
        }
        driver.reply(b["id"].as_u64().unwrap(), open_snapshot("B"));
        assert!(matches!(driver.update().await, Update::Opened(2, _)));
        assert!(
            driver.requests.try_recv().is_err(),
            "a retained hot subscription must not be closed"
        );
        assert!(
            driver.updates.try_recv().is_err(),
            "the retired generation must not be applied"
        );
        driver.finish().await;
    }
}

#[tokio::test]
async fn an_open_for_the_wrong_thread_cannot_install_history_or_relay_guards() {
    let mut driver = ChannelDriver::relay();
    driver.subscriptions(&["A"]);
    let mut wrong = open_snapshot("B");
    wrong["incarnation"] = json!("wrong");
    wrong["turnId"] = json!("other");
    wrong["pendingActions"] = json!([]);
    for command in [
        Command::Open(1, "A".into()),
        Command::Rpc(7, "threads.open", json!({"threadId":"A"})),
    ] {
        driver.commands.send(command).unwrap();
        let request = driver.request().await;
        driver.reply(request["id"].as_u64().unwrap(), wrong.clone());
        assert!(matches!(
            driver.update().await,
            Update::ThreadFailed(1, code, _) | Update::Rejected(7, code, _)
                if code == "invalid_response"
        ));
    }
    driver
        .commands
        .send(Command::Rpc(
            8,
            "threads.interrupt",
            json!({"threadId":"A"}),
        ))
        .unwrap();
    assert_eq!(driver.request().await["method"], "threads.relayActions");
    driver.finish().await;
}

#[tokio::test]
async fn starts_and_forks_release_only_unwanted_new_subscriptions() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["kept"]);
    for (command, thread, close) in [
        (Command::Rpc(1, "threads.start", json!({})), "started", true),
        (
            Command::Submission(2, "threads.start", Arc::new(json!({}))),
            "picture",
            true,
        ),
        (Command::Rpc(3, "threads.fork", json!({})), "forked", true),
        (Command::Rpc(4, "threads.fork", json!({})), "kept", false),
        (
            Command::Rpc(5, "threads.start", json!({"recoverOnly":true})),
            "receipt",
            false,
        ),
        (
            Command::Rpc(6, "threads.start", json!({"parentId":"kept"})),
            "child",
            false,
        ),
    ] {
        driver.commands.send(command).unwrap();
        let request = driver.request().await;
        assert_ne!(request["method"], "threads.close");
        driver.reply(
            request["id"].as_u64().unwrap(),
            json!({"thread":{"id":thread}}),
        );
        assert!(
            matches!(driver.update().await, Update::Reply(_, value) if value["thread"]["id"] == thread)
        );
        if close {
            let release = driver.request().await;
            assert_eq!(release["method"], "threads.close");
            assert_eq!(release["params"]["threadId"], thread);
        }
    }
    driver
        .commands
        .send(Command::Rpc(7, "app.ping", json!({})))
        .unwrap();
    assert_eq!(driver.request().await["method"], "app.ping");
    driver.finish().await;
}

#[tokio::test]
async fn a_pane_and_a_child_can_reopen_the_same_thread_without_cancelling_each_other() {
    for child_first in [false, true] {
        let mut driver = ChannelDriver::new();
        driver.subscriptions(&["A", "B"]);
        let main = Command::Reopen(1 << 40, "A".into());
        let child = Command::Rpc(7, "threads.open", json!({"threadId":"A"}));
        let mut pair = [main, child];
        if child_first {
            pair.reverse();
        }
        for command in pair {
            driver.commands.send(command).unwrap();
        }
        driver.commands.send(Command::Open(2, "B".into())).unwrap();
        let mut first = Some(driver.request().await);
        let other = driver.request().await;
        assert_eq!(other["params"]["threadId"], "B");
        for child in [child_first, !child_first] {
            let request = match first.take() {
                Some(first) => first,
                None => driver.request().await,
            };
            assert_eq!(request["params"]["threadId"], "A");
            let limit = if child {
                OPEN_PAGE_LIMIT
            } else {
                EARLIER_PAGE_LIMIT
            };
            assert_eq!(request["params"]["limit"], limit);
            driver.reply(request["id"].as_u64().unwrap(), open_snapshot("A"));
            if child {
                assert!(matches!(driver.update().await, Update::Reply(7, _)));
            } else {
                assert!(matches!(driver.update().await, Update::Opened(g, _) if g == 1 << 40));
            }
        }
        driver.reply(other["id"].as_u64().unwrap(), open_snapshot("B"));
        assert!(matches!(driver.update().await, Update::Opened(2, _)));
        driver.finish().await;
    }
}

#[tokio::test]
async fn a_late_old_open_cannot_close_a_newer_open_of_the_same_thread() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["A"]);
    driver.commands.send(Command::Open(1, "A".into())).unwrap();
    let old = driver.request().await;
    driver.subscriptions(&[]);
    let close = driver.request().await;
    assert_eq!(close["method"], "threads.close");
    driver.subscriptions(&["A"]);
    driver.commands.send(Command::Open(2, "A".into())).unwrap();
    let new = driver.request().await;
    assert_eq!(new["method"], "threads.open");
    driver.reply(old["id"].as_u64().unwrap(), open_snapshot("A"));
    driver.reply(new["id"].as_u64().unwrap(), open_snapshot("A"));
    assert!(matches!(driver.update().await, Update::Opened(2, _)));
    assert!(driver.requests.try_recv().is_err());
    assert!(driver.updates.try_recv().is_err());
    driver.finish().await;
}

#[tokio::test]
async fn late_child_open_and_untracked_timeout_replies_do_not_leak_subscriptions() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["child"]);
    driver
        .commands
        .send(Command::Rpc(7, "threads.open", json!({"threadId":"child"})))
        .unwrap();
    let child = driver.request().await;
    assert_eq!(child["params"]["limit"], OPEN_PAGE_LIMIT);
    driver.subscriptions(&[]);
    assert_eq!(driver.request().await["method"], "threads.close");
    driver.reply(child["id"].as_u64().unwrap(), open_snapshot("child"));
    let close = driver.request().await;
    assert_eq!(close["params"]["threadId"], "child");
    assert!(matches!(driver.update().await, Update::Reply(7, _)));
    driver.reply(9_000_001, open_snapshot("retired-timeout"));
    let close = driver.request().await;
    assert_eq!(close["params"]["threadId"], "retired-timeout");
    driver.finish().await;
}

#[tokio::test]
async fn subscription_changes_bypass_rpc_capacity_without_displacing_send_receipts() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["A"]);
    for id in 0..32 {
        driver
            .commands
            .send(Command::Rpc(
                id,
                "threads.send",
                json!({"clientMessageId":id}),
            ))
            .unwrap();
    }
    let mut requests = Vec::new();
    for _ in 0..32 {
        let request = driver.request().await;
        assert_eq!(request["method"], "threads.send");
        requests.push(request["id"].as_u64().unwrap());
    }
    driver.subscriptions(&[]);
    assert_eq!(driver.request().await["method"], "threads.close");
    driver
        .commands
        .send(Command::Rpc(100, "app.ping", json!({})))
        .unwrap();
    assert!(matches!(driver.update().await, Update::Rejected(100, code, _) if code == "busy"));
    for id in requests {
        driver.reply(id, json!({"accepted":true}));
    }
    let mut receipts = std::collections::BTreeSet::new();
    for _ in 0..32 {
        let Update::Reply(id, value) = driver.update().await else {
            panic!("lost a send receipt")
        };
        assert_eq!(value["accepted"], true);
        receipts.insert(id);
    }
    assert_eq!(receipts, (0..32).collect::<std::collections::BTreeSet<_>>());
    driver.finish().await;
}

#[tokio::test]
async fn newest_page_uses_fifty_items_and_older_pages_keep_snapshot_cursor_and_two_hundred_limit() {
    let mut driver = ChannelDriver::new();
    driver.subscriptions(&["A"]);
    driver.commands.send(Command::Open(1, "A".into())).unwrap();
    let open = driver.request().await;
    assert_eq!(open["params"]["limit"], OPEN_PAGE_LIMIT);
    assert_eq!(open["params"]["deferTerminalOutput"], true);
    assert!(open["params"].get("deferImages").is_none());
    let items = |range: std::ops::RangeInclusive<u64>| -> Vec<arco_proto::Item> {
        range
            .map(|ordinal| arco_proto::Item {
                id: ordinal.to_string(),
                ordinal,
                ts: None,
                turn_id: None,
                kind: arco_proto::ItemKind::AgentMessage {
                    text: ordinal.to_string(),
                    streaming: false,
                },
            })
            .collect()
    };
    let mut snapshot = open_snapshot("A");
    snapshot["items"] = json!(items(151..=200));
    snapshot["hasMore"] = json!(true);
    driver.reply(open["id"].as_u64().unwrap(), snapshot);
    let Update::Opened(1, snapshot) = driver.update().await else {
        panic!("missing newest page")
    };
    let snapshot = snapshot.into_snapshot().await;
    assert_eq!(snapshot.items.len(), 50);
    assert_eq!(snapshot.items.last().unwrap().ordinal, 200);
    assert!(snapshot.has_more);
    let before = snapshot
        .items
        .iter()
        .map(|item| item.ordinal)
        .min()
        .unwrap();
    driver
        .commands
        .send(Command::Earlier(1, "A".into(), before, snapshot.seq))
        .unwrap();
    let older = driver.request().await;
    assert_eq!(older["params"]["before"], 151);
    assert_eq!(older["params"]["snapshotSeq"], 7);
    assert_eq!(older["params"]["limit"], EARLIER_PAGE_LIMIT);
    driver.reply(
        older["id"].as_u64().unwrap(),
        json!({"items":items(1..=150),"hasMore":false}),
    );
    let Update::Earlier(1, older) = driver.update().await else {
        panic!("missing older page")
    };
    assert_eq!(older.items.first().unwrap().ordinal, 1);
    assert_eq!(older.items.last().unwrap().ordinal + 1, before);
    assert!(!older.has_more);
    driver.finish().await;
}
