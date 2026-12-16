use super::*;

#[test]
fn failed_earlier_preparation_resyncs_instead_of_leaving_live_events_buffered() {
    for live_event in [false, true] {
        let mut app = fixture();
        app.begin_history_earlier(
            1,
            ThreadItemsResult {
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
