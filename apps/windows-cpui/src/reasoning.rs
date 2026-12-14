use crate::{PaintAction, assets, inline_images::Images, math::Math, timeline::Timeline};
use arco_proto::{Item, ItemKind};
use cpui::{SelectionPoint, SelectionRange, Ui};

const TAIL_UNITS: usize = 4096;
const BODY_ID: &str = "reasoning-body";

pub(crate) struct Thought {
    pub content: Option<Box<Timeline>>,
    source: String,
    first_text: Option<usize>,
    consumed: usize,
    pub expanded: bool,
    pub streaming: bool,
    pub preview: String,
    clock: Option<String>,
    tail: String,
    viewport: f32,
    disclosure_epoch: u64,
}
fn suffix(text: &str) -> &str {
    let mut units = 0;
    let mut start = text.len();
    for (at, c) in text.char_indices().rev() {
        let n = c.len_utf16();
        if units + n > TAIL_UNITS {
            break;
        }
        units += n;
        start = at;
    }
    &text[start..]
}
fn prefix(text: &str) -> &str {
    let mut units = 0;
    let mut end = 0;
    for (at, c) in text.char_indices() {
        let n = c.len_utf16();
        if units + n > TAIL_UNITS {
            break;
        }
        units += n;
        end = at + c.len_utf8();
    }
    &text[..end]
}
fn flat(text: &str) -> String {
    text.replace("**", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn preview(text: &str, streaming: bool) -> String {
    if !streaming {
        return flat(prefix(text));
    }
    if let Some(heading) = text.lines().rev().find_map(|line| {
        let line = line.trim_matches([' ', '\t', '\r']);
        line.strip_prefix("**")?
            .strip_suffix("**")
            .filter(|s| !s.is_empty())
    }) {
        return flat(heading);
    }
    let mut current = String::new();
    let mut last = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                last = std::mem::take(&mut current);
            }
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(line);
        }
    }
    let paragraph = flat(if current.is_empty() { &last } else { &current });
    let mut start = 0;
    let mut previous = 0;
    let mut chars = paragraph.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if let Some(&(_, next)) = chars.peek()
            && ("。！？".contains(c) || ".!?".contains(c) && next == ' ')
        {
            previous = start;
            start = at + c.len_utf8();
        }
    }
    let last = paragraph[start..].trim();
    if start > 0 && last.encode_utf16().count() < 12 {
        paragraph[previous..].trim().into()
    } else {
        last.into()
    }
}
impl Thought {
    pub(crate) fn cache_text_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        for text in [&self.source, &self.preview, &self.tail] {
            budget.string(text)?;
        }
        if let Some(clock) = &self.clock {
            budget.string(clock)?;
        }
        Some(budget.finish())
    }
    pub fn new(text: String, streaming: bool, ts: Option<i64>) -> Self {
        let tail = if streaming {
            suffix(&text).to_owned()
        } else {
            String::new()
        };
        let first_text = text.find(|c: char| !c.is_whitespace());
        let preview = preview(
            if streaming {
                &tail
            } else {
                &text[first_text.unwrap_or(text.len())..]
            },
            streaming,
        );
        let clock = ts.filter(|ts| *ts != 0).map(crate::tool_log::clock);
        Self {
            content: None,
            source: text,
            first_text,
            consumed: 0,
            expanded: false,
            streaming,
            preview,
            clock,
            tail,
            viewport: 0.,
            disclosure_epoch: 0,
        }
    }
    pub fn update(&mut self, text: String, streaming: bool, ts: Option<i64>) {
        let mut fresh = Self::new(text, streaming, ts);
        fresh.expanded = self.expanded;
        fresh.disclosure_epoch = self.disclosure_epoch;
        fresh.viewport = self.viewport;
        *self = fresh;
    }
    fn parse(&mut self) {
        if let Some(content) = &mut self.content {
            if self.consumed >= self.source.len() {
                return;
            }
            if !content.has_stream(BODY_ID) {
                content.set(Item {
                    id: BODY_ID.into(),
                    ordinal: 0,
                    ts: None,
                    turn_id: None,
                    kind: ItemKind::AgentMessage {
                        text: self.source[..self.consumed].to_owned(),
                        streaming: true,
                    },
                });
            }
            content.delta(BODY_ID, &self.source[self.consumed..]);
            self.consumed = self.source.len();
        } else {
            let mut content = Timeline::default();
            content.set(Item {
                id: BODY_ID.into(),
                ordinal: 0,
                ts: None,
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: self.source.clone(),
                    streaming: self.streaming,
                },
            });
            self.content = Some(Box::new(content));
            self.consumed = self.source.len();
        }
    }
    pub fn delta(&mut self, text: &str) {
        if self.first_text.is_none() {
            self.first_text = text
                .find(|c: char| !c.is_whitespace())
                .map(|at| self.source.len() + at);
        }
        self.source.push_str(text);
        if self.expanded {
            self.parse();
        }
        if self.streaming {
            if text.encode_utf16().count() >= TAIL_UNITS {
                self.tail = suffix(text).to_owned();
            } else {
                self.tail.push_str(text);
                let start = self.tail.len() - suffix(&self.tail).len();
                self.tail.drain(..start);
            }
            self.preview = preview(&self.tail, true);
        } else {
            self.preview = preview(
                &self.source[self.first_text.unwrap_or(self.source.len())..],
                false,
            );
        }
    }
    pub fn selection_text(&self, range: SelectionRange, ordinal: u64) -> String {
        let point = |point: SelectionPoint, start: bool| {
            if point.order[0] == ordinal {
                SelectionPoint {
                    order: [0, point.order[1], point.order[2]],
                    byte: point.byte,
                }
            } else {
                SelectionPoint {
                    order: if start {
                        [0, 0, 0]
                    } else {
                        [0, u64::MAX, u64::MAX]
                    },
                    byte: if start { 0 } else { usize::MAX },
                }
            }
        };
        let range = SelectionRange {
            start: point(range.start, true),
            end: point(range.end, false),
        };
        if let Some(content) = &self.content
            && self.consumed == self.source.len()
        {
            content.selection_text(range)
        } else {
            let mut content = Timeline::default();
            content.set(Item {
                id: BODY_ID.into(),
                ordinal: 0,
                ts: None,
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: self.source.clone(),
                    streaming: self.streaming,
                },
            });
            content.selection_text(range)
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        math: &mut Math,
        images: &mut Images,
        cwd: &str,
        group: &str,
        ordinal: u64,
    ) -> Option<PaintAction> {
        let scale = ui.theme().text_scale;
        let can_expand = self.first_text.is_some();
        let caption = assets::t(if self.streaming {
            "item.thinking"
        } else {
            "item.thought"
        });
        let label = if self.expanded || !can_expand {
            caption.to_owned()
        } else {
            format!("{caption} {}", self.preview)
        };
        let expanded = self.expanded;
        let r = crate::work_header::Header {
            hint: Some(&self.preview),
            name: &label,
            shown: &label,
            icon: "lightbulb",
            spinning: false,
            icon_color: crate::work_header::token("iconMuted"),
            expanded: can_expand.then_some(expanded),
            clock: self.clock.as_deref(),
        }
        .show(
            ui,
            |ui| {
                let foreground = ui.theme().foreground.alpha(0.8);
                let muted = ui.theme().muted_foreground;
                ui.rich_text::<()>(|rich| {
                    rich.text(caption).text_color(foreground);
                    if !expanded && can_expand {
                        rich.text(format!(" {}", self.preview)).text_color(muted);
                    }
                })
                .text_size(14.)
                .line_height(22.75)
                .w_fill()
                .truncate();
            },
            |_| {},
        );
        if r.clicked() && can_expand {
            self.expanded = !self.expanded;
            if self.expanded {
                self.disclosure_epoch = self.disclosure_epoch.wrapping_add(1);
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if !self.expanded || !can_expand {
            return None;
        }
        self.parse();
        let content = self.content.as_ref().unwrap();
        let limit = 384. * scale;
        let height = if self.viewport > 0. {
            self.viewport.min(limit)
        } else {
            (content.rows.len() as f32 * 28. * scale).clamp(28. * scale, limit)
        };
        let mut action = None;
        ui.column()
            .w_fill()
            .pl(28. * scale)
            .pt(4)
            .pb(6)
            .children(|ui| {
                let mut theme = ui.theme();
                theme.foreground = theme.muted_foreground;
                ui.with_theme(theme, |ui| {
                    let rows = &content.rows;
                    ui.key(self.disclosure_epoch, |ui| {
                        let list = ui
                            .list(rows.len())
                            .estimated_row_height(28)
                            .w(cpui::Sizing::FILL)
                            .h(height);
                        let list = if self.streaming {
                            list.stick_to_end()
                        } else {
                            list
                        };
                        let list = list.row_key(|i| rows[i].part).show(|ui, i| {
                            let row = &rows[i];
                            let near = |at: Option<usize>| {
                                at.and_then(|at| rows.get(at)).map(|near| &near.block)
                            };
                            let line = crate::CodeLine::of(
                                near(i.checked_sub(1)),
                                &row.block,
                                near(Some(i + 1)),
                                near(Some(i + 2)),
                            );
                            let next = ui.selection_block(
                                ("conversation", group),
                                [ordinal, row.part as u64, 0],
                                |ui| {
                                    let mut action = None;
                                    ui.column().w_fill().gap(0).children(|ui| {
                                        action = crate::paint_block_sized(
                                            ui,
                                            &row.block,
                                            math,
                                            images,
                                            cwd,
                                            Some(14.),
                                            line,
                                        );
                                    });
                                    action
                                },
                            );
                            if next.is_some() {
                                action = next;
                            }
                        });
                        let measured = ui.list_content_height(&list).min(limit);
                        if measured > 0. && (measured - self.viewport).abs() > 0.01 {
                            self.viewport = measured;
                            ui.request_repaint_after(std::time::Duration::ZERO);
                        }
                    });
                });
            });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Block;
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
        assert!(thought.tail.encode_utf16().count() <= TAIL_UNITS);
        assert!(thought.preview.is_char_boundary(thought.preview.len()));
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
        assert!(t.tail.encode_utf16().count() <= TAIL_UNITS);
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
        t.set(item(5, "**Done**\n\n| A | B |\n| - | - |\n| 中文 | $x$ |\n\n```rust\nlet n = 2;\n```\n\n$$x^2$$", false));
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
    #[cfg(windows)]
    mod render {
        use super::*;
        use cpui::{App, accesskit::Role};
        struct Fixture {
            thought: Thought,
            math: Math,
            images: Images,
        }
        impl App for Fixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&serde_json::json!({"language":"zh","theme":"light"}), false);
                ui.column().fill().gap(0).children(|ui| {
                    self.thought.show(
                        ui,
                        &mut self.math,
                        &mut self.images,
                        "C:/fixture",
                        "fixture",
                        5,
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
                fixture("**中文 short**".into(), false),
                640.,
                720.,
            );
            assert!(d.app.thought.content.is_none());
            assert_eq!(
                d.node(Role::Button, "思考 中文 short").is_expanded(),
                Some(false)
            );
            d.click(Role::Button, "思考 中文 short");
            for _ in 0..5 {
                d.frame();
            }
            assert_eq!(d.node(Role::Button, "思考").is_expanded(), Some(true));
            assert!(value(&d, "中文 short"));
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
            let mut d =
                crate::test_driver::Driver::with_size(fixture(text.clone(), true), 640., 720.);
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
}
