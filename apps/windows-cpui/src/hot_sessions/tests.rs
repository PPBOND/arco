use super::*;
use crate::document::{Block, Picture};
use arco_proto::{ContentBlock, Item, ItemKind};
use std::{cell::RefCell, rc::Rc};

impl Cache {
    pub(crate) fn set_benchmark_limits(&mut self, mib: usize, seconds: u64) {
        assert!(self.entries.is_empty());
        self.limits.bytes = mib * 1024 * 1024;
        self.limits.ttl = Some(Duration::from_secs(seconds));
    }
}

fn message(ordinal: u64) -> Item {
    Item {
        id: ordinal.to_string(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::user(vec![ContentBlock::Text {
            text: format!("Prepared 中文 item {ordinal}"),
        }]),
    }
}

fn state(items: usize) -> State {
    let mut state = State {
        seq: 37,
        snapshot_seq: 31,
        history_before: Some(9),
        has_more: true,
        ..Default::default()
    };
    for ordinal in 0..items as u64 {
        state.timeline.set(message(ordinal));
    }
    state
}

#[test]
fn an_inactive_edit_outside_the_reopened_page_cannot_leave_a_stale_prefix() {
    use arco_proto::rpc::{ServerEvent, ThreadItemsResult, ThreadOpenResult};

    let mut app = crate::render_tests::conversation_fixture();
    let thread = app.product.thread.clone().unwrap();
    app.restore_session(State {
        history_before: Some(0),
        has_more: false,
        ..state(51)
    });
    app.open("other".into());
    let mut edited = message(0);
    edited.kind = ItemKind::user(vec![ContentBlock::Text {
        text: "edited".into(),
    }]);
    app.deliver(crate::Update::event(ServerEvent::Thread {
        thread_id: thread.id.clone(),
        seq: 38,
        event: ThreadEvent::ItemUpdated {
            item: edited.clone(),
        },
    }));
    app.open(thread.id.clone());
    assert!(app.opening && !app.snapshot_ready);
    assert_eq!(app.timeline.item_count(), 51);
    let page = ThreadOpenResult {
        thread,
        items: (1..=50).map(message).collect(),
        pending_requests: vec![],
        has_more: true,
        seq: 38,
        options: vec![],
        commands: vec![],
        usage: Default::default(),
        queue: vec![],
    };
    app.begin_history_open(app.generation, page);
    app.retain_current_session();
    assert!(app.recent.ids().next().is_none(), "open still in progress");
    app.finish_history_for_test();
    assert_eq!((app.history_before, app.has_more), (Some(1), true));
    assert_eq!(app.timeline.ordinal("0"), None);
    app.begin_history_earlier(
        app.generation,
        ThreadItemsResult {
            seq: None,
            items: vec![edited],
            has_more: false,
        },
    );
    app.retain_current_session();
    assert!(
        app.recent.ids().next().is_none(),
        "earlier still in progress"
    );
    app.finish_history_for_test();
    assert!(matches!(&app.timeline.rows[0].block, Block::User(text) if text == "edited"));
    let id = app.selected.clone();
    app.open("other".into());
    app.open(id);
    assert!(app.snapshot_ready && !app.opening);
    assert_eq!((app.history_before, app.has_more), (Some(0), false));
    assert!(matches!(&app.timeline.rows[0].block, Block::User(text) if text == "edited"));
}

#[test]
fn idle_round_trip_moves_prepared_rows_and_image_identity_without_repreparing() {
    let now = Instant::now();
    let mut cache = Cache::default();
    let image = Rc::new(RefCell::new(Picture::Still(
        cpui::Bitmap::from_rgba(1, 1, vec![0; 4]).unwrap(),
    )));
    let mut a = state(1);
    a.timeline.rows.push_back(crate::timeline::Row {
        ordinal: 8,
        part: 0,
        block: Block::Image(image.clone()),
    });
    a.tool_disclosures.insert(
        "tool".into(),
        Disclosure {
            expanded: true,
            raw: true,
        },
    );
    assert!(cache.put("A".into(), a, now).is_empty());
    assert!(cache.put("B".into(), state(1), now).is_empty());
    let (a, evicted) = cache.take("A", now + Duration::from_secs(1));
    assert!(evicted.is_empty());
    let a = a.unwrap();
    assert_eq!(
        (a.seq, a.snapshot_seq, a.history_before, a.has_more),
        (37, 31, Some(9), true)
    );
    let Block::Image(restored) = &a.timeline.rows[1].block else {
        panic!("prepared image was replaced")
    };
    assert!(Rc::ptr_eq(restored, &image));
    assert_eq!(Rc::strong_count(&image), 2);
    assert!(a.tool_disclosures["tool"].expanded);
    assert!(a.tool_disclosures["tool"].raw);
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
    assert!(a.dirty.is_none());
}

#[test]
fn inactive_lru_and_exact_ttl_expire_without_background_event_renewal() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.limits.count = 3;
    cache.limits.ttl = Some(Duration::from_secs(30));
    for (index, id) in ["A", "B", "C"].into_iter().enumerate() {
        assert!(
            cache
                .put(id.into(), state(1), now + Duration::from_secs(index as u64))
                .is_empty()
        );
    }
    assert_eq!(cache.put("D".into(), state(1), now), ["A"]);
    let expiry = cache.next_expiry();
    assert!(
        cache
            .event(
                "B",
                38,
                ThreadEvent::Usage {
                    usage: Default::default()
                }
            )
            .is_empty()
    );
    assert_eq!(cache.next_expiry(), expiry);
    let (missing, expired) = cache.take("D", now + Duration::from_secs(30));
    assert!(missing.is_none());
    assert_eq!(expired, ["D"]);
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["B", "C"]);
    let b = cache.take("B", now + Duration::from_secs(30)).0.unwrap();
    assert!(
        cache
            .put("B".into(), b, now + Duration::from_secs(30))
            .is_empty()
    );
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["C", "B"]);
    assert_eq!(cache.clear(), ["C", "B"]);
    assert_eq!(cache.next_expiry(), None);
}

#[test]
fn normal_rotation_retains_full_pages_after_a_minute_and_expires_at_ten() {
    let now = Instant::now();
    let mut cache = Cache::default();
    for id in ["a", "b", "c", "d", "e"] {
        let mut snapshot = state(250);
        snapshot.seq = snapshot.snapshot_seq;
        assert!(cache.put(id.into(), snapshot, now).is_empty());
    }
    assert!(cache.expire(now + Duration::from_secs(599)).is_empty());
    assert_eq!(cache.entries.len(), 5);
    assert!(cache.entries.iter().all(|e| e.items == 250));
    assert_eq!(cache.expire(now + Duration::from_secs(600)).len(), 5);
}

#[test]
fn item_pressure_trims_older_pages_without_losing_subscriptions() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.limits.items = 600;
    for id in ["a", "b", "c", "d", "e"] {
        let mut snapshot = state(250);
        snapshot.seq = snapshot.snapshot_seq;
        assert!(cache.put(id.into(), snapshot, now).is_empty());
    }
    assert_eq!(cache.ids().count(), 5);
    assert!(cache.entries.iter().map(|e| e.items).sum::<usize>() <= 600);
    assert!(cache.entries.iter().map(Entry::bytes).sum::<usize>() <= cache.limits.bytes);
    let a = cache.take("a", now).0.unwrap();
    assert_eq!(a.history_before, Some(200));
    assert_eq!(a.timeline.item_count(), 50);
    assert!(a.has_more);
    assert!(a.dirty.is_none());
}

#[test]
fn aggregate_item_and_row_budgets_evict_oldest_and_reject_oversized_entries() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.limits.items = 3;
    assert!(cache.put("A".into(), state(2), now).is_empty());
    assert_eq!(cache.put("B".into(), state(2), now), ["A"]);
    assert_eq!(cache.put("large".into(), state(4), now), ["large"]);
    cache.limits.rows = 1;
    assert_eq!(cache.put("wide".into(), state(2), now), ["wide"]);
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
}

#[test]
fn content_events_dirty_without_parsing_and_metadata_updates_never_clear_the_reason() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.put("A".into(), state(1), now);
    cache.event(
        "A",
        38,
        ThreadEvent::TextDelta {
            item_id: "0".into(),
            delta: "append **not parsed while inactive**".into(),
        },
    );
    cache.event(
        "A",
        39,
        ThreadEvent::Queue {
            messages: vec![QueuedMessage {
                id: "queued".into(),
                content: vec![ContentBlock::Text {
                    text: "retained queue".into(),
                }]
                .into(),
            }],
        },
    );
    let a = cache.take("A", now).0.unwrap();
    assert_eq!(a.seq, 39);
    assert_eq!(a.dirty, Some(DirtyReason::ContentChanged));
    assert_eq!(a.queue[0].id, "queued");
    assert!(
        matches!(&a.timeline.rows[0].block, Block::User(text) if text == "Prepared 中文 item 0")
    );
    assert_eq!(a.timeline.item_count(), 1);
}

#[test]
fn duplicate_events_and_other_sessions_cannot_dirty_or_overwrite_a_cached_snapshot() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.put("A".into(), state(1), now);
    cache.event(
        "A",
        37,
        ThreadEvent::TextDelta {
            item_id: "0".into(),
            delta: "duplicate".into(),
        },
    );
    cache.event(
        "B",
        90,
        ThreadEvent::TextDelta {
            item_id: "0".into(),
            delta: "other thread".into(),
        },
    );
    let a = cache.take("A", now).0.unwrap();
    assert!(a.dirty.is_none());
    assert_eq!(a.seq, 37);
    cache.put("A".into(), a, now);
    cache.event(
        "A",
        40,
        ThreadEvent::Usage {
            usage: Default::default(),
        },
    );
    cache.mark_all_dirty(DirtyReason::Resync);
    let a = cache.take("A", now).0.unwrap();
    assert_eq!(a.dirty, Some(DirtyReason::SequenceGap));
    assert_eq!(a.seq, 40);
}

#[test]
fn shared_inactive_items_advance_once_and_keep_the_first_dirty_reason() {
    use crate::{Conversation, Update};
    use arco_proto::rpc::ServerEvent;
    use std::sync::Arc;

    let mut app = Conversation::default();
    let disconnected = Some(DirtyReason::Disconnected);
    for added in [true, false] {
        for (seq, prior, expected) in [
            (36, None, None),
            (37, None, None),
            (38, None, Some(DirtyReason::ContentChanged)),
            (40, None, Some(DirtyReason::SequenceGap)),
            (40, disconnected, disconnected),
        ] {
            let mut saved = state(1);
            saved.dirty = prior;
            app.recent.put("A".into(), saved, Instant::now());
            let item = Item {
                id: "0".into(),
                ordinal: 0,
                ts: None,
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: "x".repeat(128 * 1024),
                    streaming: true,
                },
            };
            let shared = Arc::new(ServerEvent::Thread {
                thread_id: "A".into(),
                seq,
                event: if added {
                    ThreadEvent::ItemAdded { item }
                } else {
                    ThreadEvent::ItemUpdated { item }
                },
            });
            let before = app.recent.lookups;
            app.deliver(Update::Event(shared.clone()));
            app.deliver(Update::Event(shared.clone()));
            assert_eq!(Arc::strong_count(&shared), 1);
            assert_eq!(app.recent.lookups, before + 2);
            assert_eq!(app.recent.sequence_only, app.recent.lookups);
            let saved = app.recent.remove("A").unwrap();
            assert_eq!((saved.seq, saved.snapshot_seq), (seq.max(37), 31));
            assert_eq!(saved.dirty, expected);
            assert_eq!(saved.timeline.last_text(), "Prepared 中文 item 0");
        }
    }
}

#[test]
fn byte_budget_includes_images_and_growing_metadata_and_returns_subscription_evictions() {
    let now = Instant::now();
    let mut cache = Cache::default();
    assert!(cache.put("A".into(), state(1), now).is_empty());
    cache.limits.bytes = 16 * 1024;
    let result = cache.event(
        "A",
        38,
        ThreadEvent::Queue {
            messages: vec![QueuedMessage {
                id: "large".into(),
                content: vec![ContentBlock::Text {
                    text: "x".repeat(20 * 1024),
                }]
                .into(),
            }],
        },
    );
    assert_eq!(result, ["A"]);
    let mut image = state(0);
    image.timeline.rows.push_back(crate::timeline::Row {
        ordinal: 0,
        part: 0,
        block: Block::Image(Rc::new(RefCell::new(Picture::Still(
            cpui::Bitmap::from_rgba(50, 100, vec![0; 20_000]).unwrap(),
        )))),
    });
    assert_eq!(cache.put("image".into(), image, now), ["image"]);
    assert!(cache.ids().next().is_none());
    assert_eq!(cache.next_expiry(), None);
    for size in [1024, 20 * 1024] {
        let mut encoded = state(0);
        encoded.timeline.rows.push_back(crate::timeline::Row {
            ordinal: 0,
            part: 0,
            block: Block::Image(Rc::new(RefCell::new(Picture::Encoded {
                mime: "image/png".into(),
                data: "A".repeat(size),
            }))),
        });
        let evicted = cache.put("encoded".into(), encoded, now);
        assert_eq!(evicted.is_empty(), size == 1024);
    }
}

#[test]
fn metadata_budget_tracks_status_text_and_invalidated_commands() {
    let app = crate::render_tests::conversation_fixture();
    let mut thread = app.product.thread.clone().unwrap();
    let mut saved = state(0);
    saved.thread = Some(thread.clone());
    saved.commands.push(SlashCommand {
        name: "command".repeat(100),
        description: None,
        input_hint: None,
    });
    let command = saved.commands[0].name.capacity();
    let mut cache = Cache::default();
    let id = thread.id.clone();
    cache.put(id.clone(), saved, Instant::now());
    let before = cache.entries[0].metadata_bytes;
    let hook = String::with_capacity(1024);
    let error = String::with_capacity(256);
    let expected = before + hook.capacity() + error.capacity();
    thread.after_answer = Some(hook);
    thread.last_turn = Some(arco_proto::LastTurn {
        stop_reason: arco_proto::StopReason::Error,
        ended_at: 1,
        error: Some(error),
        for_user: false,
    });
    assert!(
        cache
            .event(&id, 38, ThreadEvent::Summary { thread })
            .is_empty()
    );
    assert_eq!(cache.entries[0].metadata_bytes, expected);
    cache.invalidate_agent("codex");
    assert_eq!(cache.entries[0].metadata_bytes, expected - command);
}

#[test]
fn usage_replacements_match_full_accounting_with_a_waiting_answer() {
    let usage = |capacity| ThreadUsage {
        rate_limits: vec![arco_proto::RateLimit {
            label: "weekly".into(),
            used_percent: 50.,
            resets_at: None,
            detail: Some(String::with_capacity(capacity)),
        }],
        ..Default::default()
    };
    let mut saved = answering(1);
    saved
        .tool_loads
        .insert("tool".into(), ToolLoad::Failed("retry".into()));
    saved.usage = usage(1024);
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["unreadCompleted"] = serde_json::json!({"A": true});
    let cache = &mut app.recent;
    cache.put("A".into(), saved, Instant::now());
    cache.deltas(run("answer", 38, &[" more"]));
    cache.limits.bytes = cache.entries[0].bytes();
    for (seq, usage) in [(39, ThreadUsage::default()), (40, usage(1024))] {
        assert!(
            cache
                .event("A", seq, ThreadEvent::Usage { usage })
                .is_empty()
        );
        let entry = &cache.entries[0];
        assert_eq!(
            entry.state.metadata_bytes(cache.limits.bytes),
            Some(entry.metadata_bytes)
        );
    }
    assert_eq!(cache.entries[0].bytes(), cache.limits.bytes);
    app.deliver(crate::Update::event(arco_proto::rpc::ServerEvent::Thread {
        thread_id: "A".into(),
        seq: 41,
        event: ThreadEvent::Usage { usage: usage(1025) },
    }));
    assert!(app.recent.ids().next().is_none());
    assert_eq!(app.product.prefs["unreadCompleted"]["A"], true);
}

/// The last item is an answer that is still being written.
fn answering(before: usize) -> State {
    let mut state = state(before);
    state.timeline.set(Item {
        id: "answer".into(),
        ordinal: before as u64,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: "Begin".into(),
            streaming: true,
        },
    });
    state
}

fn run(item: &str, first: u64, parts: &[&str]) -> Deltas {
    let mut end = 0;
    Deltas {
        thread: "A".into(),
        item: item.into(),
        first,
        text: parts.concat(),
        ends: parts
            .iter()
            .map(|part| {
                end += part.len();
                end
            })
            .collect(),
    }
}

fn answer(state: &State, ordinal: u64) -> &str {
    let actions = &state.timeline.actions;
    actions.streaming_text(ordinal, "answer").unwrap()
}

#[test]
fn a_merged_run_is_one_lookup_and_its_text_moves_without_being_parsed() {
    let now = Instant::now();
    let parts = ["词 "; 64];
    let shown = [false, true].map(|merged| {
        let mut cache = Cache::default();
        for id in ["B", "C", "A"] {
            assert!(cache.put(id.into(), answering(49), now).is_empty());
        }
        let before = cache.entries[2].bytes();
        let run = run("answer", 38, &parts);
        if merged {
            let text = run.text.as_ptr();
            assert!(cache.deltas(run).is_empty());
            let (_, held) = cache.entries[2].state.tail.as_ref().unwrap();
            assert_eq!(held.as_ptr(), text, "the text was copied");
        } else {
            for (seq, part) in (38..).zip(parts) {
                let event = ThreadEvent::TextDelta {
                    item_id: "answer".into(),
                    delta: part.into(),
                };
                assert!(cache.event("A", seq, event).is_empty());
            }
        }
        assert_eq!(cache.lookups, if merged { 1 } else { 64 });
        let entry = &cache.entries[2];
        assert_eq!(answer(&entry.state, 49), "Begin");
        assert!(entry.state.tail_bytes() >= 64 * parts[0].len());
        assert_eq!(entry.bytes(), before + entry.state.tail_bytes());
        let a = cache.take("A", now).0.unwrap();
        assert_eq!((a.dirty, a.seq, a.snapshot_seq), (None, 101, 31));
        assert_eq!(answer(&a, 49), ["Begin", &parts.concat()].concat());
        a.timeline.last_text()
    });
    assert_eq!(shown[0], shown[1]);
}

#[test]
fn a_run_adds_only_what_is_new_and_a_gap_or_another_item_reads_the_session_again() {
    let now = Instant::now();
    let parts = ["旧", "旧", "中", "🙂"];
    for (item, first, dirty, seq, text) in [
        ("answer", 36, None, 39, "Begin中🙂"),
        ("answer", 34, None, 37, "Begin"),
        ("answer", 39, Some(DirtyReason::SequenceGap), 42, "Begin"),
        ("0", 38, Some(DirtyReason::ContentChanged), 41, "Begin"),
        (
            "unknown",
            38,
            Some(DirtyReason::ContentChanged),
            41,
            "Begin",
        ),
    ] {
        let mut cache = Cache::default();
        cache.put("A".into(), answering(1), now);
        assert!(cache.deltas(run(item, first, &parts)).is_empty());
        let a = cache.take("A", now).0.unwrap();
        assert_eq!((a.dirty, a.seq), (dirty, seq), "{item} {first}");
        assert_eq!(answer(&a, 1), text, "{item} {first}");
    }
}

#[test]
fn a_waiting_tail_is_discarded_on_a_gap_item_change_or_newer_row() {
    let now = Instant::now();
    for (item, seq, reason) in [
        ("answer", 40, DirtyReason::SequenceGap),
        ("0", 39, DirtyReason::ContentChanged),
        ("answer", 39, DirtyReason::ContentChanged),
    ] {
        let mut cache = Cache::default();
        cache.put("A".into(), answering(1), now);
        cache.deltas(run("answer", 38, &[" first"]));
        cache.deltas(run(item, seq, &[" next"]));
        if item == "answer" && seq == 39 {
            cache.entries[0].state.timeline.set(message(2));
        }
        let a = cache.take("A", now).0.unwrap();
        assert_eq!((a.dirty, a.seq), (Some(reason), seq));
        assert!(a.timeline.provisional && a.tail.is_none());
        assert_eq!(answer(&a, 1), "Begin");
    }
}

#[test]
fn waiting_text_is_bounded_and_counts_against_the_byte_budget() {
    let now = Instant::now();
    let half = "x".repeat(TAIL_BYTES / 2);
    let mut cache = Cache::default();
    cache.put("A".into(), answering(1), now);
    cache.deltas(run("answer", 38, &[&half, &half]));
    assert!(cache.entries[0].state.dirty.is_none());
    let bytes = cache.entries[0].bytes();
    cache.deltas(run("answer", 40, &["x"]));
    let entry = &cache.entries[0];
    assert_eq!(entry.state.dirty, Some(DirtyReason::ContentChanged));
    assert_eq!((entry.state.seq, entry.bytes()), (40, bytes));
    let mut a = cache.take("A", now).0.unwrap();
    assert!(a.timeline.provisional && a.tail.is_none());
    assert_eq!(answer(&a, 1), "Begin");
    assert!(!a.timeline.reveal(now));

    let mut cache = Cache::default();
    cache.put("A".into(), answering(1), now);
    cache.limits.bytes = cache.entries[0].bytes() + half.len() / 2;
    assert_eq!(cache.deltas(run("answer", 38, &[&half])), ["A"]);
    assert!(cache.ids().next().is_none());
}

#[test]
fn an_oversized_stream_does_not_evict_other_subscriptions() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.put("B".into(), state(1), now);
    cache.put("A".into(), answering(1), now);
    cache.limits.bytes = cache.entries.iter().map(Entry::bytes).sum();
    let mut delta = run("answer", 38, &["x"]);
    delta.text.reserve(cache.limits.bytes);
    assert_eq!(cache.deltas(delta), ["A"]);
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
}

#[test]
fn plain_cached_text_reaches_the_last_marker_on_open_until_the_byte_limit() {
    let now = Instant::now();
    let line = "切换会话后需要看到最新进度，检查滚动锚点是否保持稳定。\n";
    for bytes in [4095, 4096, 12 * 1024, 16_384, 16_385] {
        let mut cache = Cache::default();
        let mut a = answering(1);
        a.timeline.paced = true;
        let anchor = Place::item(0, 0, 7.);
        a.tail_anchor = Some(anchor);
        cache.put("A".into(), a, now);

        let marker = "\n\nArrived";
        let mut text = line.repeat((bytes - marker.len()) / line.len());
        text.push_str(&"x".repeat(bytes - text.len() - marker.len()));
        text.push_str(marker);
        assert_eq!(text.len(), bytes);
        cache.deltas(run("answer", 38, &[&text]));
        let mut a = cache.take("A", now).0.unwrap();
        assert_eq!(
            (a.seq, a.snapshot_seq, a.tail_anchor),
            (38, 31, Some(anchor))
        );
        assert!(a.tail.is_none());
        assert!(!a.timeline.reveal(now), "{bytes}");
        if bytes == 16_385 {
            assert_eq!(a.dirty, Some(DirtyReason::ContentChanged));
            assert!(a.timeline.provisional);
            assert_eq!(answer(&a, 1), "Begin");
        } else {
            assert!(a.dirty.is_none());
            assert_eq!(answer(&a, 1), format!("Begin{text}"));
            assert_eq!(a.timeline.last_text(), "Arrived");
        }
    }
}

#[test]
fn mixed_cached_deltas_preserve_selection_and_only_live_text_is_paced() {
    let now = Instant::now();
    let mut cache = Cache::default();
    let mut a = answering(1);
    a.timeline.paced = true;
    let selected = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 5,
        },
    };
    a.timeline.track_selection(Some(selected));
    cache.put("A".into(), a, now);
    let body = "进度 mixed text 🙂\n".repeat(220);
    assert!(body.len() > 4096);
    cache.deltas(run("answer", 37, &["old", " 中文", "\n\n"]));
    cache.event(
        "A",
        40,
        ThreadEvent::TextDelta {
            item_id: "answer".into(),
            delta: body.clone(),
        },
    );
    cache.deltas(run("answer", 40, &[&body, "\n", "last"]));
    let mut a = cache.take("A", now).0.unwrap();
    assert_eq!((a.dirty, a.seq, a.snapshot_seq), (None, 42, 31));
    let expected = format!("Begin 中文\n\n{body}\nlast");
    assert_eq!(answer(&a, 1), expected);
    let mapped = a
        .timeline
        .track_selection(Some(selected))
        .unwrap_or(Some(selected))
        .unwrap();
    assert_eq!(a.timeline.selection_text(mapped), "Begin");
    let live = " more text".repeat(32);
    a.timeline.receive("answer", &live);
    assert_eq!(answer(&a, 1), expected);
    assert!(a.timeline.reveal(now));
    assert!((expected.len() + 1..expected.len() + live.len()).contains(&answer(&a, 1).len()));
    a.timeline.settle();
    assert_eq!(answer(&a, 1), format!("{expected}{live}"));
}

#[test]
fn much_waiting_text_is_parsed_over_several_frames_once_the_session_opens() {
    let now = Instant::now();
    let mut cache = Cache::default();
    let mut a = answering(1);
    a.timeline.paced = true;
    cache.put("A".into(), a, now);
    let text = "A line of the answer.\n".repeat(500);
    assert!((4096..TAIL_BYTES).contains(&text.len()));
    cache.deltas(run("answer", 38, &[&text]));
    let mut a = cache.take("A", now).0.unwrap();
    assert_eq!(answer(&a, 1), "Begin", "the switch itself parses nothing");
    assert!(a.timeline.reveal(now));
    assert!(answer(&a, 1).len() < text.len() / 4);
    let mut frame = now;
    for _ in 0..8 {
        frame += Duration::from_millis(16);
        if !a.timeline.reveal(frame) {
            break;
        }
    }
    assert_eq!(answer(&a, 1), ["Begin", &text].concat());
}

#[test]
fn a_long_changed_session_keeps_its_end_unless_something_before_it_is_under_way() {
    let cache = Cache::default();
    let mut long = answering(650);
    assert!(cache.compact(&mut long, None).is_some());
    assert_eq!(long.timeline.item_count(), 50);
    assert_eq!((long.history_before, long.has_more), (Some(601), true));
    assert_eq!(long.dirty, Some(DirtyReason::Resync));
    assert!(long.timeline.provisional && long.timeline.has_stream("answer"));

    let mut long = state(650);
    long.timeline.set(Item {
        id: "3".into(),
        ordinal: 3,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: "Still going".into(),
            streaming: true,
        },
    });
    assert!(cache.compact(&mut long, None).is_none());
}

#[test]
fn aggregate_bytes_and_replacements_keep_only_current_subscription_ids() {
    let now = Instant::now();
    let mut cache = Cache::default();
    cache.put("A".into(), state(1), now);
    let one = cache.entries[0].bytes();
    cache.limits.bytes = one * 2 - 1;
    assert_eq!(cache.put("B".into(), state(1), now), ["A"]);
    let mut b = state(1);
    b.tool_loads.insert("pending".into(), ToolLoad::Loading);
    b.tool_loads
        .insert("failed".into(), ToolLoad::Failed("retry".into()));
    cache.limits.bytes = 8 * 1024 * 1024;
    assert!(
        cache
            .put("B".into(), b, now + Duration::from_secs(30))
            .is_empty()
    );
    assert_eq!(cache.ids().collect::<Vec<_>>(), ["B"]);
    cache.mark_dirty("missing", DirtyReason::Disconnected);
    cache.mark_dirty("B", DirtyReason::Disconnected);
    let b = cache.take("B", now + Duration::from_secs(31)).0.unwrap();
    assert!(!b.tool_loads.contains_key("pending"));
    assert!(matches!(b.tool_loads["failed"], ToolLoad::Failed(_)));
    assert_eq!(b.dirty, Some(DirtyReason::Disconnected));
}
