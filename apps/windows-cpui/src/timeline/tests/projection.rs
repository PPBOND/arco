use super::*;

#[test]
fn reopening_rejects_a_prefix_id_moved_past_the_loaded_tail() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, false, "prefix"));
    timeline.set(item(2, false, "tail"));
    for first in [2, 3] {
        let mut page: Vec<_> = (first..=3).map(|at| (at, at.to_string())).collect();
        assert!(timeline.joins(first, true, &page, |(at, id)| (*at, id.as_str())));
        page.last_mut().unwrap().1 = "1".into();
        assert!(!timeline.joins(first, true, &page, |(at, id)| (*at, id.as_str())));
    }
}

#[test]
fn growing_live_snapshots_preserve_the_prefix_but_replacements_reparse() {
    let mut timeline = Timeline::default();
    let first = "第一段 **中文**\n\n```rust\nlet x = ";
    let more = "42;\n```\n\n结尾";
    let whole = format!("{first}{more}");
    timeline.set_live(item(1, true, first));
    let revision = timeline.actions.answer_revision(1);
    timeline.set_live(item(1, true, &whole));
    timeline.set_live(item(1, true, &whole));
    assert_eq!(timeline.actions.answer_revision(1), revision);
    assert_eq!(
        timeline.actions.streaming_text(1, "1"),
        Some(whole.as_str())
    );
    let mut expected = Timeline::default();
    expected.set(item(1, true, &whole));
    let signature = |t: &Timeline| {
        t.rows
            .iter()
            .map(|r| structured_signature(&r.block))
            .collect::<Vec<_>>()
    };
    assert_eq!(signature(&timeline), signature(&expected));
    timeline.set_live(item(1, true, "更正"));
    assert_ne!(timeline.actions.answer_revision(1), revision);
    let mut changed = item(1, true, "更正之后");
    changed.turn_id = Some("other".into());
    timeline.set_live(changed);
    assert!(timeline.projection.same_turn(1, Some("other")));
    timeline.delta("1", "。");
    assert_eq!(timeline.actions.streaming_text(1, "1"), Some("更正之后。"));
    timeline.set_live(item(1, false, "最终内容"));
    assert!(timeline.actions.streaming_text(1, "1").is_none());
    assert_eq!(
        timeline.selection_text(range([1, 0, 0], 0, [1, 0, 0], usize::MAX)),
        "最终内容"
    );
}

#[test]
#[ignore = "paired CPU timing for growing provider snapshots"]
fn perf_growing_snapshots() {
    let snapshots: Vec<_> = (1..=96)
        .map(|n| {
            item(
                1,
                true,
                &"### 小节\n\n- 正文 **加粗** 与 `code`\n\n".repeat(n),
            )
        })
        .collect();
    for incremental in [false, true, true, false] {
        let mut t = Timeline::default();
        let input = snapshots.clone();
        let start = std::time::Instant::now();
        for snapshot in input {
            if incremental {
                t.set_live(snapshot)
            } else {
                t.set(snapshot)
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(
            t.actions
                .streaming_text(1, "1")
                .unwrap()
                .matches("小节")
                .count(),
            96
        );
        println!(
            "incremental={incremental} elapsed={elapsed:?} rows={}",
            t.rows.len()
        );
    }
}

#[test]
fn streamed_blocks_keep_cross_line_markdown_context_before_the_final_snapshot() {
    let mut t = Timeline::default();
    t.set(item(1, true, ""));
    for delta in [
        "**中文\n",
        "second**\n",
        "\n",
        "$$\n",
        "x^2 +\n",
        "y^2\n",
        "$$\n",
        "\n",
    ] {
        t.delta("1", delta);
    }
    assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Paragraph(runs,_) if runs.iter().any(|run| run.bold && run.text.contains("second")))));
    assert!(t.rows.iter().any(
            |r| matches!(r.block.content(),Block::Formula(src) if src.contains("x^2") && src.contains("y^2"))
        ));
    assert!(t.rows.iter().map(|r| r.part).eq(0..t.rows.len()));
}

#[test]
fn final_code_moves_live_runs_and_preserves_only_inspected_fences() {
    use crate::reading::Place;
    let fence = format!("```rust\n{}```", "let x = 1;\n".repeat(21));
    let source = format!("{fence}\n\n{fence}");
    let mut t = Timeline::default();
    t.set_live(item(1, true, &source));
    let part = t
        .rows
        .iter()
        .rfind(|r| matches!(r.block.content(), Block::Highlighted(_)))
        .unwrap()
        .part;
    let runs_at = |timeline: &Timeline, i: usize| {
        let Block::Highlighted(runs) = timeline.rows[i].block.content() else {
            panic!()
        };
        runs.as_ptr()
    };
    let last = runs_at(&t, part);
    t.reading = Some(Place::item(1, part, 3.5));
    t.set_live(item(1, false, &source));
    let folds = t
        .rows
        .iter()
        .filter_map(|row| match row.block.content() {
            Block::CodeFold(n) => Some(*n),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(folds, [9, 0]);
    let new_part = t
        .rows
        .iter()
        .rfind(|r| matches!(r.block.content(), Block::Highlighted(_)))
        .unwrap()
        .part;
    assert_eq!(runs_at(&t, new_part), last);
    assert_eq!(t.code_restore, Some(Place::item(1, new_part, 3.5)));
    assert_eq!(t.code_open.len(), 1);
    assert!(t.code_open.contains(&(1, 1)));
    t.toggle_code(1, new_part + 1);
    assert!(t.code_open.is_empty());
}

#[test]
fn selected_code_survives_worker_handoff_and_corrected_code_is_reparsed() {
    let source = format!("```rust\n{}```\n", "let word = 123;\n".repeat(400));
    let mut t = Timeline::default();
    t.set_live(item(3, true, &source));
    t.set_live(item(3, false, &source));
    let wake = cpui::Waker::new(|| {});
    t.poll_final_messages(&wake);
    let selected = range([3, 333, 0], 4, [3, 333, 0], 8);
    t.track_selection(Some(selected));
    t.set(item(2, false, "earlier"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while t.has_pending_final() {
        assert!(std::time::Instant::now() < deadline);
        t.poll_final_messages(&wake);
        std::thread::yield_now();
    }
    assert!(t.code_open.contains(&(3, 0)));
    assert_eq!(t.selection_text(selected), "word");
    assert_eq!(t.find_part(3, "word", 332), 333);
    t.set_live(item(4, true, &source));
    let corrected = item(4, false, "```text\nlet other = 1;\n```\n");
    t.set_live(corrected);
    assert!(
        t.rows.iter().any(|r| r.ordinal == 4
            && matches!(r.block.content(),
        Block::Highlighted(lines) if lines[0].text == "let other = 1;" && lines[0].role.is_none()))
    );
}

#[test]
fn code_preview_is_plain_until_the_line_is_committed() {
    let mut t = Timeline::default();
    t.set(item(1, true, "```rust\n"));
    t.delta("1", "let text = \"中文\";");
    assert!(matches!(t.rows.back().unwrap().block.content(),
        Block::Highlighted(runs) if runs.len() == 1 && runs[0].role.is_none() && runs[0].text == "let text = \"中文\";"));
    t.delta("1", "\n");
    assert!(t.rows.iter().any(|row| matches!(row.block.content(),
        Block::Highlighted(runs) if runs.iter().any(|run| run.role.is_some_and(|r| r > 0)))));
}

#[test]
fn large_code_clicks_expand_once_and_ignore_cancelled_or_replaced_rows() {
    let source = format!("```rust\n{}```\n", "let x = 42;\n".repeat(400));
    let mut t = Timeline::default();
    t.set(item(1, false, &source));
    let fold = t
        .rows
        .iter()
        .find(|row| matches!(row.block.content(), Block::CodeFold(_)))
        .unwrap()
        .part;
    let wake = cpui::Waker::new(|| {});
    t.click_code(1, fold, wake.clone());
    assert!(t.expanding.is_some());
    t.click_code(1, fold, wake.clone());
    assert!(t.expanding.is_none());
    t.click_code(1, fold, wake.clone());
    t.set(item(1, false, &source.replace("42", "43")));
    assert!(t.expanding.is_none());
    t.click_code(1, fold, wake.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while t.expanding.is_some() {
        assert!(std::time::Instant::now() < deadline);
        t.poll_final_messages(&wake);
        std::thread::yield_now();
    }
    let mut count = 0;
    for row in &t.rows {
        if let Block::Highlighted(runs) = row.block.content() {
            assert_eq!(
                runs.iter().map(|r| r.text.as_str()).collect::<String>(),
                "let x = 43;"
            );
            count += 1;
        }
    }
    assert_eq!(count, 400);
}

#[test]
fn streamed_tables_and_code_rows_render_incrementally_with_copy_and_highlighting() {
    let mut t = Timeline::default();
    t.set(item(1, true, ""));
    for delta in [
        "| one | two |\n",
        "| --- | --- |\n",
        "| **value** | $x$ |\n",
        "\n",
        "```rust\n",
        "let value = 42;\n",
        "```\n",
    ] {
        t.delta("1", delta);
    }
    assert!(
        t.rows
            .iter()
            .any(|r| matches!(r.block.content(),Block::Table(cells,true) if cells.len()==2))
    );
    assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Table(cells,false) if cells[0].iter().any(|r| r.bold) && cells[1].iter().any(|r| r.math))));
    assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::CodeHeader(lang,text) if lang=="rust" && text=="let value = 42;\n")));
    assert!(t.rows.iter().any(|r| matches!(r.block.content(),Block::Highlighted(runs) if runs.iter().any(|run| run.role.is_some_and(|role| role>0)))));
    assert!(
        t.rows
            .iter()
            .any(|r| matches!(r.block.content(), Block::CodeEnd))
    );
}

#[test]
fn prepared_user_markdown_copies_whole_source_and_partial_rendered_utf8() {
    let mut message = item(1, false, "");
    let source = "See [文档](https://example.com) and `代码`";
    message.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: source.into(),
    }]);
    let prepared = prepare_history(&message);
    assert_eq!(prepared.user_spans[0].2.len(), 2);
    let mut timeline = Timeline::default();
    timeline.set_history(message, prepared);
    let copy = |a, b| timeline.selection_text(range([1, 0, 0], a, [1, 0, 0], b));
    assert_eq!(copy(4, "See 文档".len()), "文档");
    assert_eq!(copy("See 文档 and ".len(), usize::MAX), "代码");
    assert_eq!(copy(0, "See 文档 and 代码".len()), source);
}

#[test]
fn prepared_final_preserves_selection_after_a_fold_and_replacement() {
    let source = format!(
        "```text\n{}```\n\nunique target\n\n{}",
        "line\n".repeat(120),
        "body ".repeat(1000)
    );
    let mut timeline = Timeline::default();
    timeline.set(item(1, false, &source));
    let target = timeline.find_part(1, "unique target", 0);
    let selected = range([1, target as u64, 0], 0, [1, target as u64, 0], 13);
    timeline.track_selection(Some(selected));
    let control = timeline
        .rows
        .iter()
        .find(|row| matches!(row.block.content(), Block::CodeFold(_)))
        .unwrap()
        .part;
    timeline.toggle_code(1, control);
    let expanded = timeline.track_selection(Some(selected)).unwrap().unwrap();
    assert_eq!(timeline.selection_text(expanded), "unique target");
    timeline.set_live(item(1, false, &source));
    let waker = cpui::Waker::new(|| {});
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while timeline.has_pending_final() {
        assert!(std::time::Instant::now() < deadline);
        timeline.poll_final_messages(&waker);
        std::thread::yield_now();
    }
    assert!(
        timeline
            .rows
            .iter()
            .any(|row| matches!(row.block.content(), Block::CodeFold(0)))
    );
    assert_eq!(timeline.track_selection(Some(expanded)), None);
    assert_eq!(timeline.selection_text(expanded), "unique target");
}

#[test]
fn live_tool_summary_runs_off_thread_and_keeps_output_during_alignment() {
    use arco_proto::ToolContent;
    let mut timeline = Timeline::default();
    let waker = cpui::Waker::new(|| {});
    let mut call: arco_proto::ToolCall = serde_json::from_value(serde_json::json!({
        "callId":"1", "kind":"execute", "title":"fixture", "status":"completed",
        "content":[], "locations":[], "childThreadIds":[]
    }))
    .unwrap();
    assert!(!defer_tool_summary(&call));
    call.content.push(ToolContent::Diff {
        path: "file".into(),
        old_text: Some("before\n".repeat(1200)),
        new_text: Some("after\n".repeat(1200)),
        unified: None,
    });
    let mut update = item(1, false, "");
    update.kind = ItemKind::ToolCall(call);
    timeline.set_live(update.clone());
    assert!(timeline.has_pending_final());
    timeline.delta("1", "early ");
    timeline.poll_final_messages(&waker);
    timeline.delta("1", "late");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while timeline.has_pending_final() {
        assert!(std::time::Instant::now() < deadline);
        timeline.poll_final_messages(&waker);
        std::thread::yield_now();
    }
    let tool = &timeline.tools["1"];
    assert_eq!(tool.summary(), (1200, 1200));
    assert!(
        matches!(tool.call.content.last(), Some(ToolContent::Text { text }) if text == "early late")
    );
    timeline.set_live(update);
    timeline.poll_final_messages(&waker);
    timeline.set_live(item(1, false, "newer"));
    assert!(!timeline.has_pending_final());
    assert!(timeline.tools.is_empty() && timeline.tool_rows.is_empty());
}

#[test]
fn replacement_routes_deltas_to_the_new_body_and_ignored_deltas_stay_unseen() {
    let mut t = Timeline::default();
    let mut thought = item(1, true, "");
    thought.kind = ItemKind::Reasoning {
        text: "thinking".into(),
        streaming: true,
    };
    t.set_live(thought);
    t.set_live(item(1, true, "first"));
    assert!(t.thoughts.is_empty() && t.thought_rows.is_empty());
    let revision = t.live_revision;
    t.receive("1", " more");
    assert_eq!(t.last_text(), "first more");
    assert_eq!(t.live_revision, revision + 1);
    t.set_live(item(1, false, "final"));
    let revision = t.live_revision;
    t.receive("1", "late");
    t.receive("unknown", "ignored");
    assert_eq!(t.live_revision, revision);
    assert_eq!(t.last_text(), "final");
}

#[test]
fn large_final_messages_keep_the_stream_until_ready_and_discard_stale_results() {
    let mut timeline = Timeline::default();
    let waker = cpui::Waker::new(|| {});
    timeline.set(item(1, true, "still visible"));
    timeline.set_live(item(1, false, &"old ".repeat(2000)));
    timeline.poll_final_messages(&waker);
    assert!(timeline.has_stream("1"));
    timeline.set_live(item(1, false, &"replacement ".repeat(500)));
    timeline.poll_final_messages(&waker);
    timeline.delta("1", "suffix");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while timeline.has_pending_final() {
        assert!(std::time::Instant::now() < deadline);
        timeline.poll_final_messages(&waker);
        std::thread::yield_now();
    }
    assert!(!timeline.has_stream("1"));
    let final_text = timeline.selection_text(range([1, 0, 0], 0, [1, 1, 0], 0));
    assert_eq!(final_text, "replacement ".repeat(500) + "suffix");
    timeline.set_live(item(1, false, &"obsolete ".repeat(750)));
    timeline.poll_final_messages(&waker);
    let newer = item(1, false, "fresh");
    let parsed = prepare_history(&newer);
    timeline.set_history(newer, parsed);
    assert!(!timeline.has_pending_final());
    assert_eq!(
        timeline.selection_text(range([1, 0, 0], 0, [1, 1, 0], 0)),
        "fresh"
    );
}

#[test]
fn prepared_stream_and_interleaved_tail_keep_projection_in_sync_after_reparse() {
    let mut t = Timeline::default();
    let first = item(2, true, "- first\n- next");
    let prepared = prepare_history(&first);
    t.set_history(first, prepared);
    assert!(t.streams_last("2"));
    t.set(item(3, true, "last"));
    t.set(item(1, false, &"older\n\n".repeat(128)));
    assert!(!t.streams_last("2"));
    assert!(t.streams_last("3"));
    let more = "- more\n".repeat(256);
    for (id, text) in [
        ("2", " item\n"),
        ("3", " line\n\n"),
        ("2", more.as_str()),
        ("3", "tail"),
        ("2", "\nparagraph\n\n"),
    ] {
        t.delta(id, text);
        assert_eq!(t.projection.len(), t.rows.len());
        for (at, row) in t.rows.iter().enumerate() {
            assert_eq!(t.projection.position(row.ordinal, row.part), at);
        }
    }
    assert_eq!(t.last_text(), "tail");
}

#[test]
fn long_streams_parse_a_linear_byte_budget_and_preserve_other_item_keys() {
    let mut t = Timeline::default();
    t.set(item(1, false, "older"));
    t.set(item(2, true, ""));
    t.set(item(3, true, ""));
    let line = "paragraph continues across this line 中文\n";
    for _ in 0..3000 {
        t.delta("2", line);
    }
    t.delta("2", "\n");
    let parsed = t.streaming["2"].parsed_bytes;
    assert!(parsed <= line.len() * 3000 * 5, "parsed {parsed} bytes");
    t.delta("3", "other");
    assert!(matches!(&t.rows[0].block, Block::Paragraph(..)));
    assert_eq!(t.last_text(), "other");
    assert!(t.rows.iter().map(|r| (r.ordinal, r.part)).is_sorted());
}

#[test]
fn a_heading_before_a_table_does_not_change_its_header_or_drop_following_blocks() {
    for following in ["unique-cell\n", "# Next | Section\n", "> quote | text\n"] {
        let mut t = Timeline::default();
        t.set(item(1, true, ""));
        t.delta("1", "# Heading\n| A | B |\n| --- | --- |\n");
        for _ in 0..20 {
            t.delta("1", "| bar | baz |\n");
        }
        assert!(t.streaming["1"].table.is_some());
        t.delta("1", following);
        t.delta("1", "\n");
        let expected = if following == "unique-cell\n" {
            "unique-cell"
        } else if following.starts_with('#') {
            "Next | Section"
        } else {
            "quote | text"
        };
        assert!(
            t.rows.iter().any(|row| match row.block.content() {
                Block::Table(cells, false) =>
                    cells.iter().flatten().any(|run| run.text == expected),
                Block::Paragraph(runs, _) if following != "unique-cell\n" =>
                    runs.iter().any(|run| run.text == expected),
                _ => false,
            }),
            "lost {following:?}"
        );
        assert!(
            !t.rows.iter().any(
                |row| matches!(row.block.content(),Block::Live(text) if text.contains(expected))
            )
        );
    }
}

#[test]
fn copying_an_incomplete_code_line_includes_it_once_and_excludes_the_closing_fence() {
    let mut t = Timeline::default();
    t.set(item(1, true, "```rust\n"));
    t.delta("1", "let val");
    t.delta("1", "ue = 42;");
    assert!(matches!(&t.rows[0].block,Block::CodeHeader(_,text) if text=="let value = 42;"));
    t.delta("1", "\n`");
    t.delta("1", "``");
    assert!(matches!(&t.rows[0].block,Block::CodeHeader(_,text) if text=="let value = 42;\n"));
    t.delta("1", "\n");
    assert!(matches!(&t.rows[0].block,Block::CodeHeader(_,text) if text=="let value = 42;\n"));
}

#[test]
fn code_copy_restores_a_false_fence_and_joins_unfinished_utf8_fragments() {
    let mut t = Timeline::default();
    t.set(item(1, true, "```text\n```"));
    t.delta("1", "literal\n");
    let prefix = "x".repeat(4095);
    t.delta("1", &prefix);
    t.delta("1", "中");
    let expected = format!("```literal\n{prefix}中");
    assert!(matches!(&t.rows[0].block, Block::CodeHeader(_, text) if text == &expected));
    let selected = range([1, 1, 0], 0, [1, 3, 0], usize::MAX);
    assert_eq!(t.selection_text(selected), expected);
}

#[test]
fn a_completed_table_cannot_capture_later_prose_with_a_pipe() {
    let mut t = Timeline::default();
    t.set(item(1, true, "| A | B |\n| - | - |\n# End\n"));
    t.delta("1", &format!("{}\n", "prose ".repeat(30)));
    t.delta("1", "outside | prose\n\n");
    assert!(t.rows.iter().any(|row| matches!(row.block.content(),Block::Paragraph(runs,_) if runs.iter().any(|run| run.text.contains("outside | prose")))));
    assert!(!t.rows.iter().any(|row| matches!(row.block.content(),Block::Table(cells,false) if cells.iter().flatten().any(|run| run.text.contains("outside")))));
}

#[test]
fn streamed_table_image_previews_keep_the_body_row_and_following_rows() {
    let mut t = Timeline::default();
    t.set(item(1, true, "| A | B |\n| --- | --- |\n"));
    for _ in 0..20 {
        t.delta("1", "| bar | baz |\n");
    }
    t.delta("1", "| left ![art](a.png) right | next |\n");
    assert!(t.streaming["1"].table.is_some());
    t.delta("1", "| last | row |\n");
    assert!(t.rows.iter().any(|row|matches!(row.block.content(),Block::Table(cells,false) if cells[0].iter().map(|run|run.text.as_str()).collect::<String>()=="left art right")));
    assert!(
        t.rows
            .iter()
            .any(|row| matches!(row.block.content(),Block::InlineImage {path,..} if path=="a.png"))
    );
    assert!(t.rows.iter().any(|row|matches!(row.block.content(),Block::Table(cells,false) if cells[0].iter().any(|run|run.text=="last"))));
}

#[test]
fn tool_updates_and_history_pages_keep_one_ordered_metadata_row() {
    let mut timeline = Timeline::default();
    for ordinal in (0..1000).rev().chain(0..1000) {
        let mut item = item(ordinal, false, "");
        item.kind = ItemKind::ToolCall(serde_json::from_value(serde_json::json!({"callId":ordinal.to_string(),"kind":"execute","title":"fixture","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap());
        timeline.set(item);
    }
    assert_eq!(timeline.tools.len(), 1000);
    assert_eq!(timeline.tool_rows.len(), 1000);
    assert!(
        timeline
            .tool_rows
            .iter()
            .map(|(ordinal, _)| *ordinal)
            .eq(0..1000)
    );
    timeline.delta("999", "new output\n");
    assert!(
        matches!(&timeline.tools["999"].call.content[0],arco_proto::ToolContent::Text{text} if text=="new output\n")
    );
}
