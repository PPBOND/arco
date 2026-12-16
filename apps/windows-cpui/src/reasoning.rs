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
        current: bool,
    ) -> Option<PaintAction> {
        let scale = ui.theme().text_scale;
        let can_expand = self.first_text.is_some();
        let streaming = self.streaming && current;
        self.show_header(ui, can_expand, streaming);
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
            .pl(23. * scale)
            .pr(6. * scale)
            .pt(6)
            .pb(12)
            .children(|ui| {
                let mut theme = ui.theme();
                let rail = if streaming {
                    crate::work_header::activity_color(ui).alpha(0.32)
                } else {
                    theme.muted_foreground.alpha(0.3)
                };
                ui.column()
                    .absolute()
                    .left(7. * scale)
                    .top(5)
                    .bottom(11)
                    .w(2)
                    .rounded(1)
                    .bg(rail)
                    .children(|_| {});
                theme.foreground = theme.foreground.mix(theme.muted_foreground, 0.65);
                ui.with_theme(theme, |ui| {
                    let rows = &content.rows;
                    ui.key(self.disclosure_epoch, |ui| {
                        let measured = Self::thought_rows(
                            ui,
                            rows,
                            (&mut action, math, images),
                            cwd,
                            (group, ordinal),
                            height,
                            streaming,
                        );
                        let measured = measured.min(limit);
                        if measured > 0. && (measured - self.viewport).abs() > 0.01 {
                            self.viewport = measured;
                            ui.request_repaint_after(std::time::Duration::ZERO);
                        }
                    });
                });
            });
        action
    }

    fn show_header(&mut self, ui: &mut Ui<'_>, can_expand: bool, streaming: bool) {
        let caption = assets::t(if streaming {
            "item.thinking"
        } else {
            "item.thought"
        });
        let label = if self.expanded || !can_expand {
            std::borrow::Cow::Borrowed(caption)
        } else {
            std::borrow::Cow::Owned(format!("{caption} {}", self.preview))
        };
        let expanded = self.expanded;
        let r = crate::work_header::Header {
            hint: Some(&self.preview),
            name: &label,
            shown: caption,
            icon: "sparkles",
            spinning: false,
            icon_color: if streaming {
                crate::work_header::activity_color(ui)
            } else {
                ui.theme().muted_foreground
            },
            expanded: can_expand.then_some(expanded),
            clock: self.clock.as_deref(),
        }
        .activity(ui, |ui| {
            if !expanded && can_expand {
                ui.text(&self.preview)
                    .text_size(12.5)
                    .muted()
                    .w_fill()
                    .truncate();
            }
        });
        if r.clicked() && can_expand {
            self.expanded = !self.expanded;
            if self.expanded {
                self.disclosure_epoch = self.disclosure_epoch.wrapping_add(1);
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    }

    fn thought_rows(
        ui: &mut Ui<'_>,
        rows: &imbl::Vector<crate::timeline::Row>,
        (action, math, images): (&mut Option<PaintAction>, &mut Math, &mut Images),
        cwd: &str,
        (group, ordinal): (&str, u64),
        height: f32,
        streaming: bool,
    ) -> f32 {
        let list = ui
            .list(rows.len())
            .estimated_row_height(28)
            .w(cpui::Sizing::FILL)
            .h(height);
        let list = if streaming { list.stick_to_end() } else { list };
        let list = list.row_key(|i| rows[i].part).show(|ui, i| {
            let row = &rows[i];
            let near = |at: Option<usize>| at.and_then(|at| rows.get(at)).map(|near| &near.block);
            let line =
                if !streaming && matches!(row.block.content(), crate::document::Block::Live(_)) {
                    crate::CodeLine::Quiet
                } else {
                    crate::CodeLine::of(
                        near(i.checked_sub(1)),
                        &row.block,
                        near(Some(i + 1)),
                        near(Some(i + 2)),
                    )
                };
            let next = Self::paint_thought(ui, row, math, images, cwd, (group, ordinal), line);
            if next.is_some() {
                *action = next;
            }
        });
        ui.list_content_height(&list)
    }
    fn paint_thought(
        ui: &mut Ui<'_>,
        row: &crate::timeline::Row,
        math: &mut Math,
        images: &mut Images,
        cwd: &str,
        (group, ordinal): (&str, u64),
        line: crate::CodeLine,
    ) -> Option<PaintAction> {
        ui.selection_block(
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
                        crate::BlockStyle::Reasoning,
                        line,
                    );
                });
                action
            },
        )
    }
}

#[cfg(test)]
mod tests;
