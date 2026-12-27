use super::*;
use unicode_segmentation::UnicodeSegmentation;

#[cfg(windows)]
#[test]
#[ignore]
fn perf_native_raw_page() {
    let entries: Vec<_> = (0..2000)
        .map(|ts| arco_proto::RawEntry {
            ts,
            direction: arco_proto::RawDirection::Received,
            text: "a".repeat(512),
        })
        .collect();
    crate::conversation_perf_tests::compare("raw_page", |fast| {
        let mut raw = Raw::default();
        let page = arco_proto::rpc::ThreadRawResult {
            entries: entries.clone(),
            append: Some(false),
            cursor: None,
            retained: None,
            prefix_len: None,
        };
        let start = std::time::Instant::now();
        raw.receive(page);
        for entry in raw.entries.iter().take(if fast { 16 } else { 2000 }) {
            std::hint::black_box(entry.lines());
        }
        let elapsed = start.elapsed();
        for entry in &raw.entries {
            assert_eq!(
                entry.lines().rows.as_slice(),
                std::slice::from_ref(&(0..512))
            );
        }
        elapsed
    });
}
#[cfg(windows)]
#[test]
fn multipart_view_does_not_prepare_the_whole_tool_after_repeated_frames() {
    struct Page(Tool);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().w_fill().children(|ui| {
                self.0.show_content(
                    ui,
                    "large tool",
                    false,
                    Options {
                        cwd: "",
                        wrap: false,
                        connected: false,
                        running: false,
                        surface: Surface::Inline,
                    },
                );
            });
        }
    }
    let mut call: ToolCall = serde_json::from_value(serde_json::json!({
        "callId":"large","kind":"execute","title":"command","status":"completed",
        "content":[],"locations":[],"childThreadIds":[]
    }))
    .unwrap();
    call.content.extend((0..1024).map(|i| ToolContent::Text {
        text: format!("line {i}"),
    }));
    let mut d = crate::test_driver::Driver::with_size(Page(Tool::new(call)), 560., 520.);
    for _ in 0..40 {
        d.frame();
    }
    let views = &d.app.0.view.as_ref().unwrap().content;
    assert!(views.contains_key(&0));
    assert!(views.len() < 100, "{} parts were prepared", views.len());
    d.app.0.append_output(" tail");
    assert!(
        matches!(&d.app.0.call.content[1023], ToolContent::Text { text } if text == "line 1023 tail")
    );
}

#[test]
fn opening_many_tool_parts_is_bounded_and_keeps_late_output() {
    let mut call: ToolCall = serde_json::from_value(serde_json::json!({
        "callId":"large","kind":"execute","title":"command","status":"completed",
        "content":[],"locations":[],"childThreadIds":[]
    }))
    .unwrap();
    let output = "line\n".repeat(4000);
    call.content.push(ToolContent::Terminal {
        command: None,
        cwd: None,
        output: output.clone(),
        output_deferred: None,
        exit_code: None,
    });
    call.content.push(ToolContent::Diff {
        path: "a.txt".into(),
        old_text: None,
        new_text: Some(output.clone()),
        unified: None,
    });
    call.content.extend((0..30).map(|_| ToolContent::Text {
        text: "body".into(),
    }));
    let mut tool = Tool::new(call);
    tool.prepare();
    let views = tool.view.as_mut().unwrap();
    assert!(views.content.is_empty());
    let View::Pending(pending) = views.part(0, &mut tool.call.content[0]) else {
        panic!("large terminal must be deferred")
    };
    let prepared = PreparedView::build(&pending.input);
    assert!(matches!(
        views.part(1, &mut tool.call.content[1]),
        View::Pending(_)
    ));
    tool.append_output("尾行");
    let View::Terminal(terminal) = prepared.finish(&tool.call.content[0]) else {
        panic!()
    };
    assert_eq!(terminal.lines.rows, Lines::new(&(output + "尾行")).rows);
    tool.prepare();
    let views = tool.view.as_mut().unwrap();
    assert_eq!(views.content.len(), 2);
    views.part(31, &mut tool.call.content[31]);
    assert_eq!(views.content.len(), 3);
    assert!(!views.content.contains_key(&30));
}
#[test]
fn raw_view_reuses_the_timeline_picture_across_cache_round_trips() {
    let mut timeline = crate::timeline::Timeline::default();
    timeline.set(arco_proto::Item {
        id: "photo".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::ToolCall(
            serde_json::from_value(serde_json::json!({
                "callId":"photo", "name":"imageGeneration", "kind":"read", "title":"Image",
                "status":"completed", "locations":[], "childThreadIds":[],
                "content":[{"type":"image","mimeType":"image/png","data":"YQ=="}]
            }))
            .unwrap(),
        ),
    });
    let tool = timeline.tools.get_mut("photo").unwrap();
    let bytes = tool.compact_for_cache(1 << 20).unwrap();
    for _ in 0..2 {
        assert!(!tool.left_out_images());
        tool.prepare();
        let view = tool.view.as_mut().unwrap();
        let View::Image(image) = view.part(0, &mut tool.call.content[0]) else {
            panic!("missing image")
        };
        assert!(Rc::ptr_eq(image, tool.picture.as_ref().unwrap()));
        assert_eq!(tool.compact_for_cache(bytes), Some(bytes));
    }
}
#[test]
fn caching_an_open_tool_preserves_the_only_image_copy_and_charges_it() {
    let data = "a".repeat(8192);
    let call: ToolCall = serde_json::from_value(serde_json::json!({
        "callId":"photo", "title":"Photo", "kind":"read", "status":"completed",
        "locations":[],"childThreadIds":[],"content":[
            {"type":"text","text":"caption"},
            {"type":"image","mimeType":"image/png","data":data}
        ]
    }))
    .unwrap();
    let mut tool = Tool::new(call);
    tool.prepare();
    let view = tool.view.as_mut().unwrap();
    view.part(0, &mut tool.call.content[0]);
    view.part(1, &mut tool.call.content[1]);
    assert!(tool.compact_for_cache(4096).is_none());
    assert!(tool.compact_for_cache(1 << 20).unwrap() >= data.len());
    tool.prepare();
    let view = tool.view.as_mut().unwrap();
    assert!(!view.content.contains_key(&0));
    let View::Image(pic) = view.part(1, &mut tool.call.content[1]) else {
        panic!("missing image")
    };
    assert!(matches!(&*pic.borrow(), Picture::Encoded{data:encoded,..} if encoded==&data));
}
#[test]
fn inactive_sessions_drop_only_the_derived_tool_view() {
    let call: ToolCall = serde_json::from_value(serde_json::json!({
        "callId":"cache-tool","kind":"execute","title":"Command","status":"completed",
        "input":{"command":"cargo check"},"content":[{"type":"text","text":"retained output"}],
        "locations":[],"childThreadIds":[]
    }))
    .unwrap();
    let mut tool = Tool::new(call.clone());
    let initial = tool.compact_for_cache(1024 * 1024).unwrap();
    tool.prepare();
    assert!(tool.view.is_some());
    assert_eq!(tool.compact_for_cache(1024 * 1024), Some(initial));
    assert_eq!(tool.call, call);
    assert!(tool.view.is_none());
    assert_eq!(tool.command_line(), "cargo check");
    assert!(tool.compact_for_cache(initial).is_none());
    tool.prepare();
    assert!(tool.view.is_some());
}
#[test]
fn persistent_grapheme_state_scans_linear_regional_and_combining_deltas() {
    for scalar in ["🇨", "\u{301}"] {
        let mut text = if scalar == "\u{301}" {
            "e".into()
        } else {
            String::new()
        };
        let mut lines = Lines::new(&text);
        for _ in 0..10000 {
            let before = text.len();
            text.push_str(scalar);
            lines.append(&text, before);
        }
        for delta in [
            "A", "🇨", "🇳", "\r", "\n", "क", "्", "क", "👩", "\u{200d}", "💻",
        ] {
            let before = text.len();
            text.push_str(delta);
            lines.append(&text, before);
        }
        assert!(lines.boundary_calls < 30050, "{}", lines.boundary_calls);
        assert_eq!(lines.cursor.cur_cursor(), text.len());
        assert_eq!(
            lines.pending,
            text.grapheme_indices(true).next_back().unwrap().0
        );
        assert_eq!(
            lines
                .rows
                .iter()
                .map(|r| &text[r.clone()])
                .collect::<String>(),
            text.replace('\n', "")
        );
    }
}
#[test]
fn newline_at_soft_limit_does_not_create_an_extra_empty_row() {
    for count in [4095usize, 4096, 4097] {
        for deltas in [vec!["\n"], vec!["\r\n"], vec!["\r", "\n"]] {
            let mut text = "a".repeat(count);
            let mut lines = Lines::new(&text);
            for delta in deltas {
                let before = text.len();
                text.push_str(delta);
                lines.append(&text, before);
            }
            assert_eq!(
                lines.rows.len(),
                count.div_ceil(4096) + 1,
                "{count}: {:?}",
                lines.rows
            );
            assert_eq!(lines.rows.iter().filter(|r| r.is_empty()).count(), 1);
            assert_eq!(
                lines.copy(
                    &text,
                    cpui::SelectionRange {
                        start: cpui::SelectionPoint {
                            order: [0, 0, 0],
                            byte: 0
                        },
                        end: cpui::SelectionPoint {
                            order: [(lines.rows.len() - 1) as u64, 0, 0],
                            byte: 100
                        }
                    }
                ),
                text
            );
        }
    }
}
#[test]
fn complex_text_merges_soft_rows_once_and_changes_the_selection_epoch() {
    let mut text = "a".repeat(20000);
    let mut lines = Lines::new(&text);
    assert!(lines.rows.len() > 1);
    let before = text.len();
    text.push_str("\u{202e}אבג");
    lines.append(&text, before);
    assert_eq!(lines.rows, vec![0..text.len()]);
    assert_eq!(lines.epoch, 1);
    let before = text.len();
    text.push_str("\u{202c}\nnext");
    lines.append(&text, before);
    assert_eq!(lines.epoch, 1);
    assert_eq!(lines.rows.len(), 2);
}
#[test]
fn partial_copy_crosses_real_and_soft_rows_without_changing_newlines() {
    let text = format!("head\n{}\r\ntail", "中".repeat(3000));
    let lines = Lines::new(&text);
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [0, 0, 0],
            byte: 1,
        },
        end: cpui::SelectionPoint {
            order: [(lines.rows.len() - 1) as u64, 0, 0],
            byte: 3,
        },
    };
    assert_eq!(lines.copy(&text, range), &text[1..text.len() - 1]);
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 1,
        },
        end: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 7,
        },
    };
    assert_eq!(lines.copy(&text, range), "中中");
}
#[test]
fn lazy_raw_lines_match_eager_ranges_after_filtering_and_eviction() {
    use arco_proto::{RawDirection, rpc::ThreadRawResult};
    let mut raw = Raw::default();
    let mut seed = 47u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as usize
    };
    let parts = ["", "👨‍👩‍👧", "中", "e\u{301}", "🇨🇦", "\r\n", "\n", "text"];
    for step in 0..64 {
        let entries = (0..=next() % 6)
            .map(|i| arco_proto::RawEntry {
                ts: step,
                direction: if i % 2 == 0 {
                    RawDirection::Sent
                } else {
                    RawDirection::Received
                },
                text: if step % 9 == 0 && i == 0 {
                    "x".repeat(4097)
                } else {
                    (0..next() % 12)
                        .map(|_| parts[next() % parts.len()])
                        .collect()
                },
            })
            .collect();
        raw.receive(ThreadRawResult {
            entries,
            cursor: Some(step.to_string()),
            append: Some(step % 11 != 0),
            prefix_len: Some(1),
            retained: Some(12),
        });
        let expected: Vec<_> = (0..raw.entries.len())
            .filter(|&i| {
                raw.filter
                    .is_none_or(|d| raw.entries[i].entry.direction == d)
            })
            .collect();
        assert_eq!(raw.shown, expected);
        raw.filter = [Some(RawDirection::Sent), Some(RawDirection::Received), None][next() % 3];
        raw.filter_rows();
        assert!(raw.entries.last().unwrap().lines.get().is_none());
        for &i in &raw.shown {
            let entry = &raw.entries[i];
            let eager = Lines::new(&entry.entry.text);
            let lazy = entry.lines();
            assert_eq!(lazy.rows, eager.rows);
            assert_eq!(lazy.epoch, eager.epoch);
            assert!(std::ptr::eq(lazy, entry.lines()));
        }
    }
}

#[test]
fn raw_cursor_windows_keep_launch_metadata_and_stable_retained_keys() {
    use arco_proto::{RawDirection, rpc::ThreadRawResult};
    let entries = |range: Range<u32>| {
        range
            .map(|n| arco_proto::RawEntry {
                ts: i64::from(n),
                direction: if n < 2 {
                    RawDirection::Spawn
                } else {
                    RawDirection::Sent
                },
                text: n.to_string(),
            })
            .collect()
    };
    let mut raw = Raw::default();
    raw.receive(ThreadRawResult {
        entries: entries(0..2500),
        cursor: Some("first".into()),
        append: Some(false),
        prefix_len: Some(2),
        retained: Some(2000),
    });
    assert_eq!(raw.entries.len(), 2000);
    assert_eq!(raw.entries[0].entry.text, "0");
    assert_eq!(raw.entries[1].entry.ts, 1);
    assert_eq!(raw.entries[2].entry.text, "502");
    let prefix = [raw.entries[0].key, raw.entries[1].key];
    let retained = raw.entries.last().unwrap().key;
    raw.receive(ThreadRawResult {
        entries: entries(2500..2520),
        cursor: Some("next".into()),
        append: Some(true),
        prefix_len: None,
        retained: Some(2000),
    });
    assert_eq!(raw.entries.len(), 2000);
    assert_eq!([raw.entries[0].key, raw.entries[1].key], prefix);
    assert!(
        raw.entries
            .iter()
            .any(|entry| entry.key == retained && entry.entry.text == "2499")
    );
    assert_eq!(raw.entries.last().unwrap().entry.text, "2519");
    assert_eq!(raw.cursor.as_deref(), Some("next"));
    raw.filter = Some(RawDirection::Spawn);
    raw.filter_rows();
    assert_eq!(raw.shown, [0, 1]);
    raw.clear();
    assert!(raw.entries.is_empty() && raw.cursor.is_none() && raw.filter.is_none());
}
#[test]
fn incremental_rows_preserve_utf8_and_all_long_output() {
    let mut text = String::new();
    let mut lines = Lines::default();
    for delta in ["first\r\n", &"中".repeat(5000), "\nlast", " tail\n"] {
        let before = text.len();
        text.push_str(delta);
        lines.append(&text, before);
    }
    let spans: Vec<_> = lines
        .rows
        .iter()
        .map(|range| &text[range.clone()])
        .collect();
    assert_eq!(spans.concat(), text.replace('\n', ""));
    assert!(lines.rows.iter().all(|r| r.len() <= 4096));
    assert_eq!(spans.last(), Some(&""));
    assert_eq!(spans[0], "first\r");
}
#[test]
fn both_protocol_output_shapes_extend_only_the_current_index() {
    for content in [
        vec![serde_json::json!({"type":"terminal","output":"first\n"})],
        vec![],
    ] {
        let call: ToolCall = serde_json::from_value(serde_json::json!({"callId":"tool","kind":"execute","title":"fixture","status":"in_progress","content":content,"locations":[],"childThreadIds":[]})).unwrap();
        let mut tool = Tool::new(call);
        tool.append_output("中\n");
        assert!(tool.view.is_none());
        tool.prepare();
        let index = tool.call.content.len() - 1;
        tool.view
            .as_mut()
            .unwrap()
            .part(index, &mut tool.call.content[index]);
        tool.append_output("last");
        let lines = match tool.view.as_ref().unwrap().content.get(&index).unwrap() {
            View::Text(lines) => lines,
            View::Terminal(terminal) => &terminal.lines,
            _ => panic!("text output"),
        };
        let text = match tool.call.content.last().unwrap() {
            ToolContent::Terminal { output, .. } => output,
            ToolContent::Text { text } => text,
            _ => unreachable!(),
        };
        assert!(text.ends_with("中\nlast"));
        assert_eq!(&text[lines.rows.last().unwrap().clone()], "last");
    }
}
#[test]
fn streamed_clusters_keep_their_source_rows_and_crlf_is_not_duplicated() {
    for (prefix, deltas) in [
        (
            format!("{}e", "a".repeat(4095)),
            vec!["\u{301}", "X\r", "\nlast"],
        ),
        (
            format!("{}👩", "a".repeat(4095)),
            vec!["\u{200d}", "💻", "\nlast"],
        ),
    ] {
        let mut text = prefix;
        let mut lines = Lines::new(&text);
        let old_starts: Vec<_> = lines.rows.iter().map(|r| r.start).collect();
        for delta in deltas {
            let before = text.len();
            text.push_str(delta);
            lines.append(&text, before);
            assert!(
                old_starts
                    .iter()
                    .zip(&lines.rows)
                    .all(|(a, r)| *a == r.start)
            );
        }
        assert_eq!(
            lines
                .rows
                .iter()
                .map(|r| &text[r.clone()])
                .collect::<String>(),
            text.replace('\n', "")
        );
        assert!(
            !lines
                .rows
                .iter()
                .any(|r| text[r.clone()].starts_with('\u{301}')
                    || text[r.clone()].starts_with('\u{200d}'))
        );
        assert_eq!(
            lines.copy(
                &text,
                cpui::SelectionRange {
                    start: cpui::SelectionPoint {
                        order: [0, 0, 0],
                        byte: 0
                    },
                    end: cpui::SelectionPoint {
                        order: [(lines.rows.len() - 1) as u64, 0, 0],
                        byte: 100
                    }
                }
            ),
            text
        );
    }
}
#[test]
fn a_large_output_builds_only_visible_text_rows() {
    struct Log(Text);
    impl cpui::App for Log {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui, "fixture-log");
        }
    }
    let mut log = Log(Text::new("fixture output\n".repeat(30_000)));
    let mut target = cpui::Offscreen::new(600., 400., 1.).unwrap();
    let mut context = cpui::Context::new(cpui::Theme::light());
    for _ in 0..4 {
        context.frame(&mut target, &mut log);
    }
    assert_eq!(log.0.lines.rows.len(), 30_001);
    assert_eq!(log.0.text.len(), 15 * 30_000);
    assert!(context.accessibility().nodes.len() < 128);
}
