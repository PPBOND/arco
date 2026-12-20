use super::*;

#[test]
fn a_failed_chunk_wakes_the_reader_once_and_a_cancelled_page_does_not() {
    for cancel in [false, true] {
        let (result, mut receiver) = oneshot::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let page = Arc::new(PageResult {
            slots: (0..3).map(|_| Mutex::new(None)).collect(),
            result,
            cancelled: cancelled.clone(),
            started: Instant::now(),
            waker: Some(Waker::new(move || {
                tx.send(()).unwrap();
            })),
        });
        page.clone().finish(1, None);
        cancelled.store(cancel, Ordering::Release);
        let other = page.clone();
        std::thread::scope(|scope| {
            scope.spawn(move || other.finish(0, Some(Chunk::new())));
            page.finish(2, Some(Chunk::new()));
        });
        if cancel {
            assert!(matches!(
                receiver.try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            ));
        } else {
            assert_eq!(
                receiver.try_recv().unwrap().err().unwrap(),
                preparation_error()
            );
        }
        assert_eq!(rx.try_iter().count(), usize::from(!cancel));
    }
}

#[test]
fn last_worker_publishes_once_in_input_order() {
    let (sender, mut receiver) = oneshot::channel();
    let page = Arc::new(PageResult {
        slots: (0..3).map(|_| Mutex::new(None)).collect(),
        result: sender,
        cancelled: Arc::new(AtomicBool::new(false)),
        started: Instant::now(),
        waker: None,
    });
    for (index, worker) in [(2, page.clone()), (0, page.clone()), (1, page)] {
        let message = item(index as u64, "order", false);
        let prepared = timeline::prepare_history(&message);
        worker.finish(
            index,
            Some(VecDeque::from([PreparedItem {
                prepared,
                item: message,
            }])),
        );
        if index != 1 {
            assert!(matches!(
                receiver.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
    }
    let ready = receiver.try_recv().unwrap().unwrap();
    assert!(
        ready
            .into_iter()
            .flatten()
            .map(|entry| entry.item.ordinal)
            .eq(0..3)
    );
    assert!(matches!(
        receiver.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
}

#[test]
#[ignore = "Windows release comparison of the shared pool with 0.5.47 page splitting"]
fn history_preparation_comparison() {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let shared = pool();
    if let Ok(requested) = std::env::var("ARCO_EXPECT_WORKERS") {
        assert_eq!(shared.workers, requested.parse::<usize>().unwrap());
    }
    let (send, receive) = std::sync::mpsc::channel::<Vec<Item>>();
    let (done, results) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        for page in receive {
            if done.send(prepare_previous(page, cores)).is_err() {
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
        compare_workers(count, body, distinct, cores, shared, &send, &results);
    }
    drop(send);
    worker.join().unwrap();
}

fn prepare_previous(mut items: Vec<Item>, cores: usize) -> (usize, VecDeque<PreparedItem>) {
    fn prepare_items(items: Vec<Item>, cancelled: &AtomicBool) -> Option<VecDeque<PreparedItem>> {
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

fn compare_workers(
    count: u64,
    body: &str,
    distinct: bool,
    cores: usize,
    shared: &Pool,
    send: &std::sync::mpsc::Sender<Vec<Item>>,
    results: &std::sync::mpsc::Receiver<(usize, VecDeque<PreparedItem>)>,
) {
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
                let (threads, prepared) = results.recv_timeout(Duration::from_secs(10)).unwrap();
                if round >= 2 {
                    spawned += threads;
                }
                VecDeque::from([prepared])
            } else {
                prepare_shared(shared, items)
            };
            if round >= 2 {
                samples[variant].push(started.elapsed().as_micros());
            }
            assert!(
                prepared
                    .iter()
                    .flatten()
                    .map(|p| p.item.ordinal)
                    .eq(1..=count)
            );
        }
    }
    println!(
        "HISTORY {}",
        serde_json::json!({"items":count,"distinct_code":distinct,"reported":cores,"available":available_cpus(),
            "workers":shared.workers,"previous_helpers_created":spawned,
            "previous_us":samples[0],"shared_us":samples[1]})
    );
}
fn prepare_shared(shared: &Pool, items: Vec<Item>) -> VecDeque<Chunk> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (result, mut receiver) = oneshot::channel();
    let job = Job {
        items,
        cancelled: Arc::new(AtomicBool::new(false)),
        result,
        waker: Some(Waker::new(move || {
            let _ = tx.send(());
        })),
    };
    assert!(shared.submit(job).is_ok());
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    receiver.try_recv().unwrap().unwrap()
}

#[test]
fn concurrent_history_pages_share_workers_and_keep_ordinal_order() {
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut pages = Vec::new();
    for (page, count) in [(0u64, 50u64), (1, 200)] {
        let (result, prepared) = oneshot::channel();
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
            result,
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
        pages.push((count, prepared));
    }
    for _ in 0..2 {
        let (_, name) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        let worker: usize = name.strip_prefix("arco-history-").unwrap().parse().unwrap();
        assert!(worker < pool().workers && pool().workers <= 3);
    }
    for (count, mut result) in pages {
        let prepared = result.try_recv().unwrap().unwrap();
        assert!(
            prepared
                .into_iter()
                .flatten()
                .map(|p| p.item.ordinal)
                .eq(1..=count)
        );
    }
}

#[test]
fn fixed_workers_prepare_off_the_caller_and_the_pending_queue_is_bounded() {
    let pool = Pool::new(0);
    let make = || Job {
        items: vec![],
        cancelled: Arc::new(AtomicBool::new(false)),
        result: oneshot::channel().0,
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
fn short_history_prefetch_is_bounded_and_never_retries_a_stuck_cursor() {
    let mut reader = Upward::default();
    assert!(!reader.fill_short_page(Some(500), || panic!()));
    reader.short_page = true;
    assert!(!reader.fill_short_page(None, || panic!()));
    assert!(!reader.fill_short_page(Some(500), || {}));
    assert!(reader.fill_short_page(Some(500), || panic!()));
    assert!(!reader.fill_short_page(Some(500), || panic!()));
    assert!(!reader.fill_short_page(Some(501), || panic!()));
    assert!(!reader.fill_short_page(Some(300), || {}));
    assert!(reader.fill_short_page(Some(300), || panic!()));
    assert!(!reader.fill_short_page(Some(100), || panic!()));
    reader.reached(9, None, false, Instant::now());
    reader.short_page = true;
    assert!(!reader.fill_short_page(Some(500), || {}));
    assert!(reader.fill_short_page(Some(500), || panic!()));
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
