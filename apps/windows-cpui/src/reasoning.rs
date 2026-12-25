use crate::{PaintAction, assets, inline_images::Images, math::Math, timeline::Timeline};
use arco_proto::{Item, ItemKind};
use cpui::{SelectionPoint, SelectionRange, Ui};

const TAIL_UNITS: usize = 4096;
const BODY_ID: &str = "reasoning-body";

/// Where a thought shows: as what the agent does now, or as a step of an open group.
#[derive(Clone, Copy, Default)]
pub(crate) struct Place {
    pub current: bool,
    pub step: bool,
}

pub(crate) struct Thought {
    pub content: Option<Box<Timeline>>,
    source: String,
    first_text: Option<usize>,
    consumed: usize,
    pub expanded: bool,
    pub streaming: bool,
    pub preview: String,
    /// The line in bold that a finished thought starts with, and where what follows it begins.
    title: Option<(String, usize)>,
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
/// The line in bold, or the heading, that `text` starts with, and where the text goes on.
fn title(text: &str) -> Option<(String, usize)> {
    let start = text.len() - text.trim_start().len();
    let line = text[start..].split('\n').next()?;
    let bare = line.trim();
    let name = bare
        .strip_prefix("**")
        .and_then(|name| name.strip_suffix("**"))
        .or_else(|| {
            bare.strip_prefix('#')
                .map(|name| name.trim_start_matches('#'))
        })?;
    let name = flat(name);
    let fits = !name.is_empty() && !name.contains("**") && name.chars().nth(120).is_none();
    let next = (start + line.len() + 1).min(text.len());
    let next = next + text[next..].len() - text[next..].trim_start().len();
    fits.then_some((name, next))
}
impl Thought {
    /// Where the body starts: after the name, which the row already shows.
    fn body(&self) -> usize {
        self.title.as_ref().map_or(0, |(_, next)| *next)
    }

    /// Whether there is more to read than the name.
    fn can_expand(&self) -> bool {
        self.first_text.is_some() && self.body() < self.source.len()
    }

    pub(crate) fn cache_text_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        for text in [&self.source, &self.preview, &self.tail] {
            budget.string(text)?;
        }
        if let Some(clock) = &self.clock {
            budget.string(clock)?;
        }
        if let Some((title, _)) = &self.title {
            budget.string(title)?;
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
        let title = if streaming { None } else { title(&text) };
        // The row shows the name, then how the body starts.
        let preview = match &title {
            Some((_, next)) => flat(prefix(&text[*next..])),
            None => preview,
        };
        Self {
            title,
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
        let start = self.body();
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
                        text: self.source[start..self.consumed].to_owned(),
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
                    text: self.source[start..].to_owned(),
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
        (group, ordinal): (&str, u64),
        place: Place,
    ) -> Option<PaintAction> {
        let scale = ui.theme().text_scale;
        let can_expand = self.can_expand();
        let streaming = self.streaming && place.current;
        self.show_header(ui, can_expand, streaming, place.step);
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
        let inset = if place.step {
            crate::work_header::STEP_INSET
        } else {
            0.
        };
        ui.column()
            .w_fill()
            .pl(crate::work_header::TEXT * scale + inset)
            .pr(6. * scale)
            .pt(2)
            .pb(8)
            .children(|ui| {
                if !place.step {
                    crate::work_header::rail(ui);
                }
                let mut theme = ui.theme();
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

    /// Shows its text, as a click on its row does.
    pub(crate) fn open(&mut self) {
        if !self.expanded && self.can_expand() {
            self.expanded = true;
            self.disclosure_epoch = self.disclosure_epoch.wrapping_add(1);
        }
    }

    fn show_header(&mut self, ui: &mut Ui<'_>, can_expand: bool, streaming: bool, step: bool) {
        let named = self.title.as_ref().filter(|_| !streaming);
        let caption = named.map_or_else(
            || {
                assets::t(if streaming {
                    "item.thinking"
                } else {
                    "item.thought"
                })
            },
            |(name, _)| name.as_str(),
        );
        let label = if self.expanded || !can_expand {
            std::borrow::Cow::Borrowed(caption)
        } else {
            std::borrow::Cow::Owned(format!("{caption} {}", self.preview))
        };
        let expanded = self.expanded;
        let ink = if streaming {
            crate::activity::ink(ui)
        } else {
            ui.theme().muted_foreground
        };
        let icon = step.then_some(("sparkles", ink));
        let r = crate::work_header::Header {
            hint: Some(&self.preview),
            name: &label,
            icon,
            expanded: can_expand.then_some(expanded),
            clock: self.clock.as_deref(),
        };
        let title = |ui: &mut Ui<'_>, ink| {
            ui.text(caption).text_size(13.).text_color(ink).truncate();
        };
        let r = r.show(ui, 0., title, |ui| {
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
            let line = crate::CodeLine::before(rows.get(i + 1).map(|next| &next.block));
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
