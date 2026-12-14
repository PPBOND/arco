use super::*;
use crate::{document::Block, timeline::Timeline};
use arco_proto::{ItemKind, ThreadSummary};

fn item(ordinal: u64, text: &str, streaming: bool) -> Item {
    Item {
        id: format!("message-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming,
        },
    }
}
fn fixture() -> Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.timeline = Timeline::default();
    app.product.connected = true;
    app.generation = 1;
    app
}
fn open(app: &Conversation, items: Vec<Item>) -> ThreadOpenResult {
    ThreadOpenResult {
        thread: app.product.thread.clone().unwrap(),
        items,
        has_more: false,
        seq: 0,
        options: app.product.options.clone(),
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
    }
}
fn ready(app: &mut Conversation, lane: Lane) {
    let batch = app.history.lanes[lane.index()].as_mut().unwrap();
    if let Some(job) = batch.waiting.take() {
        batch.ready = Some(
            job.items
                .into_iter()
                .map(|item| {
                    let prepared = timeline::prepare_history(&item);
                    PreparedItem { item, prepared }
                })
                .collect(),
        );
    }
}
fn finish(app: &mut Conversation) {
    let mut now = Instant::now() + Duration::from_secs(1);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if !app.history.lanes.iter().any(Option::is_some) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "history application did not complete"
        );
        for lane in [Lane::Main, Lane::Child] {
            if app.history.lanes[lane.index()]
                .as_ref()
                .is_some_and(|batch| batch.waiting.is_some())
            {
                ready(app, lane);
            }
        }
        now += Duration::from_millis(20);
        app.poll_history_with_clock(Waker::new(|| {}), || now);
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn signature(timeline: &Timeline) -> Vec<(u64, usize, String)> {
    let runs = |runs: &[crate::document::Run]| {
        runs.iter()
            .map(|run| {
                format!(
                    "{}:{:?}:{}:{}:{}:{}:{}:{:?}:{}",
                    run.text,
                    run.link,
                    run.bold,
                    run.italic,
                    run.code,
                    run.math,
                    run.strike,
                    run.role,
                    run.heading
                )
            })
            .collect::<Vec<_>>()
            .join("|")
    };
    timeline
        .rows
        .iter()
        .map(|row| {
            let block = match row.block.content() {
                Block::Paragraph(text, size) => format!("paragraph:{size}:{}", runs(text)),
                Block::Highlighted(text) => format!("highlight:{}", runs(text)),
                Block::CodeHeader(language, text) => format!("code:{language}:{text}"),
                Block::Table(cells, head) => format!(
                    "table:{head}:{}",
                    cells
                        .iter()
                        .map(|cell| runs(cell))
                        .collect::<Vec<_>>()
                        .join("/")
                ),
                Block::Formula(text) => format!("math:{text}"),
                Block::InlineImage { path, alt } => format!("image:{path}:{alt}"),
                Block::Live(text) => format!("live:{text}"),
                Block::User(text) => format!("user:{text}"),
                Block::Answered(rows) => format!("answered:{rows:?}"),
                Block::Note(text) => format!("note:{text}"),
                Block::Notice(level, text) => format!("notice:{level:?}:{text}"),
                Block::Thought(text) => format!("thought:{text}"),
                Block::Tool(text) => format!("tool:{text}"),
                Block::Request(text) => format!("request:{text}"),
                Block::CodeFold(hidden) => format!("code-fold:{hidden}"),
                Block::CodeEnd => "code-end".into(),
                Block::Rule => "rule".into(),
                Block::TurnEnd => "turn-end".into(),
                Block::Image(_) => "embedded-image".into(),
                Block::Markup { .. } => unreachable!("content unwraps Markdown layout"),
            };
            let markup = row
                .block
                .markup()
                .map(|layout| (&layout.path, &layout.markers));
            (row.ordinal, row.part, format!("{markup:?}:{block}"))
        })
        .collect()
}

#[test]
fn prepared_history_preserves_markdown_and_live_stream_continuation() {
    fn is_send<T: Send>() {}
    is_send::<timeline::Prepared>();
    let source = "# Answer\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n```rust\nlet number = 1;\nlet other = 2;\n```\n\n**Final** $x^2$\n";
    for streaming in [false, true] {
        for split in [0, 24, 57, source.len()] {
            let original = item(10, &source[..split], streaming);
            let prepared = timeline::prepare_history(&original);
            let mut expected = Timeline::default();
            expected.set(original.clone());
            let mut actual = Timeline::default();
            actual.set_history(original, prepared);
            assert_eq!(
                signature(&actual),
                signature(&expected),
                "initial {streaming}/{split}"
            );
            if streaming {
                for delta in source[split..].split_inclusive('\n') {
                    expected.delta("message-10", delta);
                    actual.delta("message-10", delta);
                    assert_eq!(
                        signature(&actual),
                        signature(&expected),
                        "continuation {split}"
                    );
                }
            }
        }
    }
}

#[test]
fn obsolete_preparation_cannot_install_into_a_new_main_generation() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![item(1, "Obsolete A", false)]));
    let cancelled = app.history.lanes[0].as_ref().unwrap().cancelled.clone();
    let old_result = app.history.lanes[0].as_ref().unwrap().result.clone();
    let mut next: ThreadSummary = app.product.thread.clone().unwrap();
    next.id = "codex:next".into();
    app.upsert(vec![next.clone()]);
    app.open(next.id.clone());
    assert!(cancelled.load(Ordering::Acquire));
    let old = item(1, "Obsolete A", false);
    *old_result.lock().unwrap() = Some(Ok(VecDeque::from([PreparedItem {
        prepared: timeline::prepare_history(&old),
        item: old,
    }])));
    app.begin_history_open(
        app.generation,
        open(&app, vec![item(2, "Current B", false)]),
    );
    ready(&mut app, Lane::Main);
    finish(&mut app);
    assert_eq!(app.selected, next.id);
    let rows = signature(&app.timeline);
    assert!(rows.iter().any(|row| row.2.contains("Current B")));
    assert!(!rows.iter().any(|row| row.2.contains("Obsolete A")));
    assert!(!app.opening);
}

#[test]
fn events_wait_for_the_snapshot_then_replay_once_in_sequence() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![item(3, "Initial", true)]));
    app.event(
        1,
        ThreadEvent::TextDelta {
            item_id: "message-3".into(),
            delta: " plus".into(),
        },
    );
    app.event(
        2,
        ThreadEvent::TextDelta {
            item_id: "message-3".into(),
            delta: " final".into(),
        },
    );
    assert!(app.opening);
    assert!(app.timeline.rows.is_empty());
    ready(&mut app, Lane::Main);
    finish(&mut app);
    assert_eq!(app.seq, 2);
    assert!(app.pending.is_empty());
    assert!(!app.opening);
    assert!(
        signature(&app.timeline)
            .iter()
            .any(|row| row.2.contains("Initial plus final"))
    );
}

#[test]
fn earlier_preparation_cannot_overwrite_a_newer_live_replacement() {
    let mut app = fixture();
    app.seq = 4;
    app.timeline.set(item(10, "Before", false));
    app.begin_history_earlier(
        1,
        ThreadItemsResult {
            items: vec![item(1, "Older", false), item(10, "Snapshot old", false)],
            has_more: true,
        },
    );
    app.event(
        5,
        ThreadEvent::ItemUpdated {
            item: item(10, "Live newest", false),
        },
    );
    assert!(app.loading);
    ready(&mut app, Lane::Main);
    finish(&mut app);
    let rows = signature(&app.timeline);
    assert!(rows.iter().any(|row| row.2.contains("Older")));
    assert!(rows.iter().any(|row| row.2.contains("Live newest")));
    assert!(!rows.iter().any(|row| row.2.contains("Snapshot old")));
    assert_eq!(app.seq, 5);
    assert!(!app.loading);
}

#[test]
fn applying_one_expensive_item_yields_before_the_remaining_page() {
    let mut app = fixture();
    app.begin_history_open(
        1,
        open(
            &app,
            (0..30)
                .map(|n| item(n, "Retain every row", false))
                .collect(),
        ),
    );
    ready(&mut app, Lane::Main);
    let start = Instant::now();
    let mut reads = 0;
    app.poll_history_with_clock(Waker::new(|| {}), || {
        reads += 1;
        start + Duration::from_millis(if reads > 1 { 5 } else { 0 })
    });
    assert_eq!(app.timeline.rows.len(), 1);
    assert!(app.opening);
    finish(&mut app);
    assert_eq!(app.timeline.rows.len(), 30);
    assert!(!app.opening);
}

#[test]
fn main_and_child_batches_keep_independent_epochs_and_event_order() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![item(1, "Main body", false)]));
    let mut child = app.product.thread.clone().unwrap();
    child.id = "codex:child-history".into();
    app.upsert(vec![child.clone()]);
    app.open_child(child.id.clone(), None);
    let epoch = app.child.epoch;
    let child_page = ThreadOpenResult {
        thread: child,
        items: vec![item(2, "Child", true)],
        has_more: false,
        seq: 0,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
    };
    app.child_reply(
        epoch,
        crate::child::Read::Open,
        serde_json::to_value(child_page).unwrap(),
    );
    app.child_event(
        1,
        ThreadEvent::TextDelta {
            item_id: "message-2".into(),
            delta: " later".into(),
        },
    );
    ready(&mut app, Lane::Main);
    ready(&mut app, Lane::Child);
    finish(&mut app);
    assert!(
        signature(&app.timeline)
            .iter()
            .any(|row| row.2.contains("Main body"))
    );
    assert!(
        !signature(&app.timeline)
            .iter()
            .any(|row| row.2.contains("Child"))
    );
    assert!(
        signature(app.child_history_timeline())
            .iter()
            .any(|row| row.2.contains("Child later"))
    );
    app.start_child_history(epoch, Kind::Earlier, vec![item(0, "Obsolete child", false)]);
    let cancelled = app.history.lanes[1].as_ref().unwrap().cancelled.clone();
    app.close_child();
    assert!(cancelled.load(Ordering::Acquire));
    assert!(!app.history.active(Lane::Child));
}

#[test]
fn event_overflow_requests_a_fresh_snapshot_without_unbounded_growth() {
    let mut app = fixture();
    app.opening = true;
    let generation = app.generation;
    for seq in 1..=600 {
        app.event(
            seq,
            ThreadEvent::TextDelta {
                item_id: "message-1".into(),
                delta: "output".into(),
            },
        );
    }
    assert!(app.history.main_resync);
    assert!(app.pending.len() <= PENDING_EVENTS);
    app.poll_history(Waker::new(|| {}));
    assert!(app.generation > generation);
    assert!(app.opening);
    assert!(app.pending.is_empty());
    assert!(!app.history.main_resync);
}

#[test]
fn child_snapshot_already_contains_older_buffered_summary_and_delta() {
    let mut app = fixture();
    let mut child = app.product.thread.clone().unwrap();
    child.id = "codex:snapshot-child".into();
    app.upsert(vec![child.clone()]);
    app.open_child(child.id.clone(), None);
    let epoch = app.child.epoch;
    app.child_event(
        1,
        ThreadEvent::Summary {
            thread: child.clone(),
        },
    );
    app.child_event(
        2,
        ThreadEvent::TextDelta {
            item_id: "message-2".into(),
            delta: " duplicate".into(),
        },
    );
    let page = ThreadOpenResult {
        thread: child,
        items: vec![item(2, "Snapshot", true)],
        has_more: false,
        seq: 2,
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
    ready(&mut app, Lane::Child);
    finish(&mut app);
    assert_eq!(app.child.epoch, epoch);
    app.child_event(
        3,
        ThreadEvent::TextDelta {
            item_id: "message-2".into(),
            delta: " current".into(),
        },
    );
    let rows = signature(app.child_history_timeline());
    assert!(rows.iter().any(|row| row.2.contains("Snapshot current")));
    assert!(!rows.iter().any(|row| row.2.contains("duplicate")));
    assert_eq!(app.child.epoch, epoch);
}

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
        batch.waiting = None;
        *batch.result.lock().unwrap() = Some(Err("Controlled preparation failure".into()));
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
        ready(&mut app, lane);
        app.history.next_lane = lane.index();
        let start = Instant::now();
        let mut reads = 0;
        app.poll_history_with_clock(Waker::new(|| {}), || {
            reads += 1;
            start + Duration::from_millis(if reads > 1 { 5 } else { 0 })
        });
        let count = if lane == Lane::Main {
            app.timeline.rows.len()
        } else {
            app.child_history_timeline().rows.len()
        };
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

#[test]
#[ignore = "Windows release comparison of the shared pool with 0.5.47 page splitting"]
fn history_preparation_comparison() {
    fn previous(mut items: Vec<Item>, cores: usize) -> (usize, VecDeque<PreparedItem>) {
        fn prepare_items(
            items: Vec<Item>,
            cancelled: &AtomicBool,
        ) -> Option<VecDeque<PreparedItem>> {
            let mut prepared = VecDeque::with_capacity(items.len());
            for item in items {
                if cancelled.load(Ordering::Acquire) {
                    return None;
                }
                let rows = timeline::prepare_history(&item);
                prepared.push_back(PreparedItem {
                    item,
                    prepared: rows,
                });
            }
            Some(prepared)
        }
        let helpers = cores.saturating_sub(1).min(4).min(items.len() / 4).max(1);
        let chunk = items.len().div_ceil(helpers);
        let cancelled = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let mut workers = Vec::new();
            while items.len() > chunk {
                let tail = items.split_off(items.len() - chunk);
                let flag = &cancelled;
                workers.push(scope.spawn(move || prepare_items(tail, flag).unwrap()));
            }
            let spawned = workers.len();
            let mut result = prepare_items(items, &cancelled).unwrap();
            for worker in workers.into_iter().rev() {
                result.append(&mut worker.join().unwrap());
            }
            (spawned, result)
        })
    }
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let shared = pool();
    if let Ok(requested) = std::env::var("ARCO_EXPECT_WORKERS") {
        assert_eq!(shared.workers, requested.parse::<usize>().unwrap());
    }
    let (send, receive) = std::sync::mpsc::channel::<Vec<Item>>();
    let (done, results) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        for page in receive {
            if done.send(previous(page, cores)).is_err() {
                break;
            }
        }
    });
    for (count, body, distinct) in [
        (50, "A short ordinary message", false),
        (
            200,
            "```rust\nfn read(key: &str) -> Option<usize> { key.parse().ok() }\n```",
            false,
        ),
        (
            200,
            "```rust\nfn read(key: &str) -> Option<usize> { key.parse().ok() }\n```",
            true,
        ),
    ] {
        let mut samples = [Vec::new(), Vec::new()];
        let mut spawned = 0;
        for round in 0..22 {
            for variant in [round % 2, 1 - round % 2] {
                let items = (1..=count)
                    .map(|n| {
                        if distinct {
                            item(n, &body.replace("read", &format!("read_{n}")), false)
                        } else {
                            item(n, body, false)
                        }
                    })
                    .collect();
                let started = Instant::now();
                let prepared = if variant == 0 {
                    send.send(items).unwrap();
                    let (threads, prepared) =
                        results.recv_timeout(Duration::from_secs(10)).unwrap();
                    if round >= 2 {
                        spawned += threads;
                    }
                    prepared
                } else {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let result: ResultSlot = Default::default();
                    let job = Job {
                        items,
                        cancelled: Arc::new(AtomicBool::new(false)),
                        result: result.clone(),
                        waker: Some(Waker::new(move || {
                            let _ = tx.send(());
                        })),
                    };
                    assert!(shared.submit(job).is_ok());
                    rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    result.lock().unwrap().take().unwrap().unwrap()
                };
                if round >= 2 {
                    samples[variant].push(started.elapsed().as_micros());
                }
                assert!(prepared.iter().map(|p| p.item.ordinal).eq(1..=count));
            }
        }
        println!(
            "HISTORY {}",
            serde_json::json!({"items":count,"distinct_code":distinct,"reported":cores,"available":available_cpus(),
            "workers":shared.workers,"previous_helpers_created":spawned,
            "previous_us":samples[0],"shared_us":samples[1]})
        );
    }
    drop(send);
    worker.join().unwrap();
}

#[test]
fn concurrent_history_pages_share_workers_and_keep_ordinal_order() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pages = Vec::new();
    for (page, count) in [(0u64, 50u64), (1, 200)] {
        let result: ResultSlot = Default::default();
        let sender = sender.clone();
        let job = Job {
            items: (1..=count)
                .map(|n| {
                    item(
                        n,
                        if page == 0 {
                            "ordinary"
                        } else {
                            "```rust\nfn main() {}\n```"
                        },
                        false,
                    )
                })
                .collect(),
            cancelled: Arc::new(AtomicBool::new(false)),
            result: result.clone(),
            waker: Some(Waker::new(move || {
                let _ = sender.send((page, std::thread::current().name().unwrap_or("").to_owned()));
            })),
        };
        let mut pending = Some(job);
        let until = Instant::now() + Duration::from_secs(10);
        while let Some(job) = pending.take() {
            if let Err(job) = pool().submit(job) {
                assert!(Instant::now() < until);
                pending = Some(job);
                std::thread::yield_now();
            }
        }
        pages.push((count, result));
    }
    for _ in 0..2 {
        let (_, name) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        let worker: usize = name.strip_prefix("arco-history-").unwrap().parse().unwrap();
        assert!(worker < pool().workers && pool().workers <= 3);
    }
    for (count, result) in pages {
        let prepared = result.lock().unwrap().take().unwrap().unwrap();
        assert!(prepared.into_iter().map(|p| p.item.ordinal).eq(1..=count));
    }
}

#[test]
fn fixed_workers_prepare_off_the_caller_and_the_pending_queue_is_bounded() {
    let pool = Pool::new(0);
    let make = || Job {
        items: vec![],
        cancelled: Arc::new(AtomicBool::new(false)),
        result: Arc::new(Mutex::new(None)),
        waker: None,
    };
    assert!(pool.submit(make()).is_ok());
    assert!(pool.submit(make()).is_ok());
    assert!(pool.submit(make()).is_err());
    let mut history = History::default();
    history.begin(
        Lane::Main,
        1,
        Kind::Open,
        vec![item(1, "# Prepared away from the UI", false)],
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    let waker = Waker::new(move || {
        let _ = sender.send(std::thread::current().name().unwrap_or("").to_owned());
    });
    history.prepare(Lane::Main, &waker).unwrap();
    let thread = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(thread.starts_with("arco-history-"));
    assert!(history.prepare(Lane::Main, &waker).unwrap());
    assert_eq!(
        history.lanes[0]
            .as_ref()
            .unwrap()
            .ready
            .as_ref()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn shutdown_discards_late_history_before_starting_work() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![item(1, "Late history", false)]));
    let cancelled = app.history.lanes[0].as_ref().unwrap().cancelled.clone();
    app.shutdown = crate::Shutdown::Drafts(crate::ExitAction::Quit);
    app.poll_history(Waker::new(|| {}));
    assert!(cancelled.load(Ordering::Acquire));
    assert!(!app.history.active(Lane::Main));
    assert!(app.timeline.rows.is_empty());
}

#[test]
fn only_an_upward_move_under_recent_input_near_the_top_asks_for_older_history() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let view = |offset| Some((offset, 700.));
    let mut upward = Upward::default();
    assert!(!upward.reached(1, view(5_000.), false, at(0)));
    // A page added above and rows measured move the list without input.
    assert!(!upward.reached(1, view(400.), false, at(16)));
    assert!(!upward.reached(1, view(9_000.), false, at(32)));
    // A scrollbar drag far from the top only remembers the intent.
    assert!(!upward.reached(1, view(3_000.), true, at(48)));
    assert!(upward.reached(1, view(650.), true, at(64)));
    // A wheel's glide still counts a moment after the last notch, not later.
    assert!(upward.reached(1, view(300.), false, at(300)));
    assert!(!upward.reached(1, view(100.), false, at(400)));
    // Moving down, or staying, never asks.
    assert!(!upward.reached(1, view(200.), true, at(416)));
    assert!(!upward.reached(1, view(200.), true, at(432)));
    // A taller screen loads from one screen away.
    assert!(!upward.reached(1, Some((2_000., 1_200.)), true, at(448)));
    assert!(upward.reached(1, Some((1_100., 1_200.)), true, at(464)));
    // Another session starts with no previous place.
    assert!(!upward.reached(2, view(100.), true, at(480)));
    assert!(!upward.reached(2, None, true, at(496)));
}
