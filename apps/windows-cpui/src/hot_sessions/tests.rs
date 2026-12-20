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

fn state(items: usize) -> State {
    let mut state = State {
        seq: 37,
        snapshot_seq: 31,
        history_before: Some(9),
        has_more: true,
        ..Default::default()
    };
    for ordinal in 0..items as u64 {
        state.timeline.set(Item {
            id: ordinal.to_string(),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::UserMessage {
                content: vec![ContentBlock::Text {
                    text: format!("Prepared 中文 item {ordinal}"),
                }],
            },
        });
    }
    state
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
                }],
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
                }],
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
