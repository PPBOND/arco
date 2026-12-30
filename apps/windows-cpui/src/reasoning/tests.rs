use super::*;
fn item(ordinal: u64, text: &str, streaming: bool) -> Item {
    Item {
        id: ordinal.to_string(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::Reasoning {
            text: text.into(),
            streaming,
        },
    }
}
fn range(a: [u64; 3], ab: usize, b: [u64; 3], bb: usize) -> SelectionRange {
    SelectionRange {
        start: SelectionPoint { order: a, byte: ab },
        end: SelectionPoint { order: b, byte: bb },
    }
}
#[test]
fn progress_preview_matches_latest_heading_paragraph_and_sentence() {
    assert_eq!(
        preview("**Old**\n\nold paragraph.\n\n **Latest 中文** \nbody", true),
        "Latest 中文"
    );
    assert_eq!(
        preview(
            "old paragraph\n\nFirst sentence. Last sentence is long enough",
            true
        ),
        "Last sentence is long enough"
    );
    assert_eq!(
        preview("First sentence. Next", true),
        "First sentence. Next"
    );
    assert_eq!(
        preview("前一句。新一句还在输出中并且足够长", true),
        "新一句还在输出中并且足够长"
    );
    assert_eq!(
        preview("**Start**\n\nnext paragraph", false),
        "Start next paragraph"
    );
    assert_eq!(preview("\n \t", true), "");
}
#[test]
fn preview_windows_keep_utf16_limits_without_splitting_emoji() {
    let text = format!("{}🙂", "中".repeat(4095));
    assert_eq!(prefix(&text).encode_utf16().count(), 4095);
    assert_eq!(suffix(&text).encode_utf16().count(), 4096);
    let mut thought = Thought::new(text, true, None);
    for _ in 0..100 {
        thought.delta("🙂中文");
    }
    assert_eq!(thought.preview, suffix(&thought.source));
    let end = "中".repeat(TAIL_UNITS - 1);
    thought.delta(&format!("**Old**\n🙂{end}"));
    assert_eq!(thought.preview, end);
}
#[test]
fn collapsed_history_does_not_parse_and_streaming_body_uses_linear_budget() {
    let mut t = Thought::new(String::new(), true, None);
    let line = "reasoning 中文 continues across lines\n";
    for _ in 0..3000 {
        t.delta(line);
    }
    assert!(t.content.is_none());
    t.expanded = true;
    t.parse();
    let initial = t.content.as_ref().unwrap().parsed_bytes();
    for _ in 0..3000 {
        t.delta(line);
    }
    t.delta("\n");
    let parsed = t.content.as_ref().unwrap().parsed_bytes();
    assert!(
        parsed <= line.len() * 6000 * 5,
        "{parsed}, initial {initial}"
    );
    assert_eq!(t.preview, preview(suffix(&t.source), true));
    assert_eq!(t.source.len(), line.len() * 6000 + 1);
}
#[test]
fn folding_a_previously_open_stream_defers_parsing_until_it_reopens() {
    let mut t = Thought::new("first\n\n".into(), true, None);
    t.expanded = true;
    t.parse();
    t.expanded = false;
    let parsed = t.content.as_ref().unwrap().parsed_bytes();
    for _ in 0..3000 {
        t.delta("next 中文\n\n");
    }
    assert_eq!(t.content.as_ref().unwrap().parsed_bytes(), parsed);
    assert!(t.consumed < t.source.len());
    t.expanded = true;
    t.parse();
    assert_eq!(t.consumed, t.source.len());
    let copied = t.selection_text(range([5, 0, 0], 0, [5, u64::MAX, u64::MAX], usize::MAX), 5);
    assert_eq!(copied.matches("next 中文").count(), 3000);
    assert!(copied.starts_with("first\n"));
}
#[test]
fn completed_snapshots_preserve_disclosure_and_markdown_structure() {
    let mut t = Timeline::default();
    t.set(item(5, "draft", true));
    t.thoughts.get_mut("5").unwrap().expanded = true;
    t.set(item(
        5,
        "**Done**\n\n| A | B |\n| - | - |\n| 中文 | $x$ |\n\n```rust\nlet n = 2;\n```\n\n$$x^2$$",
        false,
    ));
    let thought = t.thoughts.get_mut("5").unwrap();
    assert!(thought.expanded && !thought.streaming);
    thought.parse();
    let rows = &thought.content.as_ref().unwrap().rows;
    assert!(
        rows.iter()
            .any(|r| matches!(r.block.content(), Block::Table(_, true)))
    );
    assert!(
        rows.iter()
            .any(|r| matches!(r.block.content(), Block::Highlighted(_)))
    );
    assert!(
        rows.iter()
            .any(|r| matches!(r.block.content(), Block::Formula(_)))
    );
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.thought_rows.len(), 1);
}
#[test]
fn a_long_whitespace_prefix_cannot_hide_completed_content() {
    let mut t = Thought::new(" ".repeat(5000), false, None);
    assert!(t.first_text.is_none());
    t.delta("important 中文");
    assert!(t.first_text.is_some());
    assert_eq!(t.preview, "important 中文");
    let t = Thought::new(format!("{}important 中文", " ".repeat(5000)), false, None);
    assert_eq!(t.preview, "important 中文");
}
#[test]
fn late_delta_after_a_completed_snapshot_keeps_all_existing_text() {
    let mut t = Thought::new("中文 first".into(), false, None);
    t.expanded = true;
    t.parse();
    t.delta(" + tail");
    let text = t.selection_text(range([5, 0, 0], 0, [5, u64::MAX, u64::MAX], usize::MAX), 5);
    assert_eq!(text, "中文 first + tail");
}
#[test]
fn issue_numbers_and_separate_bold_spans_remain_in_the_body() {
    for text in ["#123 is open", "####### too deep", "**one** and **two**"] {
        let thought = Thought::new(text.into(), false, None);
        assert!(thought.can_expand());
        assert_eq!(thought.body(), 0);
    }
    assert_eq!(title("## **Heading**\nbody"), Some(("Heading".into(), 15)));
}
#[test]
fn titled_body_uses_the_same_offsets_before_and_after_paint() {
    let mut t = Thought::new("**Title**\n\n正文".into(), false, None);
    let words = range([5, 0, 0], 0, [5, 0, 0], "正文".len());
    t.open();
    assert_eq!(t.selection_text(words, 5), "正文");
    assert!(t.content.is_none());
    t.parse();
    assert_eq!(t.selection_text(words, 5), "正文");
    t.delta(" tail");
    assert_eq!(t.preview, "正文 tail");
    assert!(!Thought::new("# Title\n\n".into(), false, None).can_expand());
}
#[test]
fn cross_block_copy_includes_open_reasoning_and_excludes_closed_details() {
    let mut t = Timeline::default();
    t.set(Item {
        id: "before".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: "before".into(),
            streaming: false,
        },
    });
    t.set(item(2, "中文 alpha\n\nsecond paragraph", false));
    t.set(Item {
        id: "after".into(),
        ordinal: 3,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: "after".into(),
            streaming: false,
        },
    });
    t.projection.expand(1);
    let all = range([1, 0, 0], 0, [3, 0, 0], usize::MAX);
    assert_eq!(t.selection_text(all), "before\nafter");
    t.thoughts.get_mut("2").unwrap().expanded = true;
    assert_eq!(
        t.selection_text(all),
        "before\n中文 alpha\nsecond paragraph\nafter"
    );
    assert_eq!(
        t.selection_text(range([2, 0, 0], 3, [3, 0, 0], 2)),
        "文 alpha\nsecond paragraph\naf"
    );
    assert_eq!(
        t.selection_text(range([1, 0, 0], 3, [2, 1, 0], 6)),
        "ore\n中文 alpha\nsecond"
    );
    assert_eq!(t.position(2, 1), 1);
    assert_eq!(t.selection_text(range([1, 0, 0], 6, [2, 0, 0], 3)), "\n中");
    assert_eq!(
        t.selection_text(range([1, 0, 0], 0, [2, 0, 0], 0)),
        "before\n"
    );
}
/// The rows of code of the thought, and the row of the control below them with what it hides.
fn long_code(t: &mut Timeline) -> (usize, Option<(usize, usize)>) {
    let thought = t.thoughts.get_mut("5").unwrap();
    thought.parse();
    let rows = &thought.content.as_ref().unwrap().rows;
    let lines = rows.iter();
    let lines = lines.filter(|row| matches!(row.block.content(), Block::Highlighted(_)));
    let control = rows.iter().find_map(|row| match row.block.content() {
        Block::CodeFold(hidden) => Some((row.part, *hidden)),
        _ => None,
    });
    (lines.count(), control)
}
#[test]
fn long_code_in_a_thought_opens_folds_and_stays_as_it_is_through_updates() {
    for lines in [20, 21] {
        let text = ["```text\n", &"code\n".repeat(lines), "```\n\nunique target"].concat();
        let mut t = Timeline::default();
        t.set(item(5, &text, false));
        t.thoughts.get_mut("5").unwrap().expanded = true;
        if lines == 20 {
            assert_eq!(long_code(&mut t), (20, None));
            continue;
        }
        assert_eq!(long_code(&mut t), (12, Some((13, 9))));
        // The words below the code are the last row, which moves.
        let words = |part| range([5, part, 0], 0, [5, part, 0], "unique target".len());
        assert_eq!(t.track_selection(Some(words(15))), None);
        t.toggle_code(5, 13);
        assert_eq!(long_code(&mut t), (21, Some((22, 0))));
        assert_eq!(t.track_selection(Some(words(15))), Some(Some(words(24))));
        let bytes = t.thoughts["5"].cache_text_bytes(usize::MAX).unwrap();
        t.set(item(5, &text, false));
        let pending = &t.thoughts["5"];
        assert_eq!(pending.cache_text_bytes(bytes), None);
        assert_eq!(pending.selection_text(words(24), 5), "unique target");
        assert!(pending.content.is_none());
        assert_eq!(long_code(&mut t), (21, Some((22, 0))), "it stays open");
        assert_eq!(t.rows.len(), 1);
        t.track_selection(Some(words(24)));
        t.toggle_code(5, 22);
        assert_eq!(long_code(&mut t), (12, Some((13, 9))));
        assert_eq!(t.track_selection(Some(words(24))), Some(Some(words(15))));
        t.set(item(5, &text, false));
        assert_eq!(long_code(&mut t), (12, Some((13, 9))), "it stays folded");
    }
}
#[cfg(windows)]
mod render {
    use super::*;
    use cpui::{App, accesskit::Role};
    struct Fixture {
        thought: Thought,
        math: Math,
        images: Images,
        width: cpui::Sizing,
    }
    impl App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::json!({"language":"zh","theme":"light"}), false);
            ui.column().w(self.width).h_fill().gap(0).children(|ui| {
                self.thought.show(
                    ui,
                    &mut self.math,
                    &mut self.images,
                    "C:/fixture",
                    (crate::timeline_view::main_document("fixture"), 5),
                    Place {
                        current: true,
                        step: false,
                    },
                );
                ui.button("Neighbor");
            });
        }
    }
    fn fixture(text: String, streaming: bool) -> Fixture {
        Fixture {
            thought: Thought::new(text, streaming, Some(1000000)),
            math: Math::default(),
            images: Images::default(),
            width: cpui::Sizing::FILL,
        }
    }
    fn value(d: &crate::test_driver::Driver<Fixture>, text: &str) -> bool {
        d.nodes().iter().any(|(_, n)| {
            n.value().is_some_and(|v| v.contains(text))
                || n.label().is_some_and(|v| v.contains(text))
        })
    }
    #[test]
    fn disclosure_exposes_state_and_short_body_sizes_without_covering_neighbor() {
        let mut d = crate::test_driver::Driver::with_size(
            fixture("**中文 short**\n\n先看边界".into(), false),
            640.,
            720.,
        );
        assert!(d.app.thought.content.is_none());
        // It goes by the line it starts with, and shows how it goes on.
        let label = "中文 short 先看边界";
        assert_eq!(d.node(Role::Button, label).is_expanded(), Some(false));
        d.click(Role::Button, label);
        for _ in 0..5 {
            d.frame();
        }
        assert_eq!(d.node(Role::Button, "中文 short").is_expanded(), Some(true));
        assert!(value(&d, "先看边界"));
        crate::render_tests::save(&d.r, "expanded-thought");
        assert!(
            d.app.thought.viewport > 0. && d.app.thought.viewport < 100.,
            "{}",
            d.app.thought.viewport
        );
        assert!(d.node(Role::Button, "Neighbor").bounds().unwrap().y1 < 180.);
        d.key(cpui::Key::Space);
        assert!(!d.app.thought.expanded);
    }
    #[test]
    fn long_body_is_virtual_and_streams_follow_until_the_user_scrolls_away() {
        let mut d = crate::test_driver::Driver::with_size(
            fixture((0..30000).map(|i| format!("line {i}\n\n")).collect(), true),
            640.,
            720.,
        );
        let title = format!("思考中 {}", d.app.thought.preview);
        d.click(Role::Button, &title);
        for _ in 0..6 {
            d.frame();
        }
        assert!(d.nodes().len() < 180, "{}", d.nodes().len());
        assert!(value(&d, "line 29999"));
        d.app.thought.delta("latest-tail\n\n");
        d.frame();
        d.frame();
        assert!(value(&d, "latest-tail"));
        d.ctx.input.pointer = Some((250., 160.));
        d.ctx.input.scroll = -200.;
        d.frame();
        d.frame();
        assert!(!value(&d, "latest-tail"));
        d.app.thought.delta("detached-tail\n\n");
        d.frame();
        d.frame();
        assert!(!value(&d, "detached-tail"));
        assert!(d.app.thought.viewport <= 384.);
    }
    #[test]
    fn assistive_expand_and_collapse_requests_change_the_disclosure_once() {
        use cpui::accesskit::{Action, ActionRequest, TreeId};
        let mut d = crate::test_driver::Driver::with_size(
            fixture("native accessible content".into(), false),
            640.,
            720.,
        );
        for (action, open, label) in [
            (Action::Expand, true, "思考 native accessible content"),
            (Action::Expand, true, "思考"),
            (Action::Collapse, false, "思考"),
            (Action::Collapse, false, "思考 native accessible content"),
        ] {
            let id = d.id(Role::Button, label);
            assert!(d.ctx.accessibility_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None
            }));
            d.frame();
            d.frame();
            assert_eq!(d.app.thought.expanded, open);
            let label = if open {
                "思考"
            } else {
                "思考 native accessible content"
            };
            assert_eq!(d.node(Role::Button, label).is_expanded(), Some(open));
        }
    }
    #[test]
    fn streaming_prose_reflows_when_only_the_pane_width_changes() {
        let mut page = fixture("**Heading**\n\n- First\n- Second".into(), true);
        page.thought.open();
        let mut d = crate::test_driver::Driver::with_size(page, 760., 720.);
        d.app.thought.delta(&" more words".repeat(12));
        let mut height = |width| {
            d.app.width = cpui::Sizing::Fixed(width);
            for _ in 0..4 {
                d.frame();
            }
            assert!(value(&d, "Second more words"));
            d.app.thought.viewport
        };
        let wide = height(720.);
        assert!(height(320.) > wide);
        assert_eq!(height(720.), wide);
    }
    #[test]
    fn markdown_tables_use_the_full_inner_width_above_their_separator() {
        let mut d = crate::test_driver::Driver::with_size(
            fixture(
                "| Left | Right |\n| - | - |\n| first | second |".into(),
                false,
            ),
            640.,
            720.,
        );
        let title = format!("思考 {}", d.app.thought.preview);
        d.click(Role::Button, &title);
        for _ in 0..6 {
            d.frame();
        }
        let right = d
            .nodes()
            .into_iter()
            .find(|(_, n)| n.value() == Some("Right") || n.label() == Some("Right"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            right.x0 >= 320.,
            "column starts before inner midpoint: {right:?}"
        );
        assert!(d.app.thought.viewport < 180.);
    }
    #[test]
    fn completed_long_reasoning_opens_at_the_start() {
        let mut d = crate::test_driver::Driver::with_size(
            fixture((0..30000).map(|i| format!("line {i}\n\n")).collect(), false),
            640.,
            720.,
        );
        let title = format!("思考 {}", d.app.thought.preview);
        d.click(Role::Button, &title);
        for _ in 0..6 {
            d.frame();
        }
        assert!(value(&d, "line 0"));
        assert!(!value(&d, "line 29999"));
        assert!(d.nodes().len() < 180);
    }
    #[test]
    fn final_snapshot_preserves_the_detached_reading_position() {
        let text: String = (0..30000).map(|i| format!("line {i}\n\n")).collect();
        let mut d = crate::test_driver::Driver::with_size(fixture(text.clone(), true), 640., 720.);
        let title = format!("思考中 {}", d.app.thought.preview);
        d.click(Role::Button, &title);
        for _ in 0..6 {
            d.frame();
        }
        d.ctx.input.pointer = Some((250., 160.));
        d.ctx.input.scroll = -1500.;
        d.frame();
        d.frame();
        let visible = |d: &crate::test_driver::Driver<Fixture>| {
            d.nodes()
                .into_iter()
                .filter_map(|(_, n)| {
                    n.value()
                        .filter(|v| v.starts_with("line "))
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>()
        };
        let before = visible(&d);
        assert!(!before.is_empty());
        assert!(!value(&d, "line 29999"));
        let epoch = d.app.thought.disclosure_epoch;
        d.app.thought.update(text, false, Some(1000000));
        for _ in 0..4 {
            d.frame();
        }
        assert_eq!(d.app.thought.disclosure_epoch, epoch);
        assert_eq!(visible(&d), before);
    }
    #[test]
    fn reasoning_headers_fit_narrow_windows_at_large_text_scale() {
        for scale in [1., 1.5] {
            let mut d = crate::test_driver::Driver::with_size(
                fixture("中文🙂 very long reasoning ".repeat(500), false),
                640.,
                720.,
            );
            d.ctx.set_text_scale(cpui::TextScale::Fixed(scale));
            d.frame();
            let title = format!("思考 {}", d.app.thought.preview);
            let b = d.node(Role::Button, &title).bounds().unwrap();
            assert!(b.x0 >= 0. && b.x1 <= 640., "{scale}:{b:?}");
            d.click(Role::Button, &title);
            for _ in 0..4 {
                d.frame();
            }
            assert!(d.app.thought.viewport <= 384. * scale);
            assert!(d.node(Role::Button, "Neighbor").bounds().unwrap().y1 <= 720.);
        }
    }
}
