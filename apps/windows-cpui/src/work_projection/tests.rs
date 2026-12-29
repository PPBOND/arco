use super::*;
use arco_proto::{ContentBlock, StopReason, ToolCall};
use std::collections::{BTreeMap, HashSet};

#[test]
fn visible_rows_follow_insertions_and_height_changes_after_a_jump() {
    let mut p = Projection::default();
    for n in 1..=100 {
        set(&mut p, &user(n, None));
    }
    {
        let rows = p.visible_rows();
        for index in [0, 64, 0, 1, 1, 99] {
            assert_eq!(rows(index).anchor(), (index as u64 + 1, 0));
        }
    }
    set(&mut p, &user(0, None));
    assert_eq!(p.visible_rows()(0).anchor(), (0, 0));
    assert_eq!(p.visible_rows()(1).anchor(), (1, 0));
    p.rows_changed(0, 2);
    assert_eq!(p.visible_rows()(1).anchor(), (0, 1));
}

#[test]
fn retained_metadata_visits_each_node_once_and_stops_at_the_budget_boundary() {
    let mut projection = Projection::default();
    for ordinal in 0..32 {
        projection.set(ordinal, Metadata::new(&agent(ordinal, None)), 1);
    }
    let mut seen = 0;
    assert_eq!(
        projection.records.try_for_each(|_| {
            seen += 1;
            (seen < 3).then_some(())
        }),
        None
    );
    assert_eq!(seen, 3);
    seen = 0;
    assert_eq!(
        projection.records.try_for_each(|_| {
            seen += 1;
            Some(())
        }),
        Some(())
    );
    assert_eq!(seen, 32);
    assert_eq!(projection.cache_bytes(1024), None);
}
#[test]
fn pictures_are_steps_of_the_group_that_shows_them() {
    let image = |n, status| {
        let mut image = tool(n, Some("turn"));
        if let ItemKind::ToolCall(call) = &mut image.kind {
            call.name = Some("imageView".to_owned());
            call.status = status;
        }
        image
    };
    let mut p = Projection::default();
    p.set_running(true);
    for n in [1, 2, 4, 5] {
        set(&mut p, &image(n, ToolStatus::Completed));
    }
    set(&mut p, &tool(3, Some("turn")));
    set(&mut p, &image(6, ToolStatus::InProgress));
    let group = |p: &Projection| match p.at(0).unwrap() {
        Visible::Group { ordinal, stats, .. } => (ordinal, stats.items, stats.images),
        row => panic!("expected a group, got {row:?}"),
    };
    // One row, and the step that still runs.
    assert_eq!(p.len(), 2);
    assert_eq!(group(&p), (1, 5, 4));
    assert_eq!(p.pictures(1).collect::<Vec<_>>(), [5, 4, 2, 1]);
    set(&mut p, &image(6, ToolStatus::Completed));
    assert_eq!(
        p.pictures(1).next(),
        Some(5),
        "the running group's last step"
    );
    p.set_running(false);
    assert_eq!((p.len(), group(&p)), (1, (1, 6, 5)));
    assert_eq!(p.pictures(1).next(), Some(6));

    // A message splits the group, and each part keeps its own.
    set(&mut p, &user(3, None));
    assert_eq!(p.pictures(1).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(p.pictures(4).collect::<Vec<_>>(), [6, 5, 4]);
    set(&mut p, &image(5, ToolStatus::Failed));
    assert_eq!(p.pictures(4).collect::<Vec<_>>(), [6, 4]);
    assert_eq!(p.pictures(9).count(), 0);
}

fn item(n: u64, kind: ItemKind, turn: Option<&str>) -> Item {
    Item {
        id: n.to_string(),
        ordinal: n,
        ts: None,
        turn_id: turn.map(str::to_owned),
        kind,
    }
}
fn agent(n: u64, turn: Option<&str>) -> Item {
    item(
        n,
        ItemKind::AgentMessage {
            text: format!("message {n}"),
            streaming: false,
        },
        turn,
    )
}
#[test]
fn interrupted_output_stays_quiet_when_the_next_turn_starts() {
    let mut p = Projection::default();
    let partial = |n| {
        item(
            n,
            ItemKind::AgentMessage {
                text: "partial".into(),
                streaming: true,
            },
            None,
        )
    };
    set(&mut p, &partial(2));
    p.set_running(true);
    assert!(p.current_output(2));
    p.set_running(false);
    assert!(!p.current_output(2));
    set(&mut p, &user(4, None));
    p.set_running(true);
    assert!(!p.current_output(2));
    set(&mut p, &partial(5));
    set(&mut p, &partial(2));
    assert!(!p.current_output(2));
    assert!(p.current_output(5));
    set(&mut p, &end(6));
    assert!(!p.current_output(5));
}
fn user(n: u64, turn: Option<&str>) -> Item {
    item(
        n,
        ItemKind::user(vec![ContentBlock::Text {
            text: "steer".into(),
        }]),
        turn,
    )
}
fn tool(n: u64, turn: Option<&str>) -> Item {
    item(n,ItemKind::ToolCall(serde_json::from_value::<ToolCall>(serde_json::json!({"callId":n.to_string(),"kind":"execute","title":"fixture","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()),turn)
}
fn end(n: u64) -> Item {
    item(
        n,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage: None,
            duration_ms: None,
        },
        None,
    )
}
fn rows(item: &Item) -> usize {
    match &item.kind {
        ItemKind::TurnEnd { .. } => 1,
        ItemKind::AgentMessage { text, streaming } | ItemKind::Reasoning { text, streaming }
            if !streaming && text.trim().is_empty() =>
        {
            0
        }
        ItemKind::Request(r) if r.resolution.is_none() => 0,
        _ => 1,
    }
}
fn set(p: &mut Projection, item: &Item) {
    p.set(item.ordinal, Metadata::new(item), rows(item));
}
fn reference(items: &BTreeMap<u64, Item>, running: bool) -> (HashSet<u64>, Vec<(u8, u64, usize)>) {
    let mut turns = Vec::new();
    let mut current = Vec::new();
    for item in items.values().filter(|i| !Metadata::new(i).hidden) {
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            if !current.is_empty() {
                turns.push(std::mem::take(&mut current));
            }
        }
        current.push(item);
        if matches!(item.kind, ItemKind::TurnEnd { .. }) {
            turns.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        turns.push(current)
    }
    let mut preambles = HashSet::new();
    for (s, turn) in turns.iter().enumerate() {
        if running
            && s + 1 == turns.len()
            && !turn
                .iter()
                .any(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
        {
            continue;
        }
        let answer=turn.iter().rposition(|i|matches!(&i.kind,ItemKind::AgentMessage{text,streaming:false}if !text.trim().is_empty()));
        let work = turn
            .iter()
            .rposition(|i| matches!(i.kind, ItemKind::ToolCall(_) | ItemKind::Reasoning { .. }));
        for (at, item) in turn.iter().enumerate() {
            if matches!(
                item.kind,
                ItemKind::AgentMessage {
                    streaming: false,
                    ..
                }
            ) && work.is_some_and(|n| at < n)
                && answer.is_some_and(|n| at < n)
            {
                preambles.insert(item.ordinal);
            }
        }
    }
    reference_rows(preambles, items, running)
}

fn reference_rows(
    preambles: HashSet<u64>,
    items: &BTreeMap<u64, Item>,
    running: bool,
) -> (HashSet<u64>, Vec<(u8, u64, usize)>) {
    let fold = |item: &Item| Metadata::new(item).base || preambles.contains(&item.ordinal);
    let mut groups = Vec::<(bool, Vec<&Item>)>::new();
    for item in items.values().filter(|i| !Metadata::new(i).hidden) {
        let work = fold(item);
        if work && groups.last().is_some_and(|g| g.0) {
            groups.last_mut().unwrap().1.push(item)
        } else {
            groups.push((work, vec![item]))
        }
    }
    let mut keys = Vec::new();
    let mut folded = HashSet::new();
    for (index, (work, members)) in groups.iter().enumerate() {
        if *work {
            folded.extend(members.iter().map(|i| i.ordinal));
        }
        let header = *work
            && (members.len() > 1 || matches!(members[0].kind, ItemKind::AgentMessage { .. }));
        let turn = members
            .last()
            .unwrap()
            .turn_id
            .as_deref()
            .filter(|s| !s.is_empty());
        let live = running
            && *work
            && groups[index + 1..].iter().all(|(work, items)| {
                !*work
                    && items.len() == 1
                    && matches!(items[0].kind, ItemKind::UserMessage { .. })
                    && turn.is_some()
                    && turn == items[0].turn_id.as_deref()
            });
        if header {
            keys.push((1, members[0].ordinal, 0));
            if live {
                let last = members.last().unwrap();
                for part in 0..rows(last) {
                    keys.push((2, last.ordinal, part))
                }
            }
        } else {
            for item in members {
                for part in 0..rows(item) {
                    keys.push((2, item.ordinal, part))
                }
            }
        }
    }
    (folded, keys)
}
fn check(p: &Projection, items: &BTreeMap<u64, Item>, running: bool) {
    let (folded, keys) = reference(items, running);
    for &ordinal in items.keys() {
        assert_eq!(
            p.records.get(ordinal).unwrap().folded,
            folded.contains(&ordinal),
            "fold mismatch at {ordinal}"
        );
    }
    let actual: Vec<_> = (0..p.len()).map(|row| p.at(row).unwrap().key()).collect();
    assert_eq!(actual, keys);
}
#[test]
fn appends_and_reverse_history_pages_match_the_shipping_turn_and_group_rules() {
    let mut source = Vec::new();
    for turn in 0..20 {
        let n = turn * 10;
        let id = format!("turn{turn}");
        source.extend([
            user(n, Some(&id)),
            agent(n + 1, Some(&id)),
            tool(n + 2, Some(&id)),
            user(n + 3, Some(&id)),
            agent(n + 4, Some(&id)),
            tool(n + 5, Some(&id)),
            agent(n + 6, Some(&id)),
            end(n + 7),
        ]);
    }
    for running in [false, true] {
        for reverse in [false, true] {
            let mut p = Projection::default();
            p.set_running(running);
            let mut map = BTreeMap::new();
            let order: Vec<_> = if reverse {
                source.iter().rev().collect()
            } else {
                source.iter().collect()
            };
            for item in order {
                set(&mut p, item);
                map.insert(item.ordinal, item.clone());
                check(&p, &map, running);
            }
        }
    }
}
#[test]
fn prepending_long_same_turn_history_revisits_only_new_candidate_intervals() {
    let mut p = Projection::default();
    let mut map = BTreeMap::new();
    for page in (0..60).rev() {
        for ordinal in page * 500..(page + 1) * 500 {
            let item = if ordinal % 100 == 0 {
                user(ordinal, Some("shared"))
            } else if ordinal % 3 == 0 {
                agent(ordinal, Some("shared"))
            } else {
                tool(ordinal, Some("shared"))
            };
            set(&mut p, &item);
            map.insert(ordinal, item);
        }
    }
    check(&p, &map, false);
    assert!(
        p.reclassified < 30000 * 8,
        "{} candidate visits",
        p.reclassified
    );
    // Each of the 300 prompts retains its own last reply plus at most two
    // collapsed work groups. No expansion proportional to the 30,000 items.
    for start in (0..30_000).step_by(100) {
        let last = (start + 1..start + 100).rev().find(|n| n % 3 == 0).unwrap();
        assert!(
            p.visible(last),
            "last reply after prompt {start} disappeared"
        );
    }
    assert!(p.len() <= 4 * 300, "work groups fragmented: {}", p.len());
}
#[test]
fn live_steps_and_same_turn_steers_do_not_hide_the_current_work() {
    let mut p = Projection::default();
    p.set_running(true);
    let mut map = BTreeMap::new();
    for item in [
        user(1, Some("t")),
        tool(2, Some("t")),
        tool(3, Some("t")),
        user(4, Some("t")),
        user(5, Some("t")),
    ] {
        set(&mut p, &item);
        map.insert(item.ordinal, item);
    }
    check(&p, &map, true);
    assert!(p.visible(3));
    assert!(!p.visible(2));
    let outside = user(6, None);
    set(&mut p, &outside);
    map.insert(6, outside);
    check(&p, &map, true);
    assert!(!p.visible(3));
    p.set_running(false);
    check(&p, &map, false);
}
#[test]
fn group_expansion_ranks_rows_without_materializing_a_second_document() {
    let mut p = Projection::default();
    for n in 1..=3 {
        set(&mut p, &tool(n, None));
    }
    assert_eq!(p.len(), 1);
    assert!(!p.visible(2));
    p.expand(2);
    p.rows_changed(2, 30000);
    assert_eq!(p.len(), 30003);
    for row in [0, 1, 2, 1024, 30001, 30002] {
        let visible = p.at(row).unwrap();
        let (n, part) = visible.anchor();
        assert_eq!(p.position(n, part), row);
    }
    assert!(p.visible(2));
    p.toggle(1);
    assert_eq!(p.len(), 1);
    assert_eq!(p.position(2, 20000), 0);
}
#[test]
fn notice_levels_child_tools_and_pending_requests_remain_group_exceptions() {
    let mut p = Projection::default();
    let mut map = BTreeMap::new();
    let mut child = tool(5, None);
    if let ItemKind::ToolCall(c) = &mut child.kind {
        c.child_thread_ids.push("child".into());
    }
    let request:arco_proto::InteractionRequest=serde_json::from_value(serde_json::json!({"requestId":"request","title":"Approve","detail":null,"body":{"type":"permission","options":[]},"resolution":null})).unwrap();
    for item in [
        tool(1, None),
        item(
            2,
            ItemKind::Notice {
                level: NoticeLevel::Info,
                text: "info".into(),
                detail: None,
            },
            None,
        ),
        item(
            3,
            ItemKind::Notice {
                level: NoticeLevel::Warning,
                text: "real warning".into(),
                detail: None,
            },
            None,
        ),
        tool(4, None),
        child,
        item(6, ItemKind::Request(request.clone()), None),
        tool(7, None),
        item(
            8,
            ItemKind::Notice {
                level: NoticeLevel::Warning,
                text: "Under-development features enabled: fixture".into(),
                detail: None,
            },
            None,
        ),
        item(
            9,
            ItemKind::Notice {
                level: NoticeLevel::Error,
                text: "error".into(),
                detail: None,
            },
            None,
        ),
    ] {
        set(&mut p, &item);
        map.insert(item.ordinal, item);
    }
    assert_notice_visibility(p, map, request)
}

fn assert_notice_visibility(
    mut p: crate::work_projection::Projection,
    mut map: std::collections::BTreeMap<u64, arco_proto::Item>,
    mut request: arco_proto::InteractionRequest,
) {
    check(&p, &map, false);
    assert!(p.visible(3) && p.visible(5) && p.visible(9));
    request.resolution = Some(arco_proto::RequestResolution::Cancelled);
    let resolved = item(6, ItemKind::Request(request), None);
    set(&mut p, &resolved);
    map.insert(6, resolved);
    check(&p, &map, false);
    assert!(matches!(
        p.at(p.position(6, 0)),
        Some(Visible::Group { ordinal: 6, .. })
    ));
}
#[test]
fn empty_completed_text_and_docked_approvals_do_not_split_visible_work() {
    let mut p = Projection::default();
    p.set_running(true);
    let mut map = BTreeMap::new();
    let pending=item(2,ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":"r","title":"Approve","body":{"type":"permission","options":[]},"resolution":null})).unwrap()),None);
    for item in [
        tool(1, None),
        pending,
        tool(3, None),
        item(
            4,
            ItemKind::AgentMessage {
                text: " ".into(),
                streaming: false,
            },
            None,
        ),
    ] {
        set(&mut p, &item);
        map.insert(item.ordinal, item);
    }
    check(&p, &map, true);
    assert_eq!(p.len(), 2);
    assert!(p.visible(3));
    assert!(!p.visible(2) && !p.visible(4));
    let mut p = Projection::default();
    let mut map = BTreeMap::new();
    for item in [
        agent(1, None),
        item(
            2,
            ItemKind::Reasoning {
                text: " ".into(),
                streaming: false,
            },
            None,
        ),
        agent(3, None),
    ] {
        set(&mut p, &item);
        map.insert(item.ordinal, item);
    }
    check(&p, &map, false);
    assert!(!p.records.get(1).unwrap().folded);
    p.text_delta(2, "late detail", 1);
    assert!(!p.records.get(2).unwrap().hidden);
    p.expand(2);
    assert!(p.visible(2));
    assert!(p.records.get(1).unwrap().folded);
}
#[test]
fn answered_async_questions_do_not_split_or_count_as_steps() {
    use arco_proto::{InteractionRequest, RequestBody, RequestResolution};
    for inline in [false, true] {
        let mut timeline = crate::timeline::Timeline::default();
        timeline.inline_requests = inline;
        let question = |resolution| {
            ItemKind::Request(InteractionRequest {
                request_id: format!("{}ask", arco_agent_api::CODEX_ASYNC_QUESTION),
                call_id: None,
                title: "Choose".into(),
                detail: None,
                body: RequestBody::Questions { questions: vec![] },
                resolution,
            })
        };
        timeline.set(tool(1, None));
        timeline.set(item(2, question(None), None));
        timeline.set(tool(3, None));
        assert_eq!(timeline.projection.visible(2), inline);
        let answered = RequestResolution::Answered {
            answers: BTreeMap::from([("0".into(), vec!["yes".into()])]),
        };
        timeline.set(item(2, question(Some(answered)), None));
        let p = &timeline.projection;
        assert!(p.contains(2) && !p.visible(2));
        assert_eq!(p.len(), 1);
        assert!(matches!(p.at(0), Some(Visible::Group { stats, .. }) if stats.items == 2));
    }
}

#[test]
fn a_link_definition_alone_cannot_replace_the_last_readable_answer() {
    let mut timeline = crate::timeline::Timeline::default();
    timeline.set(agent(1, None));
    timeline.set(tool(2, None));
    timeline.set(agent(3, None));
    assert!(timeline.projection.is_preamble(1));
    timeline.set(item(
        3,
        ItemKind::AgentMessage {
            text: "[ref]: https://example.org".into(),
            streaming: false,
        },
        None,
    ));
    assert!(!timeline.rows.iter().any(|row| row.ordinal == 3));
    assert!(timeline.projection.visible(1));
    assert!(!timeline.projection.is_preamble(1));
}

#[test]
fn hiding_a_group_endpoint_normalizes_live_identity_across_ordinal_gaps() {
    let mut p = Projection::default();
    p.set_running(true);
    for n in [10, 30, 50] {
        set(&mut p, &tool(n, Some("turn")));
    }
    let blank = item(
        50,
        ItemKind::AgentMessage {
            text: " ".into(),
            streaming: false,
        },
        Some("turn"),
    );
    set(&mut p, &blank);
    assert!(matches!(p.at(0), Some(Visible::Group { live: true, .. })));
    assert!(p.visible(30));
    assert!(!p.visible(50));
    let blank = item(
        10,
        ItemKind::Reasoning {
            text: "".into(),
            streaming: false,
        },
        Some("turn"),
    );
    set(&mut p, &blank);
    assert_eq!(p.len(), 1);
    assert!(matches!(p.at(0), Some(Visible::Item { ordinal: 30, .. })));
}
#[test]
fn moving_the_first_steer_does_not_rescan_an_unchanged_older_prefix() {
    let mut p = Projection::default();
    let n = 3000;
    for ordinal in 1..=n {
        set(&mut p, &agent(ordinal, None));
    }
    set(&mut p, &tool(n + 1, None));
    let before = p.reclassified;
    for ordinal in (n + 2..=2 * n).rev() {
        set(&mut p, &user(ordinal, Some("shared")));
    }
    assert!(
        p.reclassified - before < 4 * n as usize,
        "{} extra visits",
        p.reclassified - before
    );
}
#[test]
fn late_stream_snapshots_and_maximum_ordinal_end_close_the_right_turn() {
    let mut p = Projection::default();
    p.set_running(true);
    let mut map = BTreeMap::new();
    for item in [
        user(0, None),
        agent(1, None),
        tool(2, None),
        agent(3, None),
        end(u64::MAX),
    ] {
        set(&mut p, &item);
        map.insert(item.ordinal, item);
    }
    check(&p, &map, true);
    assert!(p.records.get(1).unwrap().folded);
    let streaming = item(
        1,
        ItemKind::AgentMessage {
            text: "still emitting".into(),
            streaming: true,
        },
        None,
    );
    set(&mut p, &streaming);
    map.insert(1, streaming);
    check(&p, &map, true);
    assert!(!p.records.get(1).unwrap().folded);
}
