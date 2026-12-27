use super::*;

#[test]
fn file_link_selection_uses_visible_utf8_bytes_across_rows() {
    let mut timeline = Timeline::default();
    timeline.set(item(
        1,
        false,
        "前缀[src/目录/lib.rs](src/目录/lib.rs#L24-L27)后缀\n\n第二行",
    ));
    let after = "前缀lib.rs:24-27".len();
    let label = range([1, 0, 0], "前缀".len(), [1, 0, 0], after);
    assert_eq!(timeline.selection_text(label), "lib.rs:24-27");
    let across = range([1, 0, 0], after, [1, 1, 0], "第二".len());
    assert_eq!(timeline.selection_text(across), "后缀\n第二");
}

#[test]
fn table_selection_keeps_code_and_split_links_but_shortens_artifacts() {
    let blocks = crate::document::markdown(
        "| A | B | C | D |\n| --- | --- | --- | --- |\n\
         | [`src/a.rs`](a.rs#L5) | [src/**b.rs**](b.rs#L6) \
         | [`dist/App.zip`](dist/App.zip) | [src/c.rs](c.rs#L7) |",
    );
    let row = range([0, 1, 0], 0, [0, 1, 3], usize::MAX);
    assert_eq!(
        Timeline::selected_blocks(&blocks, row),
        "src/a.rs\tsrc/b.rs\tApp.zip\tc.rs:7"
    );
}

#[test]
fn a_selected_utf8_tail_survives_a_zero_byte_chunk_at_the_4096_byte_limit() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    let prefix = format!("{} 中文 target", "x".repeat(4081));
    assert_eq!(prefix.len(), 4095);
    timeline.delta("1", &prefix);
    let selected = range([1, 0, 0], 4082, [1, 0, 0], 4095);
    assert_eq!(timeline.selection_text(selected), "中文 target");
    timeline.track_selection(Some(selected));
    timeline.delta("1", "中");
    let mapped = timeline
        .track_selection(Some(selected))
        .flatten()
        .unwrap_or(selected);
    assert_eq!(timeline.selection_text(mapped), "中文 target");
    assert_ne!(mapped.start, mapped.end);
    assert!(
        matches!(timeline.rows.back().unwrap().block.content(), Block::Live(text) if text == "中")
    );
    timeline.set(item(1, false, &format!("{prefix}中")));
    let mapped = timeline
        .track_selection(Some(mapped))
        .flatten()
        .unwrap_or(mapped);
    assert_eq!(timeline.selection_text(mapped), "中文 target");
}

#[test]
fn joining_the_lines_of_a_live_paragraph_maps_the_selection_by_utf8_bytes() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    timeline.delta("1", "intro\n");
    timeline.delta("1", "**bold** 中文 target\n");
    let selected = range([1, 1, 0], 5, [1, 1, 0], 18);
    assert_eq!(timeline.selection_text(selected), "中文 target");
    timeline.track_selection(Some(selected));
    timeline.delta("1", "\n");
    let mapped = timeline.track_selection(Some(selected)).unwrap().unwrap();
    assert_eq!(mapped.start.byte, 11);
    assert_eq!(timeline.selection_text(mapped), "中文 target");
    timeline.set(item(1, false, "intro\n**bold** 中文 target\n\n"));
    let mapped = timeline
        .track_selection(Some(mapped))
        .flatten()
        .unwrap_or(mapped);
    assert_eq!(timeline.selection_text(mapped), "中文 target");
}

#[test]
fn reparse_preserves_the_second_occurrence_selected_in_the_live_tail() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, "target\ntarget"));
    let selected = range([1, 1, 0], 0, [1, 1, 0], 6);
    timeline.track_selection(Some(selected));
    // Cross the reparse threshold on the same line as the selected word.
    timeline.delta("1", &format!(" {}\n", "x".repeat(128)));
    let mapped = timeline.track_selection(Some(selected)).unwrap().unwrap();
    assert_eq!(mapped, range([1, 0, 0], 7, [1, 0, 0], 13));
    assert_eq!(timeline.selection_text(mapped), "target");
}

#[test]
fn leaving_a_quote_keeps_the_selection_on_the_following_line() {
    for quote in ["> target\n", "> first\n> second\n"] {
        let mut timeline = Timeline::default();
        timeline.set(item(1, true, &format!("{quote}>\ntarget")));
        let tail = timeline.rows.back().unwrap().part as u64;
        let selected = range([1, tail, 0], 0, [1, tail, 0], 6);
        assert_eq!(timeline.selection_text(selected), "target");
        timeline.track_selection(Some(selected));
        timeline.delta("1", "\n");
        let mapped = timeline
            .track_selection(Some(selected))
            .unwrap_or(Some(selected))
            .unwrap();
        assert_eq!(mapped, range([1, 1, 0], 0, [1, 1, 0], 6));
        assert_eq!(timeline.selection_text(mapped), "target");
    }
}

#[test]
fn a_cross_code_and_table_selection_survives_the_identical_final_snapshot() {
    let source =
        "lead\n\n```rust\nlet 中文 = 1;\n```\n\n| A | B |\n| --- | --- |\n| first | last |\n\n";
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    for line in source.split_inclusive('\n') {
        timeline.delta("1", line);
    }
    let code = timeline.rows.iter().find(|row| matches!(row.block.content(),Block::Highlighted(runs) if runs.iter().any(|run|run.text.contains("中文")))).unwrap().part as u64;
    let table = timeline
        .rows
        .iter()
        .find(|row| matches!(row.block.content(), Block::Table(_, false)))
        .unwrap()
        .part as u64;
    let selected = range([1, code, 0], 4, [1, table, 1], 4);
    let expected = timeline.selection_text(selected);
    assert!(expected.contains("中文 = 1;\nA\tB\nfirst\tlast"));
    timeline.track_selection(Some(selected));
    timeline.set(item(1, false, source));
    let mapped = timeline
        .track_selection(Some(selected))
        .flatten()
        .unwrap_or(selected);
    assert_eq!(timeline.selection_text(mapped), expected);
}

#[test]
fn ambiguous_repartition_detaches_instead_of_selecting_a_different_occurrence() {
    assert_eq!(
        matching_selection("`target`", "target\n`target`", 1, 7),
        None
    );
    assert_eq!(matching_selection("`aa`", "aaa", 1, 3), None);
    assert_eq!(
        matching_selection("`target`", "`target`\ntarget", 1, 7),
        Some(1)
    );
    assert_eq!(
        matching_selection("old target old", "new target new target new", 4, 10),
        None
    );
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    // The label of what turns out to be a link's address, which shows nothing.
    timeline.delta("1", "[label");
    let selected = range([1, 0, 0], 0, [1, 0, 0], 5);
    assert_eq!(timeline.selection_text(selected), "label");
    timeline.track_selection(Some(selected));
    timeline.delta("1", "]: https://example.com\n\n");
    assert_eq!(timeline.track_selection(Some(selected)), Some(None));
}

#[test]
fn a_pending_cross_message_copy_uses_its_completed_gesture_snapshot_after_detachment() {
    let mut timeline = Timeline::default();
    let mut first = item(1, false, "");
    first.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: "first original".into(),
    }]);
    timeline.set(first.clone());
    timeline.set(item(2, false, "second original"));
    let selected = range([1, 0, 0], 0, [2, 0, 0], 15);
    assert_eq!(
        timeline.selection_update(Some((selected, false)), None),
        (None, None)
    );
    assert_eq!(timeline.selection_snapshot_builds, 1);
    first.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: "first replacement".into(),
    }]);
    timeline.set(first);
    let (mapped, copied) = timeline.selection_update(Some((selected, false)), Some(selected));
    assert_eq!(mapped, Some(None));
    assert_eq!(copied.as_deref(), Some("first original\nsecond original"));
    assert_eq!(timeline.selection_snapshot_builds, 1);
}

#[test]
fn completed_selection_snapshots_are_not_rebuilt_during_drag_append_or_programmatic_remap() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, true, ""));
    for delta in ["intro\n", "![art](a.png)\n", "target line"] {
        timeline.delta("1", delta);
    }
    let selected = range([1, 2, 0], 0, [1, 2, 0], 6);
    for _ in 0..32 {
        timeline.selection_update(Some((selected, true)), None);
    }
    assert_eq!(timeline.selection_snapshot_builds, 0);
    timeline.selection_update(Some((selected, false)), None);
    let pointer = timeline.selection_snapshot.as_ref().unwrap().1.as_ptr();
    for _ in 0..32 {
        timeline.delta("1", " append");
        timeline.selection_update(Some((selected, false)), None);
    }
    assert_eq!(timeline.selection_snapshot_builds, 1);
    timeline.set(item(
        1,
        false,
        &format!("intro\n![art](a.png)\ntarget line{}", " append".repeat(32)),
    ));
    let (mapped, copy) = timeline.selection_update(Some((selected, false)), Some(selected));
    let mapped = mapped.unwrap().unwrap();
    assert_eq!(mapped.start.order, [1, 0, 0]);
    assert_eq!(mapped.start.byte, 10);
    assert_eq!(copy.as_deref(), Some("target"));
    assert_eq!(
        timeline.selection_snapshot.as_ref().unwrap().1.as_ptr(),
        pointer
    );
    timeline.selection_update(Some((mapped, false)), None);
    assert_eq!(timeline.selection_snapshot_builds, 1);
}

#[cfg(windows)]
struct SelectionPage {
    timeline: Timeline,
    first: String,
    first_rect: cpui::Rect,
    last_rect: cpui::Rect,
}
#[cfg(windows)]
impl cpui::App for SelectionPage {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        let group = crate::timeline_view::main_document("shared");
        ui.column().p(20).gap(12).children(|ui| {
            ui.selection_block(group, [1, 0, 0], |ui| {
                self.first_rect = ui.text(&self.first).w(320).selectable().response().rect();
            });
            ui.selection_block(group, [2, 0, 0], |ui| {
                self.last_rect = ui
                    .text("second original")
                    .w(320)
                    .selectable()
                    .response()
                    .rect();
            });
        });
        // Finishing the same thread elsewhere must not clear this pane's selection.
        ui.clear_document_selection(crate::timeline_view::child_document("shared"));
        crate::instance::within_pane(7, || {
            ui.clear_document_selection(crate::timeline_view::main_document("shared"));
        });
        self.timeline.sync_document_selection(ui, group);
    }
}

#[cfg(windows)]
#[test]
fn the_shared_document_hook_copies_the_old_cross_message_text_before_clearing_a_failed_map() {
    verify_selection_copy()
}

#[cfg(windows)]
fn verify_selection_copy() {
    let mut timeline = Timeline::default();
    let mut first = item(1, false, "");
    first.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: "first original".into(),
    }]);
    timeline.set(first.clone());
    timeline.set(item(2, false, "second original"));
    let mut driver = crate::test_driver::Driver::new(SelectionPage {
        timeline,
        first: "first original".into(),
        first_rect: cpui::Rect::new(0., 0., 0., 0.),
        last_rect: cpui::Rect::new(0., 0., 0., 0.),
    });
    let start = driver.app.first_rect;
    let end = driver.app.last_rect;
    driver.ctx.input.pointer = Some((start.x + 0.1, start.y + start.h / 2.));
    (driver.ctx.input.pressed, driver.ctx.input.down) = (true, true);
    driver.frame();
    driver.ctx.input.pointer = Some((end.x + end.w + 20., end.y + end.h / 2.));
    driver.frame();
    (driver.ctx.input.released, driver.ctx.input.down) = (true, false);
    driver.frame();
    assert_eq!(
        driver.app.timeline.selection_snapshot.as_ref().unwrap().1,
        "first original\nsecond original"
    );
    driver.app.first = "first replacement".into();
    first.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: driver.app.first.clone(),
    }]);
    driver.app.timeline.set(first);
    driver.ctx.input.keys.push(cpui::Key::Copy);
    let first_copy = driver.frame().clipboard;
    let second_copy = driver.frame().clipboard;
    assert_eq!(
        first_copy.or(second_copy).as_deref(),
        Some("first original\nsecond original")
    );
    assert_eq!(driver.frame().clipboard, None);
}

#[test]
fn prepend_and_interleaved_deltas_keep_stable_older_keys() {
    let mut t = Timeline::default();
    t.set(item(9, true, ""));
    t.set(item(10, true, ""));
    t.delta("9", "**first**\n");
    t.set(item(3, false, "history"));
    t.delta("10", "独");
    t.delta("9", &"中".repeat(3000));
    t.delta("10", "立");
    assert!(t.rows.iter().map(|r| (r.ordinal, r.part)).is_sorted());
    assert_eq!(t.last_text(), "独立");
    t.set(item(9, false, "completed"));
    assert_eq!(t.rows.len(), 3);
    assert_eq!((t.rows[0].ordinal, t.rows[0].part), (3, 0));
}

#[test]
fn copying_across_markdown_and_code_preserves_utf8_without_fence_controls() {
    let mut timeline = Timeline::default();
    timeline.set(item(1, false, "中文 alpha"));
    timeline.set(item(2, false, "```rust\nlet n = 2;\n```"));
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 3,
        },
        end: cpui::SelectionPoint {
            order: [2, 1, 0],
            byte: 3,
        },
    };
    assert_eq!(timeline.selection_text(range), "文 alpha\nlet");
}
