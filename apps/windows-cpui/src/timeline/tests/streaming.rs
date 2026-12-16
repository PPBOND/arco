use super::*;

#[test]
fn long_streamed_lists_keep_numbering_and_nested_context_with_a_linear_parse_budget() {
    let mut source = String::from("100. First ordered\n");
    for _ in 0..2500 {
        source.push_str("     continuation 中文 remains in this ordered item\n");
    }
    source.push_str("\n101. Second ordered\n     - Nested bullet\n       - Deep bullet\n\nOutside after list\n\n");
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    for line in source.split_inclusive('\n') {
        let split = line
            .char_indices()
            .nth(3)
            .map_or(line.len(), |(index, _)| index);
        timeline.delta("1", &line[..split]);
        timeline.delta("1", &line[split..]);
    }
    assert!(timeline.streaming["1"].parsed_bytes <= source.len() * 5);
    let actual: Vec<_> = timeline
        .rows
        .iter()
        .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
        .map(|row| structured_signature(&row.block))
        .collect();
    let expected: Vec<_> = markdown(&source).iter().map(structured_signature).collect();
    assert_eq!(actual, expected);
    assert!(
        timeline
            .rows
            .iter()
            .map(|row| row.part)
            .eq(0..timeline.rows.len())
    );
}

#[test]
fn streamed_quote_and_list_tables_keep_container_structure_and_following_paragraphs() {
    for source in [
        "> Opening quote\n>\n> | A | B |\n> | --- | --- |\n> | first | last |\n>\n> Between tables\n>\n> | C | D |\n> | --- | --- |\n> | next | final |\n>\n> Following quote paragraph\n\nOutside\n\n",
        "1. Opening list\n\n   | A | B |\n   | --- | --- |\n   | first | last |\n\n   Following list paragraph\n\n2. Second list\n\nOutside\n\n",
        "> 1. Opening nested item\n>\n>    ```rust\n>    let value = 1;\n>    ```\n>\n>    | A | B |\n>    | --- | --- |\n>    | first | last |\n>\n>    Following nested paragraph\n\nOutside\n\n",
    ] {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        for line in source.split_inclusive('\n') {
            for chunk in line.as_bytes().chunks(3) {
                timeline.delta("1", std::str::from_utf8(chunk).unwrap());
            }
            if timeline.streaming["1"].container.is_some() {
                assert!(
                    timeline.streaming["1"].table.is_none(),
                    "A container must not use the top-level header-only fast path"
                );
            }
        }
        let actual: Vec<_> = timeline
            .rows
            .iter()
            .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
            .map(|row| structured_signature(&row.block))
            .collect();
        let expected: Vec<_> = markdown(source).iter().map(structured_signature).collect();
        assert_eq!(actual, expected, "{source}");
        assert!(timeline.streaming["1"].parsed_bytes <= source.len() * 6);
        timeline.set(item(1, false, source));
        assert_eq!(
            timeline
                .rows
                .iter()
                .map(|row| structured_signature(&row.block))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn released_softbreak_selection_maps_the_original_prefix_without_jumping_to_repeated_text() {
    for repeated in [false, true] {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, ""));
        timeline.delta("1", "alpha\n");
        timeline.delta("1", "beta");
        let selected = range([1, 0, 0], 0, [1, 1, 0], 4);
        timeline.selection_update(Some((selected, false)), None);
        assert_eq!(
            timeline.selection_snapshot.as_ref().unwrap().1,
            "alpha\nbeta"
        );
        let source = if repeated {
            "alpha\nbeta\n\nalpha\nbeta"
        } else {
            "alpha\nbeta"
        };
        timeline.set(item(1, false, source));
        let (mapped, copied) = timeline.selection_update(Some((selected, false)), Some(selected));
        // The canonical form now contains the same newline as the live text.
        // The selection must stay on the first occurrence even with a repeated suffix.
        assert_eq!(mapped, Some(Some(range([1, 0, 0], 0, [1, 0, 0], 10))));
        assert_eq!(copied.as_deref(), Some("alpha\nbeta"));
        assert_eq!(timeline.selection_snapshot_builds, 1);
    }
}

#[test]
fn structured_list_and_quoted_table_selection_uses_only_body_utf8_bytes() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, false, "100. 中文 body\n101. Last body\n\n> | Left | Right |\n> | --- | --- |\n> | first | last |\n"));
    let body = timeline
        .rows
        .iter()
        .find(|row| matches!(row.block.content(), Block::Table(_, false)))
        .unwrap()
        .part as u64;
    let selected = range([1, 0, 0], 3, [1, body, 1], 4);
    assert_eq!(
        timeline.selection_text(selected),
        "文 body\nLast body\nLeft\tRight\nfirst\tlast"
    );
}

#[test]
fn container_tail_projects_numbering_quotes_code_and_tables_before_the_next_canonical_parse() {
    let seed = format!("3. {}\n", "seed ".repeat(40));
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &seed));
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    let canonical = timeline.streaming["1"].parsed_bytes;
    timeline.delta("1", "99. **Second 中文**\n");
    let row = timeline.rows.iter().find(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "Second 中文"))).unwrap();
    assert_eq!(
        row.block.markup().unwrap().markers[0].kind,
        crate::document::MarkerKind::Ordered(4)
    );
    assert!(
        matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().all(|run| run.bold))
    );
    timeline.delta("1", "   - Nested\n     continuation 中文\n");
    assert!(
        timeline.rows.iter().any(
            |row| row
                .block
                .markup()
                .is_some_and(|layout| layout.path.len() == 2
                    && layout
                        .markers
                        .iter()
                        .any(|marker| marker.kind == crate::document::MarkerKind::Bullet(false)))
        )
    );
    assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);

    let seed = format!("> {}\n", "seed ".repeat(40));
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &seed));
    assert_stream_tail(&mut timeline);
    let last = timeline
        .rows
        .iter()
        .rev()
        .find_map(|row| crate::document_table::layout(&row.block))
        .unwrap();
    timeline.delta("1", ">\n> outside | prose\n");
    assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "outside | prose"))));
    assert!(!timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Table(cells, _) if cells.iter().flatten().any(|run| run.text.contains("outside")))));
    assert!(last.is_last());
}

fn assert_stream_tail(timeline: &mut Timeline) {
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    let canonical = timeline.streaming["1"].parsed_bytes;
    for delta in [
        "> **Quoted 中文**\n",
        ">\n",
        "> ```rust\n",
        "> let value = ",
        "1;\n",
        "> ```\n",
        ">\n",
        "> | Left | Right |\n",
        "> | --- | --- |\n",
        "> | first | last |\n",
    ] {
        timeline.delta("1", delta);
    }
    assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::CodeHeader(language, code) if language == "rust" && code == "let value = 1;\n")));
    assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Highlighted(runs) if runs.iter().any(|run| run.role.is_some_and(|role| role > 0)))));
    assert_eq!(
        timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::CodeEnd))
            .count(),
        1
    );
    assert_eq!(
        timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::Table(..)))
            .count(),
        2
    );
    assert!(
        timeline
            .rows
            .iter()
            .filter(|row| !matches!(row.block.content(), Block::Live(text) if text.is_empty()))
            .all(|row| row.block.markup().is_some_and(|layout| matches!(
                layout.path.first(),
                Some(crate::document::Indent::Quote { .. })
            )))
    );
    assert!(!timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Live(text) if text.contains('>') || text.contains("```"))));
    assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);
}

#[test]
fn bounded_partial_container_projection_preserves_raw_chunks_and_frozen_utf8_copy() {
    let seed = format!("> {}\n", "seed ".repeat(40));
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &seed));
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    for delta in ["> `", "中文", " target"] {
        timeline.delta("1", delta);
    }
    let row = timeline.rows.back().unwrap();
    let part = row.part as u64;
    assert!(row.block.markup().is_some());
    let text: String = match row.block.content() {
        Block::Paragraph(runs, _) => runs.iter().map(|run| run.text.as_str()).collect(),
        _ => panic!("Partial quote should use the same parser"),
    };
    let start = text.find("中文").unwrap();
    let selected = range([1, part, 0], start, [1, part, 0], text.len());
    timeline.selection_update(Some((selected, false)), None);
    timeline.delta("1", "`\n");
    let (_, copied) = timeline.selection_update(Some((selected, false)), Some(selected));
    assert_eq!(copied.as_deref(), Some("中文 target"));
    assert!(
        timeline.streaming["1"]
            .buffer
            .ends_with("> `中文 target`\n")
    );
    assert!(timeline.streaming["1"].tail_raw.is_empty());
    let canonical = timeline.streaming["1"].parsed_bytes;
    let updates = 128;
    let before = timeline.streaming["1"].tail_parsed_bytes;
    for _ in 0..updates {
        timeline.delta("1", "> x\n");
    }
    assert_eq!(timeline.streaming["1"].parsed_bytes, canonical);
    assert!(timeline.streaming["1"].tail_parsed_bytes - before <= updates * 24_576);
}

#[test]
fn forced_utf8_container_fragments_keep_one_physical_code_line_and_exact_copy_before_canonical_reparse()
 {
    let seed = format!("> {}\n> ```rust\n", "seed ".repeat(40));
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &seed));
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    let parsed = timeline.streaming["1"].parsed_bytes;
    let prefix = format!("> {}", "a".repeat(4093));
    assert_eq!(prefix.len(), 4095);
    timeline.delta("1", &prefix);
    timeline.delta("1", "中文");
    timeline.delta("1", "```still the same physical line\n");
    let expected = format!("{}中文```still the same physical line\n", "a".repeat(4093));
    let header = timeline
        .rows
        .iter()
        .find(|row| matches!(row.block.content(), Block::CodeHeader(..)))
        .unwrap();
    assert!(matches!(header.block.content(), Block::CodeHeader(_, text) if text == &expected));
    assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
    assert_eq!(
        timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::CodeEnd))
            .count(),
        0
    );
    let code: Vec<_> = timeline
        .rows
        .iter()
        .filter(|row| matches!(row.block.content(), Block::Highlighted(..)))
        .collect();
    assert!(code.len() >= 2);
    assert!(
        code.iter()
            .all(|row| row.block.markup().is_some_and(|layout| matches!(
                layout.path.first(),
                Some(crate::document::Indent::Quote { .. })
            )))
    );
    let selected = range(
        [1, code[0].part as u64, 0],
        0,
        [1, code.last().unwrap().part as u64, 0],
        usize::MAX,
    );
    assert_eq!(
        timeline.selection_text(selected),
        expected.trim_end_matches('\n')
    );
    assert!(
        timeline.streaming["1"]
            .buffer
            .ends_with(&format!("{prefix}中文```still the same physical line\n"))
    );
}

#[test]
fn a_table_candidate_cannot_replace_intro_text_in_a_canonical_multi_line_paragraph() {
    let mut source = String::from("> intro must survive\n> | ");
    source.push_str(&"long header ".repeat(30));
    source.push_str("| B |\n");
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &source));
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    timeline.delta("1", "> | --- | --- |\n");
    assert!(timeline.rows.iter().any(|row| matches!(row.block.content(), Block::Paragraph(runs, _) if runs.iter().any(|run| run.text.contains("intro must survive")))));
}

#[test]
fn forced_table_cell_fragments_keep_exact_text_without_committing_synthetic_rows_or_tabs() {
    let seed = format!("> {}\n> | A | B |\n> | --- | --- |\n", "seed ".repeat(40));
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, &seed));
    timeline.streaming.get_mut("1").unwrap().next_parse = usize::MAX;
    let parsed = timeline.streaming["1"].parsed_bytes;
    timeline.delta("1", &format!("> | {}中文 | tail |\n", "a".repeat(6000)));
    assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
    assert!(
        !timeline
            .rows
            .iter()
            .any(|row| matches!(row.block.content(), Block::Table(_, false)))
    );
    let fragments: Vec<_> = timeline
        .rows
        .iter()
        .filter(|row| matches!(row.block.content(), Block::Live(text) if !text.is_empty()))
        .collect();
    assert!(fragments.len() >= 2);
    let last = fragments.last().unwrap();
    let Block::Live(text) = last.block.content() else {
        unreachable!()
    };
    let end = text.find(" | tail").unwrap();
    let selected = range(
        [1, fragments[0].part as u64, 0],
        2,
        [1, last.part as u64, 0],
        end,
    );
    assert_eq!(
        timeline.selection_text(selected),
        format!("{}中文", "a".repeat(6000))
    );
    assert!(
        timeline.streaming["1"]
            .buffer
            .ends_with(&format!("> | {}中文 | tail |\n", "a".repeat(6000)))
    );
    timeline.delta("1", "> | short | row |\n");
    assert_eq!(timeline.streaming["1"].parsed_bytes, parsed);
    let rows: Vec<_> = timeline
        .rows
        .iter()
        .filter(|row| matches!(row.block.content(), Block::Table(_, false)))
        .collect();
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(rows[0].block.content(), Block::Table(cells, false) if cells[0].iter().map(|run| run.text.as_str()).collect::<String>() == "short")
    );
    assert!(
        crate::document_table::layout(&rows[0].block)
            .unwrap()
            .is_last()
    );
}

#[test]
fn resolved_history_does_not_accumulate_in_the_pending_request_index() {
    let mut timeline = Timeline {
        inline_requests: true,
        ..Default::default()
    };
    for ordinal in 0..1000 {
        let mut request = item(ordinal, false, "");
        request.kind = ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":ordinal.to_string(),"title":"approval","body":{"type":"permission","options":[]},"resolution":{"type":"cancelled"}})).unwrap());
        timeline.set(request);
    }
    assert!(timeline.requests.is_empty());
    let mut request = item(1000, false, "");
    request.kind = ItemKind::Request(serde_json::from_value(serde_json::json!({"requestId":"pending","title":"approval","body":{"type":"permission","options":[]},"resolution":null})).unwrap());
    timeline.set(request.clone());
    assert_eq!(timeline.requests.len(), 1);
    assert!(matches!(
        timeline.rows.back().unwrap().block,
        Block::Request(_)
    ));
    if let ItemKind::Request(request) = &mut request.kind {
        request.resolution = Some(arco_proto::RequestResolution::Cancelled);
    }
    timeline.set(request);
    assert!(timeline.requests.is_empty());
    assert!(
        matches!(&timeline.rows.back().unwrap().block, Block::Note(text) if text == "approval · Cancelled")
    );
}

#[test]
fn only_the_streamed_line_the_text_arrives_at_keeps_the_caret() {
    use crate::CodeLine;
    let live = |text: &str| Block::Live(text.into());
    let line = |previous: Option<&str>, current: &str, next: Option<&str>| {
        let (previous, next) = (previous.map(live), next.map(live));
        CodeLine::of(previous.as_ref(), &live(current), next.as_ref(), None)
    };
    assert!(line(None, "alpha\n", Some("b\n")) == CodeLine::Quiet);
    assert!(line(Some("alpha\n"), "b\n", Some("")) == CodeLine::Quiet);
    assert!(line(Some("b\n"), "", None) == CodeLine::Last);
    assert!(line(None, "Hel", Some("")) == CodeLine::Last);
    assert!(line(Some("Hel"), "", None) == CodeLine::Quiet);
}

#[test]
fn find_skips_previous_code_bodies_once_and_opens_only_the_matching_fold() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, false, &"earlier\n\n".repeat(256)));
    let fence = format!("```text\n{}match\n```\n\n", "body\n".repeat(30));
    timeline.set(item(2, false, &format!("{}after match", fence.repeat(64))));
    let part = timeline.find_part(2, "match", 63);
    let point = [2, part as u64, 0];
    assert_eq!(timeline.selection_text(range(point, 0, point, 5)), "match");
    assert_eq!(
        timeline
            .rows
            .iter()
            .filter(|row| matches!(row.block.content(), Block::CodeFold(0)))
            .count(),
        1
    );
    let after = timeline.find_part(2, "match", 64);
    assert!(after > part);
    let point = [2, after as u64, 0];
    assert_eq!(
        timeline.selection_text(range(point, 0, point, 11)),
        "after match"
    );
}

#[test]
fn opening_earlier_code_preserves_later_folds_across_final_snapshots() {
    let mut t = Timeline::default();
    let short = "```text\nshort\n```\n\n";
    let long = format!("```text\n{}match\n```\n\n", "body\n".repeat(30));
    let source = format!("{short}{long}{short}{long}{long}");
    t.set(item(1, false, &source));
    t.find_part(1, "match", 2);
    t.find_part(1, "match", 0);
    t.set(item(1, false, &source));
    let expanded: Vec<_> = t
        .rows
        .iter()
        .filter_map(|row| match row.block.content() {
            Block::CodeFold(hidden) => Some(*hidden == 0),
            _ => None,
        })
        .collect();
    assert_eq!(expanded, [true, false, true]);
}

#[test]
fn find_parts_follow_each_occurrence_and_open_folded_code() {
    let mut timeline = Timeline::default();
    let code: String = (0..30)
        .map(|line| {
            if line == 25 {
                "let beta = 1;\n".to_owned()
            } else {
                format!("line {line}\n")
            }
        })
        .collect();
    timeline.set(item(
        1,
        false,
        &format!("Beta and beta.\n\nNo match.\n\n```rust\n{code}```\n"),
    ));
    assert_eq!(timeline.find_part(1, "BETA", 0), 0);
    assert_eq!(timeline.find_part(1, "beta", 1), 0);
    let part = timeline.find_part(1, "beta", 2);
    assert!(matches!(
        timeline.rows[part].block.content(),
        Block::Highlighted(runs)
            if runs.iter().map(|run| run.text.as_str()).collect::<String>() == "let beta = 1;"
    ));
    assert_eq!(timeline.find_part(1, "beta", 3), 0);
    assert_eq!(timeline.find_part(2, "beta", 0), 0);
}

#[test]
fn a_final_image_preview_moves_the_selection_to_its_actual_text_row() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    for delta in ["intro\n", "![art](a.png)\n", "target line"] {
        timeline.delta("1", delta);
    }
    let selected = range([1, 2, 0], 0, [1, 2, 0], 6);
    assert_eq!(timeline.selection_text(selected), "target");
    timeline.track_selection(Some(selected));
    timeline.set(item(1, false, "intro\n![art](a.png)\ntarget line"));
    let mapped = timeline.track_selection(Some(selected)).unwrap().unwrap();
    assert_eq!(mapped.start.order, [1, 0, 0]);
    assert_eq!(mapped.start.byte, 10);
    assert_eq!(timeline.selection_text(mapped), "target");
    assert_eq!(timeline.track_selection(Some(mapped)), None);
}

#[test]
fn completing_the_selected_current_tail_preserves_its_preexisting_byte_offsets() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    timeline.delta("1", "prefix target");
    let selected = range([1, 0, 0], 7, [1, 0, 0], 13);
    assert_eq!(timeline.selection_text(selected), "target");
    timeline.track_selection(Some(selected));
    timeline.delta("1", "\n");
    let mapped = timeline
        .track_selection(Some(selected))
        .flatten()
        .unwrap_or(selected);
    assert_eq!(timeline.selection_text(mapped), "target");
    assert_ne!(mapped.start, mapped.end);
}
