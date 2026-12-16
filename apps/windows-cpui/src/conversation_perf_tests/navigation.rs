use super::*;

#[test]
fn accepted_send_leaves_history_and_follows_the_next_reply() {
    for receipt_first in [true, false] {
        let mut bench = Bench::new(loaded(&conversation_items(120, "original-tail")), false);
        bench.settle(20, None);
        assert!(bench.label_visible("original-tail"));
        bench.ctx.input.pointer = Some(bench.chat_center());
        bench.ctx.input.scroll = -HEIGHT * 3.;
        bench.ctx.input.scroll_notches = false;
        bench.settle(25, None);
        assert!(!bench.label_visible("original-tail"));
        let app = bench.conversation();
        let thread = app.selected.clone();
        assert!(app.bookmarks.contains_key(&thread));
        app.drafts
            .insert(thread.clone(), "send from history".into());
        app.send_draft();
        let request = app.product.next;
        assert!(app.product.pending_sends.contains(&thread));
        if receipt_first {
            app.receive_reply(request, json!({}));
            bench.settle(10, None);
            assert!(bench.label_visible("original-tail"));
        }
        let app = bench.conversation();
        let user = item(
            120,
            100,
            ItemKind::UserMessage {
                content: vec![ContentBlock::Text {
                    text: "sent-marker".into(),
                }],
            },
        );
        app.event(app.seq + 1, ThreadEvent::ItemAdded { item: user });
        if !receipt_first {
            bench.settle(10, None);
            assert!(!bench.label_visible("sent-marker"));
            bench.conversation().receive_reply(request, json!({}));
        }
        bench.settle(15, None);
        assert!(bench.label_visible("sent-marker"));
        let app = bench.conversation();
        assert!(!app.bookmarks.contains_key(&thread));
        let reply = item(
            121,
            100,
            ItemKind::AgentMessage {
                text: "next-reply-marker".into(),
                streaming: false,
            },
        );
        app.event(app.seq + 1, ThreadEvent::ItemAdded { item: reply });
        bench.settle(15, None);
        assert!(bench.label_visible("next-reply-marker"));
    }
}

/// Opening a conversation from the sidebar, as the app does: its newest page of 50 items
/// arrives, is prepared off the UI thread and applied, then the tail is laid out and drawn.
/// Switching back to a conversation still in the hot cache restores it without a read.
#[test]
#[ignore]
fn perf_open_and_switch() {
    let mut results = Vec::new();
    for size in sizes() {
        results.push(benchmark_switch(size));
    }
    emit("open_and_switch", json!(results));
}

/// Rotate through five threads after a reader has gone back one page in each.
/// Prepare pages outside the timer. Time navigation through the first drawn tail.
#[test]
#[ignore = "paired release measurements for rotation under cache pressure"]
fn perf_five_threads() {
    let mut conversation = base();
    conversation.selected.clear();
    conversation.product.thread = None;
    let threads = (0..5)
        .map(|n| {
            let id = format!("codex:rotation-{n}");
            let marker = format!("tail-marker-{n}");
            conversation.upsert(vec![summary(&id, &marker)]);
            let items = conversation_items(250, &marker);
            (id, marker, items)
        })
        .collect::<Vec<_>>();
    let mut bench = Bench::new(conversation, true);
    bench.clock = None;
    bench.settle(10, None);
    let mut samples = Samples::default();
    for (id, marker, items) in &threads {
        measure_navigation(&mut bench, &mut samples, id, items, marker);
        let app = bench.conversation();
        app.begin_history_earlier(
            app.generation,
            arco_proto::rpc::ThreadItemsResult {
                items: items[..200].to_vec(),
                has_more: false,
            },
        );
        app.finish_history_for_test();
        assert_eq!(app.timeline.item_count(), 250);
        bench.settle(15, None);
    }
    let mut times = Vec::new();
    let mut hits = 0;
    for (id, marker, items) in &threads {
        let (cached, total, _) = measure_navigation(&mut bench, &mut samples, id, items, marker);
        hits += usize::from(cached);
        times.push(total);
        bench.settle(15, None);
    }
    emit(
        "five_threads",
        json!({"hits": hits, "switch_ms": stats(&times), "samples":times}),
    );
}

fn benchmark_switch(size: usize) -> serde_json::Value {
    let a = conversation_items(size, "tail-marker-a");
    let b = conversation_items(size, "tail-marker-b");
    let mut conversation = base();
    let (ida, idb) = ("codex:perf-a", "codex:perf-b");
    conversation.upsert(vec![summary(ida, "Perf A"), summary(idb, "Perf B")]);
    conversation.selected = String::new();
    conversation.product.thread = None;
    let mut bench = Bench::new(conversation, true);
    bench.clock = None;
    bench.settle(10, None);
    let (mut cold, mut cold_frames, mut hot, mut hot_frames) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut samples = Samples::default();
    for run in 0..RUNS * 2 {
        let (id, items, tail) = if run % 2 == 0 {
            (ida, &a, "tail-marker-a")
        } else {
            (idb, &b, "tail-marker-b")
        };
        // The first visit to each reads it; later ones restore it from the hot cache, until
        // the cache is cleared every other round to read again.
        if run % 4 == 0 {
            bench.conversation().recent.clear();
        }
        let (cached, total, frames) = measure_navigation(&mut bench, &mut samples, id, items, tail);
        if cached {
            hot.push(total);
            hot_frames.push(frames as f64);
        } else {
            cold.push(total);
            cold_frames.push(frames as f64);
        }
        bench.settle(30, None);
    }
    json!({
        "messages": size,
        "cold_open_ms": stats(&cold),
        "cold_open_frames": stats(&cold_frames),
        "hot_switch_ms": stats(&hot),
        "hot_switch_frames": stats(&hot_frames),
        "frames": report(&samples),
    })
}
fn measure_navigation(
    bench: &mut Bench,
    samples: &mut Samples,
    id: &str,
    items: &[Item],
    tail: &str,
) -> (bool, f64, usize) {
    let (signal, woke) = std::sync::mpsc::sync_channel(1);
    let waker = cpui::Waker::new(move || {
        let _ = signal.try_send(());
    });
    let started = Instant::now();
    let mut excluded = Duration::ZERO;
    bench.conversation().open(id.into());
    let cached = !bench.conversation().opening;
    if !cached {
        let generation = bench.conversation().generation;
        let page = ThreadOpenResult {
            thread: summary(
                id,
                if id == "codex:perf-a" {
                    "Perf A"
                } else {
                    "Perf B"
                },
            ),
            items: items[items.len() - 50..].to_vec(),
            has_more: true,
            seq: 0,
            options: vec![],
            commands: vec![],
            usage: Default::default(),
            queue: vec![],
        };
        let incoming = history_load::Opening::new(page, Some(&waker));
        bench
            .conversation()
            .update_model(Update::Opened(generation, Box::new(incoming)));
    }
    let (frames, presented) = frames_until_open(bench, samples, waker, woke, tail, &mut excluded);
    let total = (presented.duration_since(started) - excluded).as_secs_f64() * 1000.;
    (cached, total, frames)
}
fn frames_until_open(
    bench: &mut Bench,
    samples: &mut Samples,
    waker: cpui::Waker,
    woke: std::sync::mpsc::Receiver<()>,
    tail: &str,
    excluded: &mut Duration,
) -> (usize, Instant) {
    let mut frames = 0;
    loop {
        let delay = bench.conversation().poll_history(waker.clone());
        let (elapsed, phases, output) = bench.frame();
        let presented = Instant::now();
        samples.push(elapsed, phases);
        frames += 1;
        let check = Instant::now();
        let done = output.drawn
            && !bench.conversation().opening
            && !bench
                .conversation()
                .history
                .active(history_load::Lane::Main)
            && bench.label_visible(tail);
        if done {
            return (frames, presented);
        }
        *excluded += check.elapsed();
        assert!(frames <= 600, "target body never drawn");
        // The app sleeps until the next due time or the worker's wake; while it waits
        // for the worker, an animation on screen is drawn once per display frame.
        let waiting = bench
            .conversation()
            .history
            .active(history_load::Lane::Main);
        let wait = match delay {
            Some(delay) => Some(delay),
            None if waiting && output.repaint => Some(FRAME),
            None if waiting => Some(Duration::from_secs(1)),
            None => None,
        };
        if let Some(wait) = wait {
            let _ = woke.recv_timeout(wait);
        }
    }
}

/// Opening a conversation whose whole history is already in memory, as after reading it back to
/// the start: the first frame lays out the tail of every one of its rows.
#[test]
#[ignore]
fn perf_open_loaded() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-loaded");
        let mut times = Vec::new();
        let mut frames = Vec::new();
        let mut samples = Samples::default();
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            let started = Instant::now();
            let mut excluded = Duration::ZERO;
            let mut count = 0;
            loop {
                let (elapsed, phases, output) = bench.frame();
                samples.push(elapsed, phases);
                count += 1;
                let check = Instant::now();
                let done = !output.repaint && bench.label_visible("tail-marker-loaded");
                excluded += check.elapsed();
                if done || count > 120 {
                    break;
                }
            }
            times.push((started.elapsed() - excluded).as_secs_f64() * 1000.);
            frames.push(count as f64);
        }
        results.push(json!({
            "messages": size,
            "open_ms": stats(&times),
            "open_frames": stats(&frames),
            "frames": report(&samples),
        }));
    }
    emit("open_loaded", json!(results));
}

/// The wheel turned a notch every frame for 200 frames up through history and 200 back down.
#[test]
#[ignore]
fn perf_wheel_scroll() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-wheel");
        let (mut up, mut down) = (Samples::default(), Samples::default());
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            bench.wheel(-60., 200, &mut up);
            bench.wheel(60., 200, &mut down);
        }
        results.push(json!({
            "messages": size,
            "up": report(&up),
            "down": report(&down),
        }));
    }
    emit("wheel_scroll", json!(results));
}

/// A page up at a time, 20 times, then 20 pages down; then a jump far back through the rail and
/// the jump to the latest message. Each counts the frames until the view is still.
#[test]
#[ignore]
fn perf_page_and_jump() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-page");
        let mut page = Samples::default();
        let (mut page_ms, mut page_frames) = (Vec::new(), Vec::new());
        let (mut far_ms, mut far_frames) = (Vec::new(), Vec::new());
        let (mut latest_ms, mut latest_frames) = (Vec::new(), Vec::new());
        let label = assets::text(&prefs(), "thread.jumpLatest");
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            bench.ctx.input.pointer = Some(bench.chat_center());
            for step in 0..40 {
                let sign = if step < 20 { -1. } else { 1. };
                bench.ctx.input.scroll = sign * HEIGHT * 0.875;
                bench.ctx.input.scroll_notches = false;
                let started = Instant::now();
                let frames = bench.settle(120, Some(&mut page));
                page_ms.push(started.elapsed().as_secs_f64() * 1000.);
                page_frames.push(frames as f64);
            }
            let ordinal = items[items.len() / 2].ordinal;
            bench.conversation().restore = Some((ordinal, 0, 0.));
            let started = Instant::now();
            let frames = bench.settle(120, None);
            far_ms.push(started.elapsed().as_secs_f64() * 1000.);
            far_frames.push(frames as f64);
            click_latest(&mut bench, &label);
            bench.frame();
            let started = Instant::now();
            (bench.ctx.input.released, bench.ctx.input.down) = (true, false);
            let frames = bench.settle(120, None);
            latest_ms.push(started.elapsed().as_secs_f64() * 1000.);
            latest_frames.push(frames as f64);
            assert!(bench.label_visible("tail-marker-page"));
        }
        results.push(json!({
            "messages": size,
            "page_ms": stats(&page_ms),
            "page_frames": stats(&page_frames),
            "page": report(&page),
            "far_jump_ms": stats(&far_ms),
            "far_jump_frames": stats(&far_frames),
            "jump_latest_ms": stats(&latest_ms),
            "jump_latest_frames": stats(&latest_frames),
        }));
    }
    emit("page_and_jump", json!(results));
}

fn click_latest(bench: &mut crate::conversation_perf_tests::Bench, label: &str) {
    let jump = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, n)| n.role() == cpui::accesskit::Role::Button && n.label() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .expect("jump to latest");
    let at = (
        ((jump.x0 + jump.x1) / 2.) as f32,
        ((jump.y0 + jump.y1) / 2.) as f32,
    );
    bench.ctx.input.pointer = Some(at);
    (bench.ctx.input.pressed, bench.ctx.input.down) = (true, true);
}

/// An answer streaming at the end: 200 frames, each adding a chunk of mixed prose, code and a
/// table, while the view follows it.
#[test]
#[ignore]
fn perf_streaming() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-stream");
        let mut samples = Samples::default();
        let mut bench = Bench::new(loaded(&items), true);
        for run in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            let ordinal = (items.len() + run) as u64;
            let id = format!("perf-{ordinal}");
            bench.conversation().timeline.set(item(
                ordinal,
                usize::MAX / 2,
                ItemKind::AgentMessage {
                    text: String::new(),
                    streaming: true,
                },
            ));
            bench.settle(5, None);
            let mut text = String::new();
            for chunk in stream_chunks().iter().take(200) {
                bench.conversation().timeline.delta(&id, chunk);
                text.push_str(chunk);
                let (elapsed, phases, _) = bench.frame();
                samples.push(elapsed, phases);
            }
            bench.conversation().timeline.set(item(
                ordinal,
                usize::MAX / 2,
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                },
            ));
        }
        results.push(json!({"messages": size, "stream": report(&samples)}));
    }
    emit("streaming", json!(results));
}
