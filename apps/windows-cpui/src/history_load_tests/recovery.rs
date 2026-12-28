use super::*;
use serde_json::json;

#[test]
fn adjacent_pages_after_disconnect_or_resync_cannot_keep_an_unfinished_prefix() {
    for disconnected in [false, true] {
        let mut app = fixture();
        let page = open(&app, vec![item(99, "partial", true)]);
        app.begin_history_open(1, page);
        finish(&mut app);
        if disconnected {
            app.update_model(crate::backend::Update::Disconnected("offline".into()));
            app.product.connected = true;
            app.reopen();
        } else {
            app.server_event(arco_proto::rpc::ServerEvent::AppResync {});
        }
        let mut tail = open(&app, (100..112).map(|n| item(n, "tail", false)).collect());
        tail.has_more = true;
        tail.seq = 13;
        app.begin_history_open(app.generation, tail);
        finish(&mut app);
        assert_eq!(app.history_before, Some(100));
        assert!(app.timeline.ordinal("message-99").is_none());
        app.begin_history_earlier(
            app.generation,
            ThreadItemsResult {
                items: vec![item(99, "complete", false)],
                has_more: false,
                seq: Some(13),
            },
        );
        finish(&mut app);
        assert!(signature(&app.timeline)[0].2.contains("complete"));
    }
}

fn reading_earlier(lane: Lane) -> (Conversation, String) {
    let mut app = fixture();
    let mut start = open(&app, vec![item(3, "T", true)]);
    start.has_more = true;
    let thread = match lane {
        Lane::Main => {
            app.begin_history_open(1, start);
            finish(&mut app);
            app.earlier();
            app.selected.clone()
        }
        Lane::Child => {
            start.thread.id = "codex:child".into();
            app.open_child(start.thread.id.clone(), None);
            app.child_reply(
                app.child.epoch,
                crate::child::Read::Open,
                serde_json::to_value(start).unwrap(),
            );
            finish(&mut app);
            app.child_earlier();
            app.child.id.clone()
        }
    };
    (app, thread)
}

fn earlier_reply(app: &mut Conversation, lane: Lane, page: ThreadItemsResult) {
    match lane {
        Lane::Main => app.update_model(crate::Update::Earlier(app.generation, page)),
        Lane::Child => app.child_reply(
            app.child.epoch,
            crate::child::Read::Earlier,
            crate::backend::HistoryReply::Items(page),
        ),
    }
}

fn merged_text(thread: &str, first: u64) -> crate::Update {
    crate::Update::Deltas(crate::backend::Deltas {
        thread: thread.into(),
        item: "message-2".into(),
        first,
        text: "甲乙".into(),
        ends: vec![3, 6],
    })
}

fn tool(status: &str) -> Item {
    let call = serde_json::from_value(json!({
        "callId":"1", "kind":"execute", "title":"fixture", "status":status,
        "content":[], "locations":[], "childThreadIds":[]
    }))
    .unwrap();
    Item {
        kind: ItemKind::ToolCall(call),
        ..item(1, "", false)
    }
}

#[test]
fn older_pages_merge_changes_in_both_orders_without_advancing_unrelated_items() {
    for lane in [Lane::Main, Lane::Child] {
        for reply_first in [true, false] {
            let (mut app, thread) = reading_earlier(lane);
            let page = || ThreadItemsResult {
                items: vec![tool("in_progress"), item(2, "甲", true)],
                has_more: false,
                seq: Some(1),
            };
            if reply_first {
                earlier_reply(&mut app, lane, page());
            }
            app.update_model(merged_text(&thread, 1));
            app.server_event(arco_proto::rpc::ServerEvent::Thread {
                thread_id: thread.clone(),
                seq: 3,
                event: ThreadEvent::ItemUpdated {
                    item: tool("completed"),
                },
            });
            app.server_event(arco_proto::rpc::ServerEvent::Thread {
                thread_id: thread,
                seq: 4,
                event: ThreadEvent::TextDelta {
                    item_id: "message-3".into(),
                    delta: "X".into(),
                },
            });
            let (seq, visible) = replayed(&app, lane);
            assert_eq!(seq, 4);
            assert!(
                visible.contains("TX"),
                "the visible stream must not wait for preparation"
            );
            if !reply_first {
                earlier_reply(&mut app, lane, page());
            }
            finish(&mut app);
            let timeline = match lane {
                Lane::Main => &app.timeline,
                Lane::Child => app.child_history_timeline(),
            };
            assert_eq!(
                timeline.tools["message-1"].call.status,
                arco_proto::ToolStatus::Completed
            );
            let mut expected = Timeline::default();
            for entry in [
                tool("completed"),
                item(2, "甲乙", true),
                item(3, "TX", true),
            ] {
                expected.set(entry);
            }
            assert_eq!(
                signature(timeline),
                signature(&expected),
                "{lane:?} reply_first={reply_first}"
            );
        }
    }
}

#[test]
fn resync_replaces_a_deferred_first_item_even_before_it_has_rows() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![]));
    finish(&mut app);
    app.event(
        1,
        ThreadEvent::ItemAdded {
            item: item(1, &"x".repeat(4096), false),
        },
    );
    assert!(app.timeline.has_pending_final() && app.timeline.oldest.is_none());
    app.server_event(arco_proto::rpc::ServerEvent::AppResync {});
    let mut page = open(&app, vec![item(2, "tail", false)]);
    page.has_more = true;
    page.seq = 3;
    app.begin_history_open(app.generation, page);
    finish(&mut app);
    assert!(!app.timeline.has_pending_final());
    assert_eq!(app.history_before, Some(2));
}

#[test]
fn disconnect_during_child_preparation_cannot_validate_the_previous_tail() {
    let (mut app, thread) = reading_earlier(Lane::Child);
    earlier_reply(
        &mut app,
        Lane::Child,
        ThreadItemsResult {
            items: vec![item(2, "old", false)],
            has_more: true,
            seq: Some(0),
        },
    );
    ready(&mut app, Lane::Child);
    app.update_model(crate::Update::Disconnected("offline".into()));
    finish(&mut app);
    assert!(!app.history.active(Lane::Child));
    assert!(app.child_history_timeline().provisional);
    app.product.connected = true;
    app.reload_child();
    let mut tail = open(&app, vec![item(4, "tail", false)]);
    tail.thread.id = thread;
    tail.has_more = true;
    tail.seq = 2;
    app.child_reply(
        app.child.epoch,
        crate::child::Read::Open,
        crate::backend::HistoryReply::Opened(Box::new(tail)),
    );
    finish(&mut app);
    assert_eq!(app.child_history_cursor(), (Some(4), true));
    assert!(app.child_history_timeline().ordinal("message-3").is_none());
}

#[test]
fn a_failed_next_page_keeps_previous_coverage_until_the_subscription_catches_up() {
    for lane in [Lane::Main, Lane::Child] {
        let (mut app, thread) = reading_earlier(lane);
        earlier_reply(
            &mut app,
            lane,
            ThreadItemsResult {
                items: vec![item(2, "甲", true)],
                has_more: true,
                seq: Some(3),
            },
        );
        finish(&mut app);
        match lane {
            Lane::Main => app.earlier(),
            Lane::Child => app.child_earlier(),
        }
        app.server_event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: thread.clone(),
            seq: 1,
            event: ThreadEvent::ItemUpdated {
                item: item(2, "", true),
            },
        });
        assert!(replayed(&app, lane).1.contains('甲'));
        app.server_event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: thread.clone(),
            seq: 2,
            event: ThreadEvent::TextDelta {
                item_id: "message-3".into(),
                delta: "X".into(),
            },
        });
        match lane {
            Lane::Main => app.update_model(crate::Update::ThreadFailed(
                app.generation,
                "busy".into(),
                "retry".into(),
            )),
            Lane::Child => app.reject_reply(app.product.next, "busy".into(), "retry".into()),
        }
        app.update_model(merged_text(&thread, 3));
        let (seq, visible) = replayed(&app, lane);
        assert_eq!(seq, 4);
        assert!(
            visible.contains("TX") && visible.contains("甲乙"),
            "{lane:?}: {visible}"
        );
        assert!(!visible.contains("甲甲"));
    }
}

#[test]
fn an_unversioned_page_keeps_live_replacements_and_only_appends_text_after_the_reply() {
    for lane in [Lane::Main, Lane::Child] {
        let (mut app, thread) = reading_earlier(lane);
        app.update_model(merged_text(&thread, 1));
        app.server_event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: thread.clone(),
            seq: 3,
            event: ThreadEvent::ItemUpdated {
                item: item(1, &"z".repeat(4096), false),
            },
        });
        earlier_reply(
            &mut app,
            lane,
            ThreadItemsResult {
                items: vec![item(1, "obsolete", true), item(2, "甲乙", true)],
                has_more: false,
                seq: None,
            },
        );
        app.server_event(arco_proto::rpc::ServerEvent::Thread {
            thread_id: thread,
            seq: 4,
            event: ThreadEvent::TextDelta {
                item_id: "message-2".into(),
                delta: "X".into(),
            },
        });
        finish(&mut app);
        let (seq, visible) = replayed(&app, lane);
        assert_eq!(seq, 4);
        assert!(visible.contains("甲乙X") && !visible.contains("甲乙甲乙"));
        assert!(!visible.contains("obsolete"));
        let timeline = match lane {
            Lane::Main => &app.timeline,
            Lane::Child => app.child_history_timeline(),
        };
        assert!(timeline.has_pending_final());
    }
}

#[test]
fn pending_requests_survive_tail_replacement_without_moving_either_lane_cursor() {
    for lane in [Lane::Main, Lane::Child] {
        for resolve_during_open in [false, true] {
            let mut app = fixture();
            let request = |id: &str, ordinal| -> Item {
                serde_json::from_value(json!({
                "id":id, "ordinal":ordinal, "type":"request", "requestId":id,
                "title":"Which?", "body":{"type":"questions", "questions":[{
                    "id":"q", "text":"Which?", "choices":[], "multiSelect":false, "allowFreeText":true
                }]}
            })).unwrap()
            };
            let old = request("old-request", 1u64);
            let recent = request("recent-request", 60);
            let mut page = open(&app, (11..61).map(|n| item(n, "Later", false)).collect());
            *page.items.last_mut().unwrap() = recent.clone();
            page.pending_requests = vec![old.clone(), recent];
            page.has_more = true;
            page.seq = 1;
            if lane == Lane::Main {
                app.set_item(item(0, "Replaced timeline", false));
                app.begin_history_open(1, page);
            } else {
                page.thread.id = "codex:pending-child".into();
                app.upsert(vec![page.thread.clone()]);
                app.open_child(page.thread.id.clone(), None);
                app.child_reply(
                    app.child.epoch,
                    crate::child::Read::Open,
                    serde_json::to_value(page).unwrap(),
                );
            }
            if resolve_during_open {
                let mut resolved = old;
                let ItemKind::Request(request) = &mut resolved.kind else {
                    unreachable!()
                };
                request.resolution = Some(arco_proto::RequestResolution::Cancelled);
                let event = ThreadEvent::ItemUpdated { item: resolved };
                if lane == Lane::Main {
                    app.event(2, event);
                } else {
                    app.child_event(2, event);
                }
            }
            finish(&mut app);
            let timeline = if lane == Lane::Main {
                &app.timeline
            } else {
                app.child_history_timeline()
            };
            assert_eq!(
                timeline.requests.len(),
                2 - usize::from(resolve_during_open),
                "{lane:?}, resolved={resolve_during_open}"
            );
            assert_eq!(
                timeline.requests.contains_key("old-request"),
                !resolve_during_open,
                "{lane:?}, resolved={resolve_during_open}"
            );
            if resolve_during_open {
                assert!(
                    timeline
                        .rows
                        .iter()
                        .any(|row| row.ordinal == 1 && matches!(&row.block, Block::Note(_)))
                );
            }
            assert!(timeline.requests["recent-request"].resolution.is_none());
            assert_eq!(timeline.item_count(), 51);
            if lane == Lane::Main {
                assert_eq!(app.history_before, Some(11));
                assert!(app.has_more);
            } else {
                assert_eq!(app.child_history_cursor(), (Some(11), true));
            }
        }
    }
}

#[test]
fn reopening_rechecks_requests_older_than_the_visible_page() {
    let mut app = fixture();
    let mut page = open(
        &app,
        vec![item(10, "Prefix", false), item(11, "Tail", false)],
    );
    page.has_more = true;
    page.pending_requests.push(
        serde_json::from_value(json!({
            "id":"old", "ordinal":1, "type":"request", "requestId":"old",
            "title":"Allow?", "body":{"type":"permission", "options":[]}
        }))
        .unwrap(),
    );
    app.begin_history_open(1, page.clone());
    finish(&mut app);
    page.items.remove(0);
    page.items.push(item(12, "New", false));
    for pending in [true, false] {
        app.reopen();
        page.seq += 1;
        if !pending {
            page.pending_requests.clear();
        }
        app.begin_history_open(app.generation, page.clone());
        finish(&mut app);
        assert_eq!(app.timeline.requests.contains_key("old"), pending);
        assert_eq!(app.history_before, Some(if pending { 10 } else { 11 }));
        assert_eq!(app.timeline.ordinal("message-10").is_some(), pending);
    }
}

#[test]
fn a_newer_page_can_resolve_a_request_carried_by_the_open_snapshot() {
    let mut app = fixture();
    let mut old: Item = serde_json::from_value(json!({
        "id":"old", "ordinal":1, "type":"request", "requestId":"permission-1",
        "title":"Allow?", "body":{"type":"permission", "options":[]}
    }))
    .unwrap();
    let mut page = open(&app, vec![item(2, "Tail", false)]);
    page.pending_requests.push(old.clone());
    page.has_more = true;
    app.begin_history_open(1, page);
    finish(&mut app);
    app.earlier();
    let ItemKind::Request(request) = &mut old.kind else {
        unreachable!()
    };
    request.resolution = Some(arco_proto::RequestResolution::Cancelled);
    app.begin_history_earlier(
        1,
        ThreadItemsResult {
            seq: Some(1),
            items: vec![old.clone()],
            has_more: false,
        },
    );
    finish(&mut app);
    assert!(app.timeline.requests.is_empty());
    assert!(matches!(app.timeline.rows[0].block, Block::Note(_)));
    app.event(1, ThreadEvent::ItemUpdated { item: old });
    assert_eq!(app.seq, 1);
    assert!(app.timeline.requests.is_empty());
}

#[test]
fn earlier_reply_cannot_revive_a_request_resolved_during_the_read() {
    let mut app = fixture();
    let pending: Item = serde_json::from_value(json!({
        "id":"old", "ordinal":1, "type":"request", "requestId":"old",
        "title":"Allow?", "body":{"type":"permission", "options":[]}
    }))
    .unwrap();
    let mut page = open(&app, vec![item(2, "Tail", false)]);
    page.pending_requests.push(pending.clone());
    page.has_more = true;
    app.begin_history_open(1, page);
    finish(&mut app);
    app.earlier();
    assert!(app.loading && app.timeline.requests.contains_key("old"));
    let mut resolved = pending.clone();
    let ItemKind::Request(request) = &mut resolved.kind else {
        unreachable!()
    };
    request.resolution = Some(arco_proto::RequestResolution::Cancelled);
    app.event(1, ThreadEvent::ItemUpdated { item: resolved });
    assert!(app.timeline.requests.is_empty());
    app.begin_history_earlier(
        1,
        ThreadItemsResult {
            seq: None,
            items: vec![pending],
            has_more: false,
        },
    );
    finish(&mut app);
    assert!(app.timeline.requests.is_empty());
    assert!(matches!(app.timeline.rows[0].block, Block::Note(_)));
    assert_eq!(
        (app.history_before, app.has_more, app.seq),
        (Some(1), false, 1)
    );
}

#[test]
fn a_covered_edit_outside_the_reopened_page_invalidates_only_the_stale_prefix() {
    for (edited, seq, keep) in [(1, 1, false), (2, 1, true), (1, 2, true)] {
        let mut app = fixture();
        let mut page = open(&app, vec![item(1, "Old", false), item(2, "Tail", false)]);
        app.begin_history_open(1, page.clone());
        finish(&mut app);
        app.reopen();
        app.event(
            seq,
            ThreadEvent::ItemUpdated {
                item: item(edited, "Changed", false),
            },
        );
        page.items.remove(0);
        page.has_more = true;
        page.seq = 1;
        if edited == 2 {
            page.items[0] = item(2, "Changed", false);
        }
        app.begin_history_open(app.generation, page);
        finish(&mut app);
        assert_eq!(app.timeline.ordinal("message-1").is_some(), keep);
        assert_eq!(app.has_more, !keep);
        if !keep {
            assert_eq!(app.history_before, Some(2));
            app.begin_history_earlier(
                app.generation,
                ThreadItemsResult {
                    seq: None,
                    items: vec![item(1, "Changed", false)],
                    has_more: false,
                },
            );
            finish(&mut app);
        }
        assert!(
            signature(&app.timeline)
                .iter()
                .any(|row| row.2.contains("Changed"))
        );
    }
}

#[test]
fn interrupted_pages_keep_the_last_complete_cursor_for_retry() {
    for replacing in [false, true] {
        let mut app = fixture();
        let items = |from, to| (from..=to).map(|n| item(n, "Body", false)).collect();
        let mut page = open(&app, items(4, 6));
        page.has_more = true;
        app.begin_history_open(1, page);
        finish(&mut app);
        let earlier = || ThreadItemsResult {
            seq: None,
            items: items(1, 3),
            has_more: false,
        };
        if replacing {
            app.reopen();
            app.begin_history_open(app.generation, open(&app, items(1, 6)));
        } else {
            app.begin_history_earlier(1, earlier());
        }
        prepare_first_row(&mut app, Lane::Main);
        app.reopen();
        let mut tail = open(&app, items(5, 7));
        tail.has_more = true;
        tail.seq = 8;
        app.begin_history_open(app.generation, tail);
        finish(&mut app);
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.earlier();
        assert!(matches!(
            commands.try_recv(),
            Ok(crate::Command::Earlier(_, _, 4, 8))
        ));
        app.begin_history_earlier(app.generation, earlier());
        finish(&mut app);
        assert_eq!(app.timeline.item_count(), 7);
        assert_eq!((app.history_before, app.has_more), (Some(1), false));
    }
}

#[test]
fn failed_open_preparation_reports_over_existing_rows_or_shows_retry() {
    for loaded in [false, true] {
        let mut app = fixture();
        if loaded {
            app.timeline.set(item(1, "Previous", false));
        }
        app.begin_history_open(1, open(&app, vec![item(2, "New", false)]));
        app.event(1, ThreadEvent::Queue { messages: vec![] });
        let batch = app.history.lanes[0].as_mut().unwrap();
        drop(batch.waiting.take().unwrap());
        app.poll_history(Waker::new(|| {}));

        assert!(!app.opening && !app.snapshot_ready && !app.history.active(Lane::Main));
        assert!(app.pending.is_empty());
        assert_eq!(app.pending.bytes, 0);
        assert!(app.status.contains("History worker stopped"));
        assert_eq!(app.timeline.item_count(), usize::from(loaded));
        assert_eq!(app.open_error.as_ref(), (!loaded).then_some(&app.status));
    }
}

#[test]
fn failed_earlier_preparation_resyncs_instead_of_leaving_live_events_buffered() {
    for live_event in [false, true] {
        let mut app = fixture();
        app.begin_history_earlier(
            1,
            ThreadItemsResult {
                seq: None,
                items: vec![item(1, "Older", false)],
                has_more: false,
            },
        );
        if live_event {
            app.event(
                1,
                ThreadEvent::TextDelta {
                    item_id: "message-1".into(),
                    delta: "new".into(),
                },
            );
        }
        let batch = app.history.lanes[0].as_mut().unwrap();
        let sender = batch.waiting.take().unwrap().result;
        assert!(
            sender
                .send(Err("Controlled preparation failure".into()))
                .is_ok()
        );
        app.poll_history(Waker::new(|| {}));
        assert!(app.generation > 1);
        assert!(app.opening);
        assert!(!app.loading);
        assert!(app.pending.is_empty());
        assert!(app.status.contains("Controlled preparation failure"));
        assert_eq!(app.history.failed.as_ref(), Some(&app.status));
        assert_eq!(app.history_before, None);
    }
}

#[test]
fn partial_open_cannot_be_replaced_by_an_older_page_request() {
    for lane in [Lane::Main, Lane::Child] {
        let mut app = fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let items = (0..20)
            .map(|n| item(n, "Complete current page", false))
            .collect();
        if lane == Lane::Main {
            let mut page = open(&app, items);
            page.has_more = true;
            app.begin_history_open(1, page);
        } else {
            let mut child = app.product.thread.clone().unwrap();
            child.id = "codex:partial-child".into();
            app.upsert(vec![child.clone()]);
            app.open_child(child.id.clone(), None);
            let epoch = app.child.epoch;
            let page = ThreadOpenResult {
                thread: child,
                items,
                has_more: true,
                seq: 0,
                options: vec![],
                commands: vec![],
                usage: Default::default(),
                queue: vec![],
                pending_requests: vec![],
            };
            app.child_reply(
                epoch,
                crate::child::Read::Open,
                serde_json::to_value(page).unwrap(),
            );
        }
        while commands.try_recv().is_ok() {}
        let count = prepare_first_row(&mut app, lane);
        assert_eq!(count, 1);
        if lane == Lane::Main {
            app.earlier();
        } else {
            app.child_earlier();
        }
        assert!(
            commands.try_recv().is_err(),
            "partial {lane:?} opening must not fetch an earlier page"
        );
        assert_eq!(
            app.history.lanes[lane.index()].as_ref().unwrap().kind,
            Kind::Open
        );
        finish(&mut app);
        let count = if lane == Lane::Main {
            app.timeline.rows.len()
        } else {
            app.child_history_timeline().rows.len()
        };
        assert_eq!(count, 20);
    }
}

fn prepare_first_row(app: &mut crate::Conversation, lane: Lane) -> usize {
    ready(app, lane);
    app.history.next_lane = lane.index();
    let start = Instant::now();
    let mut reads = 0;
    app.poll_history_with_clock(Waker::new(|| {}), || {
        reads += 1;
        start + Duration::from_millis(if reads > 1 { 5 } else { 0 })
    });
    if lane == Lane::Main {
        app.timeline.rows.len()
    } else {
        app.child_history_timeline().rows.len()
    }
}

#[test]
fn history_worker_limit_changes_at_six_available_cpus() {
    assert_eq!(pool().workers, worker_count(available_cpus()));
    for cores in [1, 2, 4, 5] {
        assert_eq!(worker_count(cores), 2);
    }
    for cores in [6, 8, 64] {
        assert_eq!(worker_count(cores), 3);
    }
}

#[test]
fn identical_settled_replies_keep_independent_rows_and_never_replace_streams() {
    let body = "```rust\nfn answer() -> i32 { 42 }\n```";
    let input = vec![
        item(1, body, false),
        item(2, body, true),
        item(3, body, false),
        item(4, &body.replace("42", "43"), false),
    ];
    let cancelled = AtomicBool::new(false);
    let page = prepare_items(input.clone(), &cancelled).unwrap();
    let mut timeline = Timeline::default();
    for entry in page {
        timeline.set_history(entry.item, entry.prepared);
    }
    assert!(!timeline.has_stream("message-1"));
    assert!(timeline.has_stream("message-2"));
    assert!(!timeline.has_stream("message-3"));
    for (ordinal, expected) in [(1, "42"), (3, "42"), (4, "43")] {
        assert!(timeline.rows.iter().any(|row| row.ordinal == ordinal
            && matches!(row.block.content(), Block::Highlighted(runs)
                if runs.iter().any(|run| run.text.contains(expected)))));
    }
    cancelled.store(true, Ordering::Release);
    assert!(prepare_items(input, &cancelled).is_none());
}

/// Opens a page that ends with event `seq` in either lane, with `events` that came before it.
fn open_after(lane: Lane, seq: u64, events: Vec<(u64, ThreadEvent)>) -> Conversation {
    let mut app = fixture();
    let mut page = open(&app, vec![item(1, "Snapshot", false)]);
    page.seq = seq;
    if lane == Lane::Main {
        app.opening = true;
        for (seq, event) in events {
            app.event(seq, event);
        }
        app.begin_history_open(1, page);
    } else {
        page.thread.id = "codex:replay-child".into();
        app.upsert(vec![page.thread.clone()]);
        app.open_child(page.thread.id.clone(), None);
        for (seq, event) in events {
            app.child_event(seq, event);
        }
        let page = serde_json::to_value(page).unwrap();
        app.child_reply(app.child.epoch, crate::child::Read::Open, page);
    }
    ready(&mut app, lane);
    app
}

/// Applies one step at a time to the end. Gives the size of each job that the replay asked for.
fn replay_jobs(app: &mut Conversation, lane: Lane) -> Vec<usize> {
    let mut now = Instant::now();
    let mut jobs = Vec::new();
    for _ in 0..1000 {
        let Some(batch) = &app.history.lanes[lane.index()] else {
            return jobs;
        };
        if let Some(job) = &batch.waiting {
            jobs.push(job.items.len());
            ready(app, lane);
        }
        app.poll_history_with_clock(Waker::new(|| {}), || {
            now += Duration::from_millis(20);
            now
        });
    }
    panic!("the replay does not end: {jobs:?}");
}

fn replayed(app: &Conversation, lane: Lane) -> (u64, String) {
    let (seq, timeline) = match lane {
        Lane::Main => (app.seq, &app.timeline),
        Lane::Child => (app.child_history_seq(), app.child_history_timeline()),
    };
    let rows = signature(timeline).into_iter().map(|row| row.2);
    (seq, rows.collect::<Vec<_>>().join("\n"))
}

#[test]
fn opening_runs_charge_each_escaped_event_and_release_only_the_covered_prefix() {
    let id = "id\"\\\n";
    let parts = ["中\n", "", "\u{0}\"", "🙂\\"];
    let run = crate::backend::Deltas {
        thread: "t".into(),
        item: id.into(),
        first: 1,
        text: parts.concat(),
        ends: vec![4, 4, 6, 11],
    };
    let charges = parts.map(|delta| {
        serde_json::to_vec(&ThreadEvent::TextDelta {
            item_id: id.into(),
            delta: delta.into(),
        })
        .unwrap()
        .len()
    });
    let bytes: usize = charges.iter().sum();
    for (extra_events, extra_bytes) in [(0, 0), (1, 0), (0, 1)] {
        // The rest of the main budget is still in replay.
        let mut pending = PendingEvents {
            count: PENDING_EVENTS - parts.len() + extra_events,
            bytes: PENDING_BYTES - bytes + extra_bytes,
            ..Default::default()
        };
        pending.deltas(run.clone(), 0);
        if extra_events + extra_bytes != 0 {
            assert!(pending.resync && pending.is_empty());
            continue;
        }
        assert_eq!(
            (pending.count, pending.bytes),
            (PENDING_EVENTS, PENDING_BYTES)
        );
        assert_eq!(pending.events.len(), 1);
        pending.cover(Lane::Main, 2, None, &mut Timeline::default());
        assert_eq!(pending.count, PENDING_EVENTS - 2);
        assert_eq!(pending.bytes, PENDING_BYTES - charges[0] - charges[1]);
        assert_eq!(pending.events[0].ends, [2, 7]);
    }
}

#[test]
fn opening_runs_replay_once_per_delivery_and_stop_at_a_gap_in_either_lane() {
    for lane in [Lane::Main, Lane::Child] {
        let mut app = fixture();
        let mut page = open(&app, vec![item(2, "T", true)]);
        page.seq = 2;
        if lane == Lane::Main {
            app.opening = true;
        } else {
            page.thread.id = "codex:replay-child".into();
            app.open_child(page.thread.id.clone(), None);
        }
        let thread = page.thread.id.clone();
        app.update_model(crate::Update::Deltas(crate::backend::Deltas {
            thread: thread.clone(),
            item: "message-2".into(),
            first: 1,
            text: "甲".repeat(64),
            ends: (1..=64).map(|n| n * 3).collect(),
        }));
        let (generation, epoch) = (app.generation, app.child.epoch);
        let reply = |app: &mut Conversation, page| match lane {
            Lane::Main => app.begin_history_open(generation, page),
            Lane::Child => app.child_reply(
                epoch,
                crate::child::Read::Open,
                crate::backend::HistoryReply::Opened(Box::new(page)),
            ),
        };
        reply(&mut app, page.clone());
        app.update_model(merged_text(&thread, 64));
        app.update_model(merged_text(&thread, 67));
        ready(&mut app, lane);
        let mut now = Instant::now();
        for expected in [2, 64, 65] {
            app.poll_history_with_clock(Waker::new(|| {}), || {
                now += Duration::from_millis(20);
                now
            });
            assert_eq!(replayed(&app, lane).0, expected, "{lane:?}");
        }
        let timeline = match lane {
            Lane::Main => &app.timeline,
            Lane::Child => app.child_history_timeline(),
        };
        assert_eq!(timeline.last_text(), format!("T{}乙", "甲".repeat(62)));
        match lane {
            Lane::Main => assert_eq!(app.pending.count, 2),
            Lane::Child => assert_eq!(app.take_child_history_events().count, 0),
        }
        finish(&mut app);
        match lane {
            Lane::Main => assert!(app.generation > generation && app.timeline.provisional),
            Lane::Child => {
                assert!(app.child.epoch > epoch && app.child_history_timeline().provisional)
            }
        }
        reply(&mut app, page);
        assert!(!app.history.active(lane));
        assert_eq!((app.pending.count, app.pending.bytes), (0, 0));
    }
}

#[test]
fn a_new_draft_releases_events_from_the_interrupted_open() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![]));
    app.event(
        1,
        ThreadEvent::ItemAdded {
            item: item(1, "Old", false),
        },
    );
    app.update_model(merged_text(&app.selected, 2));
    assert_eq!(app.pending.count, 3);
    app.new_thread(None);
    assert!(app.pending.is_empty());
    assert_eq!(app.pending.bytes, 0);
}

#[test]
fn covered_events_leave_room_for_live_updates_during_preparation() {
    let last = PENDING_EVENTS as u64;
    let event = || ThreadEvent::TextDelta {
        item_id: "message-1".into(),
        delta: "covered".into(),
    };
    let events = (1..=last).map(|seq| (seq, event())).collect();
    let mut app = open_after(Lane::Main, last, events);
    assert!(app.pending.events.capacity() >= PENDING_EVENTS);
    app.event(last, event());
    assert_eq!(app.pending.bytes, 0);
    app.event(
        last + 1,
        ThreadEvent::ItemAdded {
            item: item(2, "Live", false),
        },
    );
    assert_eq!(replay_jobs(&mut app, Lane::Main), [1]);
    assert_eq!((app.generation, app.seq), (1, last + 1));
    assert_eq!(app.pending.bytes, 0);
}

#[test]
fn updates_that_the_snapshot_covers_are_never_prepared() {
    let update = |seq: u64, ordinal, text: &str| {
        let item = item(ordinal, &[text, &seq.to_string()].concat(), false);
        (seq, ThreadEvent::ItemUpdated { item })
    };
    for lane in [Lane::Main, Lane::Child] {
        for live in [0, 40] {
            let covered = (1..=128).map(|seq| update(seq, 1, "Covered "));
            let newer = (129..129 + live).map(|seq| update(seq, 2, "Live "));
            let mut app = open_after(lane, 128, covered.chain(newer).collect());
            let jobs = replay_jobs(&mut app, lane);
            let expected: &[usize] = if live == 0 { &[] } else { &[32, 8] };
            assert_eq!(jobs, expected, "{lane:?}");
            let (seq, rows) = replayed(&app, lane);
            assert_eq!(seq, 128 + live, "{lane:?}");
            assert!(rows.contains("Snapshot") && !rows.contains("Covered"));
            assert_eq!(rows.contains("Live 168"), live != 0, "{lane:?}: {rows}");
            assert_eq!(app.pending.bytes, 0);
            assert!(app.pending.is_empty());
        }
    }
}

#[test]
fn items_and_text_replay_in_their_order_across_jobs() {
    let text = |delta: &str| ThreadEvent::TextDelta {
        item_id: "message-2".into(),
        delta: delta.into(),
    };
    for lane in [Lane::Main, Lane::Child] {
        let added = ThreadEvent::ItemAdded {
            item: item(2, "one", true),
        };
        let updated = ThreadEvent::ItemUpdated {
            item: item(2, "one two three", true),
        };
        let events = vec![
            (1, added),
            (2, text(" two")),
            (3, updated),
            (4, text(" four")),
        ];
        let mut app = open_after(lane, 0, events);
        assert_eq!(replay_jobs(&mut app, lane), [1, 1], "{lane:?}");
        let (seq, rows) = replayed(&app, lane);
        assert_eq!(seq, 4);
        assert!(rows.contains("one two three four"), "{lane:?}: {rows}");
    }
}

#[test]
fn a_gap_after_the_snapshot_reads_again_before_anything_is_prepared() {
    for lane in [Lane::Main, Lane::Child] {
        let events = [2, 5, 6].map(|seq| {
            let item = item(2, "Behind the gap", false);
            (seq, ThreadEvent::ItemUpdated { item })
        });
        let mut app = open_after(lane, 3, events.into());
        let before = (app.generation, app.child.epoch);
        assert!(replay_jobs(&mut app, lane).is_empty(), "{lane:?}");
        match lane {
            Lane::Main => {
                assert!(app.generation > before.0 && app.opening);
                assert!(app.timeline.provisional);
            }
            Lane::Child => assert!(app.child.epoch > before.1),
        }
        assert!(!replayed(&app, lane).1.contains("Behind the gap"));
        assert_eq!(app.pending.bytes, 0);
    }
}
