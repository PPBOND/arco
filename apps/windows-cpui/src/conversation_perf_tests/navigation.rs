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
            ItemKind::user(vec![ContentBlock::Text {
                text: "sent-marker".into(),
            }]),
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

fn send_marker(bench: &mut Bench, text: &str) -> (String, u64) {
    let app = bench.conversation();
    let thread = app.selected.clone();
    app.drafts.insert(thread.clone(), text.into());
    app.send_draft();
    assert!(app.product.pending_sends.contains(&thread));
    (thread, app.product.next)
}

/// Accessibility nodes outside the composer that show `text`.
fn shown_outside_composer(bench: &Bench, text: &str) -> usize {
    use cpui::accesskit::Role;
    bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.role() != Role::MultilineTextInput
                && (node.label().is_some_and(|label| label.contains(text))
                    || node.value().is_some_and(|value| value.contains(text)))
        })
        .count()
}

fn user_item(ordinal: u64, text: &str) -> Item {
    item(
        ordinal,
        100,
        ItemKind::user(vec![ContentBlock::Text { text: text.into() }]),
    )
}

/// The first frame after Enter shows the message. The agent's copy takes its place in one frame
/// without the arrival fade, also when the receipt arrives before the same draw.
#[test]
fn a_sent_message_shows_at_once_until_the_agent_copy_replaces_it() {
    for receipt_with_copy in [false, true] {
        let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
        bench.settle(20, None);
        let (thread, request) = send_marker(&mut bench, "outgoing-marker");
        bench.frame();
        assert!(bench.label_visible("Sending…"));
        assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
        // The timeline sticks to its end, so the note sits below the bubble, where a short
        // view still shows it.
        let bounds = |text: &str| {
            use cpui::accesskit::Role;
            bench
                .ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() != Role::MultilineTextInput
                        && (node.label().is_some_and(|label| label.contains(text))
                            || node.value().is_some_and(|value| value.contains(text)))
                })
                .and_then(|(_, node)| node.bounds())
                .unwrap()
        };
        let (note, bubble) = (bounds("Sending…"), bounds("outgoing-marker"));
        assert!(note.y0 >= bubble.y1 - 1., "{note:?} {bubble:?}");
        let app = bench.conversation();
        assert!(app.drafts.get(&thread).is_none_or(String::is_empty));
        let copy = user_item(40, "outgoing-marker");
        app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
        if receipt_with_copy {
            app.receive_reply(request, json!({}));
        }
        bench.frame();
        assert!(!bench.label_visible("Sending…"));
        assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
        assert!(!bench.conversation().arrivals.fading(40));
        if !receipt_with_copy {
            bench.conversation().receive_reply(request, json!({}));
        }
        bench.settle(10, None);
        // The composer writes an empty draft back on the next frame.
        let drafts = &bench.conversation().drafts;
        assert!(drafts.get(&thread).is_none_or(String::is_empty));
        assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
    }
}

#[test]
fn a_message_from_another_sender_leaves_the_outgoing_message() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    send_marker(&mut bench, "outgoing-marker");
    bench.frame();
    let app = bench.conversation();
    let other = user_item(40, "from-the-browser");
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: other });
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    assert!(bench.conversation().arrivals.fading(40));
    let app = bench.conversation();
    let copy = user_item(41, "outgoing-marker");
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
}

#[test]
fn a_receipt_before_the_agent_copy_removes_the_outgoing_message() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let (_, request) = send_marker(&mut bench, "outgoing-marker");
    bench.frame();
    bench.conversation().receive_reply(request, json!({}));
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 0);
    let app = bench.conversation();
    let copy = user_item(40, "outgoing-marker");
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
    bench.settle(10, None);
    assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
}

#[test]
fn a_failed_send_drops_its_timeline_copy_and_keeps_the_draft() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let (thread, request) = send_marker(&mut bench, "outgoing-marker");
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    bench.conversation().reject_reply(
        request,
        "not_sent".into(),
        "The connection closed before this message was sent.".into(),
    );
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 0);
    let app = bench.conversation();
    assert_eq!(app.drafts[&thread], "outgoing-marker");
    assert!(app.product.composer.outgoing.is_empty());
}

/// An empty conversation shows its first message in place of the empty state, and the
/// composer stays where it was.
#[test]
fn the_first_message_of_an_empty_conversation_replaces_its_empty_state() {
    use cpui::accesskit::Role;
    let mut bench = Bench::new(loaded(&[]), false);
    bench.settle(20, None);
    let empty = assets::t("thread.empty");
    assert!(bench.label_visible(empty));
    let composer = |bench: &Bench| {
        bench
            .ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::MultilineTextInput)
            .and_then(|(_, node)| node.bounds())
            .unwrap()
    };
    let before = composer(&bench);
    let (_, request) = send_marker(&mut bench, "outgoing-marker");
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    assert!(!bench.label_visible(empty));
    assert_eq!(shown_outside_composer(&bench, "outgoing-marker"), 1);
    assert_eq!(composer(&bench), before);
    bench
        .conversation()
        .reject_reply(request, "not_sent".into(), "unavailable".into());
    bench.settle(10, None);
    assert!(bench.label_visible(empty));
}

/// During a turn the core may queue a message, so the queue shows it rather than the timeline.
#[test]
fn a_message_sent_during_a_turn_shows_only_in_the_queue() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.conversation().product.thread.as_mut().unwrap().status =
        arco_proto::ThreadStatus::Running;
    bench.settle(20, None);
    send_marker(&mut bench, "queued-marker");
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert!(bench.conversation().product.composer.outgoing.is_empty());
    let app = bench.conversation();
    let messages = vec![arco_proto::QueuedMessage {
        id: "q:1".into(),
        content: vec![ContentBlock::Text {
            text: "queued-marker".into(),
        }]
        .into(),
    }];
    app.event(app.seq + 1, ThreadEvent::Queue { messages });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "queued-marker"), 1);
}

/// What was queued before a stop follows the next message, which goes out at once.
#[test]
fn a_message_after_a_stop_shows_beside_the_queue() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    let queued = |text: &str| arco_proto::QueuedMessage {
        id: "q:1".into(),
        content: vec![ContentBlock::Text { text: text.into() }].into(),
    };
    bench.conversation().product.queue = vec![queued("queued-before")];
    bench.settle(20, None);
    send_marker(&mut bench, "said-now");
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "said-now"), 1);
    assert_eq!(shown_outside_composer(&bench, "queued-before"), 1);
}

/// Another client can start a turn first, so the core queues a message sent while the
/// conversation looked idle. The queue then shows it instead of the timeline.
#[test]
fn a_message_the_core_queues_after_enter_moves_to_the_queue() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let (_, request) = send_marker(&mut bench, "queued-later");
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    let app = bench.conversation();
    let messages = vec![arco_proto::QueuedMessage {
        id: "q:1".into(),
        content: vec![ContentBlock::Text {
            text: "queued-later".into(),
        }]
        .into(),
    }];
    app.event(app.seq + 1, ThreadEvent::Queue { messages });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert_eq!(shown_outside_composer(&bench, "queued-later"), 1);
    bench.conversation().receive_reply(request, json!({}));
    bench.settle(10, None);
    assert!(!bench.label_visible("Sending…"));
}

/// A restored draft can send text, a file and more text as separate blocks; the agent's copy
/// repeats them, and the outgoing message must not stay beside it.
#[test]
fn the_agent_copy_of_a_message_in_several_blocks_replaces_it() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let blocks = vec![
        ContentBlock::Text {
            text: "first part".into(),
        },
        ContentBlock::File {
            path: "src/a.rs".into(),
            name: Some("a.rs".into()),
        },
        ContentBlock::Text {
            text: "second part".into(),
        },
    ];
    let app = bench.conversation();
    let thread = app.selected.clone();
    app.drafts
        .insert(thread.clone(), "first partsecond part".into());
    app.product
        .composer
        .attachments
        .insert(thread.clone(), vec![blocks[1].clone()]);
    app.product
        .continuity
        .recovered_blocks
        .insert(thread.clone(), blocks.clone());
    app.send_draft();
    assert!(app.product.pending_sends.contains(&thread));
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    let app = bench.conversation();
    let copy = item(40, 100, ItemKind::user(blocks));
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert!(!bench.conversation().arrivals.fading(40));
}

/// Codex leaves the file hint of a typed path out of its copy, which still replaces the message.
#[test]
fn the_agent_copy_without_file_hints_replaces_a_message_with_a_typed_path() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let app = bench.conversation();
    let thread = app.selected.clone();
    app.product.composer.mentioned.insert(
        thread.clone(),
        std::collections::BTreeSet::from(["src/a.rs".to_owned()]),
    );
    let (_, request) = send_marker(&mut bench, "check @src/a.rs");
    let app = bench.conversation();
    let crate::application::Pending::Sent { params, .. } = &app.product.pending[&request] else {
        panic!("a send");
    };
    assert_eq!(params["content"][1]["type"], "file");
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    let app = bench.conversation();
    let copy = user_item(40, "check @src/a.rs");
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
    assert!(!bench.conversation().arrivals.fading(40));
}

/// A message with only a file is not replaced by another sender's text.
#[test]
fn a_message_with_only_a_file_waits_for_its_own_copy() {
    let mut bench = Bench::new(loaded(&conversation_items(40, "original-tail")), false);
    bench.settle(20, None);
    let file = ContentBlock::File {
        path: "notes/plan.md".into(),
        name: Some("plan.md".into()),
    };
    let app = bench.conversation();
    let thread = app.selected.clone();
    app.product
        .composer
        .attachments
        .insert(thread.clone(), vec![file.clone()]);
    app.send_draft();
    assert!(app.product.pending_sends.contains(&thread));
    bench.frame();
    assert!(bench.label_visible("Sending… · 1 attachment"));
    assert!(!bench.label_visible("plan.md"));
    let app = bench.conversation();
    let other = user_item(40, "from-the-browser");
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: other });
    bench.frame();
    assert!(bench.label_visible("Sending… · 1 attachment"));
    let app = bench.conversation();
    let copy = item(41, 100, ItemKind::user(vec![file]));
    app.event(app.seq + 1, ThreadEvent::ItemAdded { item: copy });
    bench.frame();
    assert!(!bench.label_visible("Sending…"));
}

/// The folded outgoing bubble leaves the note in view as the editor shrinks.
#[test]
fn a_long_paragraph_keeps_the_note_in_view_of_an_empty_conversation() {
    use cpui::accesskit::Role;
    let mut bench = Bench::new(loaded(&[]), false);
    bench.settle(20, None);
    let composer = |bench: &Bench| {
        bench
            .ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::MultilineTextInput)
            .and_then(|(_, node)| node.bounds())
            .unwrap()
    };
    // The composer grows with the draft, so measure it with the draft in place.
    let paragraph = "words without a break ".repeat(180);
    let app = bench.conversation();
    let thread = app.selected.clone();
    app.drafts.insert(thread, paragraph.clone());
    bench.settle(20, None);
    let before = composer(&bench);
    let (_, request) = send_marker(&mut bench, &paragraph);
    bench.frame();
    assert!(bench.label_visible("Sending…"));
    let cleared = composer(&bench);
    assert!(cleared.height() < before.height());
    // The note comes before the bubble, so it stays wholly above the composer.
    let note = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label().is_some_and(|label| label.contains("Sending…"))
                || node.value().is_some_and(|value| value.contains("Sending…"))
        })
        .and_then(|(_, node)| node.bounds())
        .unwrap();
    assert!(note.y1 <= cleared.y0, "{note:?} {cleared:?}");
    bench
        .conversation()
        .reject_reply(request, "not_sent".into(), "unavailable".into());
    bench.settle(10, None);
}

/// Typing in the composer and pressing Enter shows the message in the next frame.
#[test]
fn enter_in_the_composer_shows_the_message_in_the_next_frame() {
    use cpui::{Key, accesskit::Role};
    let app = loaded(&conversation_items(40, "original-tail"));
    let thread = app.selected.clone();
    let mut d = crate::test_driver::Driver::with_size(Page(app), WIDTH, HEIGHT);
    for _ in 0..12 {
        d.frame();
    }
    d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
    d.type_text("typed-marker");
    d.ctx.input.keys.push(Key::Enter);
    let output = d.frame();
    let editor = d.node(Role::MultilineTextInput, assets::t("native.messageLabel"));
    assert!(output.repaint || editor.value().unwrap_or_default().is_empty());
    let sends = d
        .app
        .0
        .product
        .pending
        .values()
        .filter(|pending| matches!(pending, crate::application::Pending::Sent { .. }))
        .count();
    assert_eq!(sends, 1);
    assert!(d.app.0.product.pending_sends.contains(&thread));
    let request = d.app.0.product.next;
    d.frame();
    let editor = d.node(Role::MultilineTextInput, assets::t("native.messageLabel"));
    assert!(editor.value().unwrap_or_default().is_empty());
    crate::render_tests::save(&d.r, "composer-awaiting-receipt");
    let shown = d.ctx.accessibility().nodes.iter().any(|(_, node)| {
        (node.label().is_some_and(|label| label.contains("Sending…"))
            || node.value().is_some_and(|value| value.contains("Sending…")))
            && node
                .bounds()
                .is_some_and(|bounds| bounds.y1 > 48. && bounds.y0 < f64::from(HEIGHT))
    });
    assert!(shown);
    d.type_text("typed-marker");
    d.app.0.receive_reply(request, json!({}));
    d.frame();
    assert_eq!(d.app.0.drafts[&thread], "typed-marker");
}

/// One send at the end of a long conversation, as the window sees it: the `send_draft` call,
/// then the frames after it, after the agent's copy arrives and after the receipt.
#[test]
#[ignore]
fn perf_send_in_long_thread() {
    let mut results = Vec::new();
    for size in sizes() {
        let mut bench = Bench::new(loaded(&conversation_items(size, "original-tail")), false);
        bench.settle(30, None);
        let mut send_draft_ms = Vec::new();
        let (mut submit, mut echo, mut receipt) =
            (Samples::default(), Samples::default(), Samples::default());
        for run in 0..RUNS {
            let text = format!("perf-send-{run}");
            let started = Instant::now();
            let (_, request) = send_marker(&mut bench, &text);
            send_draft_ms.push(started.elapsed().as_secs_f64() * 1000.);
            bench.settle(5, Some(&mut submit));
            let app = bench.conversation();
            let user = item(
                (size + run) as u64,
                10_000 + run,
                ItemKind::user(vec![ContentBlock::Text { text }]),
            );
            app.event(app.seq + 1, ThreadEvent::ItemAdded { item: user });
            bench.settle(5, Some(&mut echo));
            bench.conversation().receive_reply(request, json!({}));
            bench.settle(5, Some(&mut receipt));
        }
        results.push(json!({"size":size,"send_draft_ms":stats(&send_draft_ms),"submit":report(&submit),"echo":report(&echo),"receipt":report(&receipt)}));
    }
    emit("send_in_long_thread", json!(results));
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

/// Simulate a minute away from a conversation without sleeping. Include page
/// preparation and the first visible tail, but no network or disk latency.
#[test]
#[ignore = "offscreen comparison after an idle interval"]
fn perf_revisit_after_minute() {
    emit("revisit_after_minute", measure_revisit(None));
}

#[test]
#[ignore = "compare idle expiry and byte budget on the same workload"]
fn perf_cache_factors() {
    let cases = [(8, 30), (32, 600), (32, 30), (8, 600)];
    for (mib, seconds) in cases.into_iter().chain(cases.into_iter().rev()) {
        let mut result = measure_revisit(Some((mib, seconds)));
        result["mib"] = json!(mib);
        result["ttl_seconds"] = json!(seconds);
        emit("cache_factors", result);
    }
}

fn measure_revisit(limits: Option<(usize, u64)>) -> serde_json::Value {
    let mut conversation = base();
    if let Some((mib, seconds)) = limits {
        conversation.recent.set_benchmark_limits(mib, seconds);
    }
    conversation.selected.clear();
    conversation.product.thread = None;
    let threads = ["codex:perf-a", "codex:perf-b"].map(|id| {
        conversation.upsert(vec![summary(id, "Revisit")]);
        let marker = format!("last-visible-{id}");
        (id, conversation_items(250, &marker), marker)
    });
    let mut bench = Bench::new(conversation, true);
    bench.clock = None;
    bench.settle(10, None);
    let mut samples = Samples::default();
    let mut times = Vec::new();
    let mut hits = 0;
    for i in 0..(RUNS + 1) * 2 {
        let (id, items, marker) = &threads[i % 2];
        bench
            .conversation()
            .recent
            .expire(Instant::now() + Duration::from_secs(60));
        let (cached, total, _) = measure_navigation(&mut bench, &mut samples, id, items, marker);
        if i >= 2 {
            hits += usize::from(cached);
            times.push(total);
        }
        bench.settle(10, None);
    }
    json!({"hits":hits, "switch_ms":stats(&times), "samples":times})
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
                seq: None,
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

/// The reader comes back to A after a batch of text arrived while B was open.
#[test]
#[ignore = "offscreen switch with a synthetic reply and no transport delay"]
fn perf_active_switch() {
    let (a, b) = ("codex:perf-a", "codex:perf-b");
    let mut app = base();
    app.selected.clear();
    app.product.thread = None;
    app.upsert(vec![summary(a, "Perf A"), summary(b, "Perf B")]);
    let mut bench = Bench::new(app, true);
    bench.clock = None;
    let mut samples = Samples::default();
    let mut active = conversation_items(50, "ready");
    let other = conversation_items(50, "other");
    let last = active.last_mut().unwrap();
    let id = last.id.clone();
    last.kind = ItemKind::AgentMessage {
        text: "ready".into(),
        streaming: true,
    };
    measure_navigation(&mut bench, &mut samples, a, &active, "ready");
    let mut times = Vec::new();
    let mut batches = Vec::new();
    let mut returns = Samples::default();
    let mut outside_frames = Vec::new();
    let mut hits = 0;
    for n in 0..=RUNS {
        bench.settle(10, None);
        let first = bench.conversation().seq + 1;
        measure_navigation(&mut bench, &mut samples, b, &other, "other");
        bench.settle(10, None);
        let marker = format!("arrived-{n}");
        let mut text = " block".repeat(63);
        let mut ends: Vec<_> = (1..=63).map(|i| i * 6).collect();
        text.push_str(&format!(" {marker}"));
        ends.push(text.len());
        let ItemKind::AgentMessage { text: answer, .. } = &mut active.last_mut().unwrap().kind
        else {
            unreachable!()
        };
        answer.push_str(&text);
        let batch = Update::Deltas(crate::backend::Deltas {
            thread: a.into(),
            item: id.clone(),
            first,
            text,
            ends,
        });
        let app = bench.conversation();
        let start = Instant::now();
        app.deliver(batch);
        let elapsed = start.elapsed().as_secs_f64() * 1e6;
        let recorded = if n == 0 { &mut samples } else { &mut returns };
        let start = recorded.frames.len();
        let (cached, ms, _) = measure_navigation(&mut bench, recorded, a, &active, &marker);
        if n > 0 {
            outside_frames.push(ms - recorded.frames[start..].iter().sum::<f64>());
            batches.push(elapsed);
            hits += usize::from(cached);
            times.push(ms);
        }
    }
    emit(
        "active_switch",
        json!({"hits":hits, "switch_ms":times, "batch_us":batches,
               "outside_frame_ms":outside_frames, "frames":report(&returns)}),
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
            pending_requests: vec![],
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
/// the start. Separate the first frame on a new surface from reopens on that surface.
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
        let mut runs = Vec::new();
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
            let start = samples.frames.len() - count;
            let first = &samples.phases[start];
            runs.push(json!({
                "open_ms": times.last(),
                "frames": count,
                "first_frame_ms": samples.frames[start],
                "first_passes": first.passes,
                "first_build_us": first.build.as_micros(),
                "first_layout_us": first.layout.as_micros(),
                "first_prepare_us": first.prepare.as_micros(),
                "first_draw_us": first.draw.as_micros(),
            }));
        }
        // Keep the renderer's glyph caches, then replace only the renderer.
        bench.ctx = Context::new(Theme::light());
        bench.reopen();
        let warm_surface = bench.frame().0;
        bench.settle(20, None);
        bench.target =
            Offscreen::with_fonts(WIDTH, HEIGHT, SCALE, &assets::fonts(&prefs())).unwrap();
        bench.reopen();
        let fresh_surface = bench.frame().0;
        results.push(json!({
            "messages": size,
            "runs": runs,
            "new_context_us":warm_surface.as_micros(),
            "new_surface_us":fresh_surface.as_micros(),
            "reopen_ms":stats(&times[1..]),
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
            bench.conversation().restore = Some(crate::reading::Place::item(ordinal, 0, 0.));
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
        let mut delta_ms = Vec::new();
        let mut total_ms = Vec::new();
        let chunks = stream_chunks();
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
            for chunk in chunks.iter().take(200) {
                let start = Instant::now();
                bench.conversation().timeline.delta(&id, chunk);
                let delta = start.elapsed();
                text.push_str(chunk);
                let (elapsed, phases, _) = bench.frame();
                delta_ms.push(delta.as_secs_f64() * 1000.);
                total_ms.push((delta + elapsed).as_secs_f64() * 1000.);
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
        let worst = (0..total_ms.len())
            .max_by(|&a, &b| total_ms[a].total_cmp(&total_ms[b]))
            .unwrap();
        let phases = &samples.phases[worst];
        results.push(json!({"messages": size, "stream": report(&samples),
            "delta_ms": stats(&delta_ms), "delta_and_frame_ms": stats(&total_ms),
            "worst": {"sample": worst, "delta_ms": delta_ms[worst], "passes": phases.passes,
                "build_us": phases.build.as_micros(), "layout_us": phases.layout.as_micros(),
                "prepare_us": phases.prepare.as_micros(), "draw_us": phases.draw.as_micros()}}));
    }
    emit("streaming", json!(results));
}

/// Long conversations side by side: an answer streams in one of them or in all, the wheel turns in
/// one, and the window changes its width with every frame.
#[test]
#[ignore]
fn perf_side_by_side() {
    let mut results = Vec::new();
    let items = conversation_items(3_000, "tail-marker-split");
    for panes in [1, 2, 4] {
        let mut bench = Bench::new(loaded(&items), true);
        bench.conversation().product.prefs["sidebarCollapsed"] = json!(true);
        bench.settle(30, None);
        for pane in 1..panes {
            let id = ["codex:pane-", &pane.to_string()].concat();
            let app = bench.conversation();
            app.upsert(vec![summary(&id, &id)]);
            app.open_beside(id);
            app.opening = false;
            app.snapshot_ready = true;
            for item in &items {
                app.timeline.set(item.clone());
            }
            bench.settle(30, None);
        }
        let mut shown = 0;
        bench.conversation().each_pane(|_| shown += 1);
        assert_eq!(shown, panes);
        let mut one = Samples::default();
        let mut all = Samples::default();
        let mut ordinal = items.len() as u64;
        for run in 0..RUNS * 2 {
            let everywhere = run % 2 == 1;
            let samples = if everywhere { &mut all } else { &mut one };
            ordinal += 1;
            let id = ["perf-", &ordinal.to_string()].concat();
            let answer = |text: String, streaming| {
                let kind = ItemKind::AgentMessage { text, streaming };
                item(ordinal, usize::MAX / 2, kind)
            };
            let tell = |app: &mut Conversation, work: &mut dyn FnMut(&mut Conversation)| {
                if everywhere {
                    app.each_pane(|view| work(view));
                } else {
                    work(app);
                }
            };
            tell(bench.conversation(), &mut |view| {
                view.timeline.set(answer(String::new(), true));
            });
            bench.settle(5, None);
            let mut text = String::new();
            for chunk in stream_chunks().iter().take(120) {
                tell(bench.conversation(), &mut |view| {
                    view.timeline.delta(&id, chunk);
                });
                text.push_str(chunk);
                let (elapsed, phases, _) = bench.frame();
                samples.push(elapsed, phases);
            }
            tell(bench.conversation(), &mut |view| {
                view.timeline.set(answer(text.clone(), false));
            });
            bench.settle(30, None);
        }
        let (mut up, mut down) = (Samples::default(), Samples::default());
        let at = bench.conversation().split.focused_place();
        let at = at.map_or(bench.chat_center(), |at| (at.x + at.w * 0.5, at.y + 90.));
        for step in 0..RUNS * 200 {
            let back = step / 100 % 2 == 1;
            bench.ctx.input.pointer = Some(at);
            bench.ctx.input.scroll = if back { 60. } else { -60. };
            bench.ctx.input.scroll_notches = true;
            let (elapsed, phases, _) = bench.frame();
            if back { &mut down } else { &mut up }.push(elapsed, phases);
        }
        // As while the edge of the window is dragged.
        bench.conversation().product.prefs["sidebarCollapsed"] = json!(false);
        bench.settle(30, None);
        let mut resize = Samples::default();
        for step in 0..120 {
            let width = 200 + if step < 60 { step } else { 120 - step } * 2;
            bench.conversation().product.prefs["sidebarWidth"] = json!(width);
            let (elapsed, phases, _) = bench.frame();
            resize.push(elapsed, phases);
        }
        results.push(json!({
            "panes": panes,
            "stream_one": report(&one),
            "stream_all": report(&all),
            "scroll_up": report(&up),
            "scroll_down": report(&down),
            "resize": report(&resize),
        }));
    }
    emit("side_by_side", json!(results));
}

/// Compare the same binary, SDK, conversation and stream with only the launcher
/// changed. Alternate which frame draws first to balance cache and clock effects.
#[test]
#[ignore = "paired workflow sidebar measurement"]
fn perf_workflow_launcher() {
    let chunks = stream_chunks();
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-stream");
        let mut samples = [Samples::default(), Samples::default()];
        for round in 0..RUNS {
            let mut pair = [true, false].map(|hidden| {
                let mut app = loaded(&items);
                app.product.workflows.hide_entry = hidden;
                let mut bench = Bench::new(app, true);
                bench.settle(30, None);
                bench.conversation().timeline.set(item(
                    items.len() as u64,
                    usize::MAX / 2,
                    ItemKind::AgentMessage {
                        text: String::new(),
                        streaming: true,
                    },
                ));
                bench.settle(5, None);
                bench
            });
            let id = format!("perf-{}", items.len());
            for (i, chunk) in chunks.iter().take(200).enumerate() {
                let first = (round + i) % 2;
                for at in [first, 1 - first] {
                    let bench = &mut pair[at];
                    bench.conversation().timeline.delta(&id, chunk);
                    let (elapsed, phases, _) = bench.frame();
                    samples[at].push(elapsed, phases);
                }
            }
        }
        let differences: Vec<_> = samples[1]
            .frames
            .iter()
            .zip(&samples[0].frames)
            .map(|(a, b)| a - b)
            .collect();
        results.push(
            json!({"messages":size,"without":report(&samples[0]),"with":report(&samples[1]),
            "paired_median_ms":quantile(&differences,0.5)}),
        );
    }
    emit("workflow_launcher", json!(results));
}
