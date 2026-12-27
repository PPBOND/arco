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
        pending_requests: vec![],
    }
}
fn ready(app: &mut Conversation, lane: Lane) {
    let batch = app.history.lanes[lane.index()].as_mut().unwrap();
    if let Some(job) = batch.waiting.take() {
        batch.ready = Some(
            (!job.items.is_empty())
                .then(|| {
                    job.items
                        .into_iter()
                        .map(|item| {
                            let prepared = timeline::prepare_history(&item);
                            PreparedItem { item, prepared }
                        })
                        .collect()
                })
                .into_iter()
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
    timeline
        .rows
        .iter()
        .map(|row| {
            let block = match row.block.content() {
                Block::Paragraph(text, size) => format!("paragraph:{size}:{}", run_signature(text)),
                Block::Highlighted(text) => format!("highlight:{}", run_signature(text)),
                Block::CodeHeader(language, text) => format!("code:{language}:{text}"),
                Block::Table(cells, head) => format!(
                    "table:{head}:{}",
                    cells
                        .iter()
                        .map(|cell| run_signature(cell))
                        .collect::<Vec<_>>()
                        .join("/")
                ),
                Block::Formula(text) => format!("math:{text}"),
                Block::Diagram(source) => format!("diagram:{source}"),
                Block::InlineImage { path, alt } => format!("image:{path}:{alt}"),
                Block::Live(text) => format!("live:{text}"),
                Block::User(text) => format!("user:{text}"),
                Block::From(source) => format!("from:{source:?}"),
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

fn run_signature(runs: &[crate::document::Run]) -> String {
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
    let old_result = app.history.lanes[0]
        .as_mut()
        .unwrap()
        .waiting
        .take()
        .unwrap()
        .result;
    let mut next: ThreadSummary = app.product.thread.clone().unwrap();
    next.id = "codex:next".into();
    app.upsert(vec![next.clone()]);
    app.open(next.id.clone());
    assert!(cancelled.load(Ordering::Acquire));
    let old = item(1, "Obsolete A", false);
    assert!(
        old_result
            .send(Ok(VecDeque::from([Chunk::from([PreparedItem {
                prepared: timeline::prepare_history(&old),
                item: old,
            }])])))
            .is_err()
    );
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
    let expected: usize = app
        .pending
        .iter()
        .map(|(_, event, bytes)| {
            assert_eq!(Some(*bytes), event_bytes(event));
            *bytes
        })
        .sum();
    assert_eq!(app.history.main_pending_bytes, expected);
    ready(&mut app, Lane::Main);
    finish(&mut app);
    assert_eq!(app.history.main_pending_bytes, 0);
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
fn prepended_page_preserves_rows_projection_and_steering_ticks() {
    let mut app = fixture();
    let mut expected = Timeline::default();
    let mut page = Vec::new();
    for n in 1..=24 {
        let mut message = item(n, "Body **bold**\n\nSecond line", false);
        message.turn_id = Some((n / 4).to_string());
        if n % 4 < 2 {
            message.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: format!("User {n}"),
            }]);
        }
        expected.set(message.clone());
        if n <= 20 {
            page.push(message);
        } else {
            app.timeline.set(message);
        }
    }
    app.begin_history_earlier(
        1,
        ThreadItemsResult {
            seq: None,
            items: page,
            has_more: false,
        },
    );
    ready(&mut app, Lane::Main);
    finish(&mut app);
    assert_eq!(signature(&app.timeline), signature(&expected));
    assert_eq!(app.timeline.rail.ticks(), expected.rail.ticks());
    let keys = |t: &Timeline| {
        (0..t.projection.len())
            .map(|n| t.projection.at(n).unwrap().key())
            .collect::<Vec<_>>()
    };
    assert_eq!(keys(&app.timeline), keys(&expected));
}

#[test]
#[ignore = "compare insertion order after preparation, without the renderer"]
fn perf_prepared_page_insert() {
    for prepend in [false, true, true, false] {
        let mut timeline = Timeline::default();
        for n in 201..=3000 {
            timeline.set(item(n, "Loaded", false));
        }
        let mut page = (1..=200)
            .map(|n| {
                let item = item(n, "Earlier **mixed** 中文\n\nSecond paragraph", false);
                let prepared = timeline::prepare_history(&item);
                (item, prepared)
            })
            .collect::<Vec<_>>();
        if prepend {
            page.reverse();
        }
        let start = Instant::now();
        for (item, prepared) in page {
            timeline.set_history(item, prepared);
        }
        let ns = start.elapsed().as_nanos();
        assert_eq!(timeline.item_count(), 3000);
        assert!(timeline.rows.iter().map(|row| row.ordinal).is_sorted());
        println!("earlier prepend={prepend} ns={ns}");
    }
}

#[test]
fn earlier_preparation_cannot_overwrite_a_newer_live_replacement() {
    let mut app = fixture();
    app.seq = 4;
    app.timeline.set(item(10, "Before", false));
    app.begin_history_earlier(
        1,
        ThreadItemsResult {
            seq: None,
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
fn last_item_completes_the_open_without_an_extra_frame_delay() {
    let mut app = fixture();
    app.begin_history_open(1, open(&app, vec![item(1, "Last item", false)]));
    ready(&mut app, Lane::Main);
    let start = Instant::now();
    let mut calls = 0;
    let delay = app.poll_history_with_clock(Waker::new(|| {}), || {
        calls += 1;
        start + Duration::from_millis(if calls > 1 { 5 } else { 0 })
    });
    assert_eq!(delay, None);
    assert!(app.snapshot_ready && !app.opening);
    assert_eq!(app.timeline.item_count(), 1);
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
        pending_requests: vec![],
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
    for seq in 1..=PENDING_EVENTS as u64 + 88 {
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
        pending_requests: vec![],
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

#[path = "history_load_tests/recovery.rs"]
mod recovery;
#[path = "history_load_tests/workers.rs"]
mod workers;
