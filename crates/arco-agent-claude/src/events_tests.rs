use super::*;

fn feed(timeline: &mut Timeline, row: &Value, events: &mut Vec<SessionEvent>) {
    let parent = row["parent_tool_use_id"].as_str();
    timeline.before(row, events);
    match row["type"].as_str() {
        Some("assistant" | "user") => timeline.message(row, parent, events),
        Some("system") => timeline.notice(row, parent, events),
        Some("stream_event") => timeline.stream(row, events),
        _ => panic!("Unexpected fixture row"),
    }
}

fn items(events: Vec<SessionEvent>) -> Vec<ItemDraft> {
    let mut items = Vec::new();
    let mut positions = HashMap::new();
    for event in events {
        if let SessionEvent::Item(item) = event {
            let index = *positions.entry(item.id.clone()).or_insert_with(|| {
                items.push(item.clone());
                items.len() - 1
            });
            items[index] = item;
        }
    }
    items
}

fn opened(id: &str, parent: Option<&str>) -> Value {
    json!({"type":"assistant","uuid":format!("open-{id}"),"parent_tool_use_id":parent,
        "message":{"id":format!("api-{id}"),"content":[{"type":"tool_use","id":id,"name":"Agent","input":{"description":format!("Child {id}")}}]}})
}

fn notice(id: &str, parent: &str, output: &str) -> Value {
    json!({"type":"system","subtype":"hook_progress","uuid":id,"parent_tool_use_id":parent,
        "hook_name":"Fixture hook","hook_event":"PreToolUse","output":output})
}

#[test]
fn deferred_history_matches_eager_final_timeline_including_nested_call_updates() {
    let mut rows = vec![
        json!({"type":"user","uuid":"user","message":{"content":"Keep every child"}}),
        opened("outer", None),
        opened("inner", Some("outer")),
    ];
    for i in 0..32 {
        rows.push(notice(
            &format!("chunk-{i}"),
            "inner",
            &format!("{i}: {}", "中文 and output ".repeat(32)),
        ));
        rows.push(notice(
            "replaced-progress",
            "inner",
            &format!("Current chunk {i}"),
        ));
    }
    rows.extend([
        json!({"type":"assistant","uuid":"child-answer","parent_tool_use_id":"inner","message":{"id":"child-api","content":[{"type":"text","text":"Complete child answer"}]}}),
        json!({"type":"user","uuid":"inner-result","toolUseResult":{"status":"completed","agentId":"child"},"message":{"content":[{"type":"tool_result","tool_use_id":"inner","content":"Inner result"}]}}),
        notice("after-result","inner","Later hook still belongs to the completed child"),
        json!({"type":"user","uuid":"outer-result","toolUseResult":{"status":"completed"},"message":{"content":[{"type":"tool_result","tool_use_id":"outer","content":"Outer result"}]}}),
        json!({"type":"assistant","uuid":"main-answer","message":{"id":"main-api","content":[{"type":"text","text":"Done"}]}}),
    ]);
    let mut eager = Timeline::default();
    let mut deferred = Timeline::for_history();
    let (mut expected, mut actual) = (Vec::new(), Vec::new());
    for row in &rows {
        feed(&mut eager, row, &mut expected);
        feed(&mut deferred, row, &mut actual);
    }
    eager.finish_history_turn(&mut expected);
    deferred.finish_history_turn(&mut actual);
    deferred.finish_history_calls(&mut actual);
    assert_eq!(items(actual), items(expected));
    assert_eq!(deferred.history_materialized, (2, 36));
}

#[test]
fn thousands_of_long_child_chunks_materialize_each_retained_item_once() {
    let mut timeline = Timeline::for_history();
    let mut events = Vec::new();
    feed(&mut timeline, &opened("outer", None), &mut events);
    let text = "中文 preserved output ".repeat(64);
    for i in 0..4096 {
        feed(
            &mut timeline,
            &notice(&format!("chunk-{i}"), "outer", &format!("{i}: {text}")),
            &mut events,
        );
    }
    assert_eq!(
        events.len(),
        1,
        "History should reserve the root position without emitting growing child snapshots"
    );
    assert_eq!(timeline.history_materialized, (0, 0));
    timeline.finish_history_calls(&mut events);
    assert_eq!(timeline.history_materialized, (1, 4096));
    let final_items = items(events);
    let ItemKind::ToolCall(call) = &final_items[0].kind else {
        panic!("Expected the original root call")
    };
    let children = call.output.as_ref().unwrap()["subagentItems"]
        .as_array()
        .unwrap();
    assert_eq!(children.len(), 4096);
    for (i, child) in children.iter().enumerate() {
        assert_eq!(child["id"], format!("chunk-{i}"));
        assert_eq!(
            child["kind"]["text"],
            format!("Fixture hook: {i}: {text}").trim_end()
        );
    }
}

#[test]
fn a_chunked_historical_child_text_keeps_one_snapshot_and_matches_the_complete_message() {
    let mut timeline = Timeline::for_history();
    let mut events = Vec::new();
    feed(&mut timeline, &opened("outer", None), &mut events);
    feed(
        &mut timeline,
        &json!({"type":"stream_event","parent_tool_use_id":"outer","event":{"type":"message_start","message":{"id":"child-api"}}}),
        &mut events,
    );
    feed(
        &mut timeline,
        &json!({"type":"stream_event","parent_tool_use_id":"outer","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}),
        &mut events,
    );
    let chunk = "Preserved 中文 delta. ";
    for _ in 0..4096 {
        feed(
            &mut timeline,
            &json!({"type":"stream_event","parent_tool_use_id":"outer","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":chunk}}}),
            &mut events,
        );
    }
    let ItemKind::AgentMessage { text, .. } = &timeline.calls["outer"].children[0].kind else {
        panic!("Expected the reserved text slot")
    };
    assert!(
        text.is_empty(),
        "Intermediate child snapshots must not repeatedly copy the growing historical stream"
    );
    timeline.finish_history_calls(&mut events);
    assert_eq!(timeline.history_materialized, (1, 1));
    let actual = items(events);
    let mut eager = Timeline::default();
    let mut expected = Vec::new();
    feed(&mut eager, &opened("outer", None), &mut expected);
    feed(
        &mut eager,
        &json!({"type":"assistant","uuid":"child","parent_tool_use_id":"outer","message":{"id":"child-api","content":[{"type":"text","text":chunk.repeat(4096)}]}}),
        &mut expected,
    );
    assert_eq!(actual, items(expected));
}

fn child_stream(parent: &str, event: Value) -> Value {
    json!({"type":"stream_event","parent_tool_use_id":parent,"event":event})
}

fn begin_child_text(timeline: &mut Timeline, parent: &str, events: &mut Vec<SessionEvent>) {
    for event in [
        json!({"type":"message_start","message":{"id":format!("api-text-{parent}")}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
    ] {
        feed(timeline, &child_stream(parent, event), events);
    }
}

fn child_text(parent: &str, text: &str) -> Value {
    child_stream(
        parent,
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
    )
}

/// The text of the only child in each snapshot of its call.
fn shown(events: &[SessionEvent]) -> Vec<(String, String)> {
    let snapshot = |event: &SessionEvent| {
        let SessionEvent::Item(ItemDraft {
            id,
            kind: ItemKind::ToolCall(call),
            ..
        }) = event
        else {
            return None;
        };
        let text = call.output.as_ref()?["subagentItems"][0]["kind"]["text"].as_str()?;
        Some((id.clone(), text.to_owned()))
    };
    events.iter().filter_map(snapshot).collect()
}

#[test]
fn live_child_text_is_copied_in_proportion_to_its_length() {
    let mut timeline = Timeline::default();
    let mut events = Vec::new();
    feed(&mut timeline, &opened("outer", None), &mut events);
    begin_child_text(&mut timeline, "outer", &mut events);
    events.clear();
    let chunk = "Preserved 中文 delta. ";
    let (mut snapshots, mut copied, mut last) = (0, 0, 0);
    for i in 1..=4096 {
        feed(&mut timeline, &child_text("outer", chunk), &mut events);
        for (_, text) in shown(&std::mem::take(&mut events)) {
            assert!(text.len() > last && chunk.repeat(i).starts_with(&text));
            (snapshots, copied, last) = (snapshots + 1, copied + text.len(), text.len());
        }
        let waits = chunk.len() * i - last;
        assert!(
            waits <= 256.max(last / 8),
            "{waits} bytes wait after {last}"
        );
    }
    let whole = chunk.repeat(4096);
    // One snapshot per piece copied 2,048 times the text.
    assert!(snapshots <= 64, "{snapshots} snapshots");
    assert!(copied <= 10 * whole.len(), "{copied} bytes copied");

    feed(
        &mut timeline,
        &child_stream("outer", json!({"type":"content_block_stop","index":0})),
        &mut events,
    );
    assert_eq!(shown(&events), [("outer".to_owned(), whole.clone())]);
    timeline.finish_streams(&mut events);
    let mut complete = Timeline::default();
    let mut expected = Vec::new();
    feed(&mut complete, &opened("outer", None), &mut expected);
    feed(
        &mut complete,
        &json!({"type":"assistant","uuid":"child","parent_tool_use_id":"outer","message":{"id":"api-text-outer","content":[{"type":"text","text":whole}]}}),
        &mut expected,
    );
    assert_eq!(items(events), items(expected));
}

#[test]
fn all_child_text_shows_before_anything_but_more_text() {
    let mut timeline = Timeline::default();
    let mut events = Vec::new();
    for id in ["A", "B"] {
        feed(&mut timeline, &opened(id, None), &mut events);
        begin_child_text(&mut timeline, id, &mut events);
    }
    events.clear();
    for id in ["A", "B"] {
        feed(&mut timeline, &child_text(id, "First"), &mut events);
        assert_eq!(
            shown(&std::mem::take(&mut events)),
            [(id.to_owned(), "First".to_owned())],
            "the first words show at once"
        );
        feed(&mut timeline, &child_text(id, " and more"), &mut events);
        assert!(events.is_empty() && timeline.text_waits());
    }
    timeline.before(
        &json!({"type":"control_request","request_id":"ask"}),
        &mut events,
    );
    let mut all = shown(&events);
    all.sort();
    let whole = |id: &str| (id.to_owned(), "First and more".to_owned());
    assert_eq!(all, [whole("A"), whole("B")]);
    assert!(!timeline.text_waits());
    events.clear();
    timeline.before(&json!({"type":"result"}), &mut events);
    assert!(events.is_empty(), "nothing shows twice");
}

#[test]
fn deep_historical_calls_do_not_rewalk_the_parent_chain() {
    for depth in [128usize, 256] {
        let mut timeline = Timeline::for_history();
        let mut events = Vec::new();
        for i in 0..depth {
            let parent = (i > 0).then(|| format!("call-{}", i - 1));
            feed(
                &mut timeline,
                &opened(&format!("call-{i}"), parent.as_deref()),
                &mut events,
            );
        }
        assert_eq!(timeline.ancestry_visits, 0);
        assert_eq!(events.len(), 1);
        timeline.finish_history_calls(&mut events);
        assert_eq!(timeline.history_materialized, (depth, depth - 1));
        assert_eq!(timeline.ancestry_visits, 0);
        let result = items(events);
        let ItemKind::ToolCall(root) = &result[0].kind else {
            panic!("Expected root")
        };
        let mut output = root.output.as_ref();
        for i in 1..depth {
            let child = &output.unwrap()["subagentItems"][0];
            assert_eq!(child["id"], format!("call-{i}"));
            output = child["kind"].get("output");
        }
    }
    let mut eager = Timeline::default();
    let mut events = Vec::new();
    feed(&mut eager, &opened("root", None), &mut events);
    feed(&mut eager, &opened("child", Some("root")), &mut events);
    assert!(
        eager.ancestry_visits > 0,
        "The counter must observe a real ancestor traversal on the live path"
    );
}

#[test]
fn reparenting_keeps_the_old_branch_snapshot_and_new_grandchild_for_every_ready_order() {
    let rows = [
        opened("A", None),
        opened("B", None),
        opened("C", Some("A")),
        opened("D", Some("C")),
        notice("payload", "D", "Keep the complete grandchild"),
        opened("C", Some("B")),
        notice("after-reparent", "C", "New owner only"),
    ];
    let mut eager = Timeline::default();
    let mut expected = Vec::new();
    for row in &rows {
        feed(&mut eager, row, &mut expected);
    }
    let expected = items(expected);
    for _ in 0..32 {
        let mut historical = Timeline::for_history();
        let mut actual = Vec::new();
        for row in &rows {
            feed(&mut historical, row, &mut actual);
        }
        historical.finish_history_calls(&mut actual);
        assert_eq!(items(actual), expected);
    }
}

#[test]
fn replacing_a_partial_historical_stream_flushes_only_that_parent() {
    let mut timeline = Timeline::for_history();
    let mut events = Vec::new();
    for id in ["A", "B"] {
        feed(&mut timeline, &opened(id, None), &mut events);
    }
    for parent in ["A", "B"] {
        feed(
            &mut timeline,
            &json!({"type":"stream_event","parent_tool_use_id":parent,"event":{"type":"message_start","message":{"id":format!("old-{parent}")}}}),
            &mut events,
        );
        feed(
            &mut timeline,
            &json!({"type":"stream_event","parent_tool_use_id":parent,"event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}),
            &mut events,
        );
        feed(
            &mut timeline,
            &json!({"type":"stream_event","parent_tool_use_id":parent,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":format!("Partial {parent} 中文")}}}),
            &mut events,
        );
    }
    feed(
        &mut timeline,
        &json!({"type":"stream_event","parent_tool_use_id":"A","event":{"type":"message_start","message":{"id":"new-A"}}}),
        &mut events,
    );
    feed(
        &mut timeline,
        &json!({"type":"stream_event","parent_tool_use_id":"B","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" continued"}}}),
        &mut events,
    );
    timeline.finish_history_calls(&mut events);
    let actual = items(events);
    let output = |id: &str| {
        let item = actual.iter().find(|item| item.id == id).unwrap();
        let ItemKind::ToolCall(call) = &item.kind else {
            panic!("Expected call")
        };
        call.output.as_ref().unwrap()["subagentItems"][0]["kind"].clone()
    };
    assert_eq!(
        output("A"),
        json!({"type":"agent_message","text":"Partial A 中文","streaming":false})
    );
    assert_eq!(
        output("B"),
        json!({"type":"agent_message","text":"Partial B 中文 continued","streaming":false})
    );
}

#[test]
fn a_malformed_reparent_cycle_keeps_its_completed_leaf_payload() {
    let mut timeline = Timeline::for_history();
    let mut events = Vec::new();
    for row in [
        opened("B", None),
        opened("A", Some("B")),
        opened("A", None),
        opened("B", Some("A")),
        opened("D", Some("B")),
        notice("payload", "D", "Do not lose this leaf"),
        opened("A", Some("B")),
    ] {
        feed(&mut timeline, &row, &mut events);
    }
    timeline.finish_history_calls(&mut events);
    let items = items(events);
    let b = items.iter().find(|item| item.id == "B").unwrap();
    let ItemKind::ToolCall(b) = &b.kind else {
        panic!("Expected B")
    };
    let d = b.output.as_ref().unwrap()["subagentItems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "D")
        .unwrap();
    assert_eq!(
        d["kind"]["output"]["subagentItems"][0]["kind"]["text"],
        "Fixture hook: Do not lose this leaf"
    );
}
