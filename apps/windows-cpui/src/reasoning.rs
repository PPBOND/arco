use crate::{
    PaintAction, assets, document::Block, inline_images::Images, math::Math, timeline::Timeline,
};
use arco_proto::{Item, ItemKind};
use cpui::{SelectionPoint, SelectionRange, Ui};

const TAIL_UNITS: usize = 4096;
const BODY_ID: &str = "reasoning-body";
/// How large the words of a thought are.
pub(crate) const TEXT_SIZE: f32 = 13.;

/// Where a thought shows: as what the agent does now, or as a step of an open group.
#[derive(Clone, Copy, Default)]
pub(crate) struct Place {
    pub current: bool,
    pub step: bool,
}

pub(crate) struct Thought {
    pub content: Option<Box<Timeline>>,
    source: String,
    /// First non-whitespace byte of the body, excluding the title shown in the header.
    first_text: Option<usize>,
    consumed: usize,
    pub expanded: bool,
    pub streaming: bool,
    pub preview: String,
    /// The line in bold that a finished thought starts with, and where what follows it begins.
    title: Option<(String, usize)>,
    clock: Option<String>,
    viewport: f32,
    disclosure_epoch: u64,
    /// The row of the body whose code was just opened or folded. The timeline takes it.
    pub(crate) fold: Option<usize>,
    /// The code that was open in a body that is not parsed again yet.
    code_open: crate::timeline::CodeOpen,
}
fn suffix(text: &str) -> &str {
    if text.len() <= TAIL_UNITS {
        return text;
    }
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
        .filter(|name| !name.contains("**"))
        .or_else(|| {
            let name = bare.trim_start_matches('#');
            let level = bare.len() - name.len();
            ((1..=6).contains(&level) && name.starts_with([' ', '\t'])).then_some(name)
        })?;
    let name = flat(name);
    let fits = !name.is_empty() && name.chars().nth(120).is_none();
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
        self.first_text.is_some()
    }

    pub(crate) fn cache_text_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        budget.string(&self.source)?;
        budget.string(&self.preview)?;
        if let Some(clock) = &self.clock {
            budget.string(clock)?;
        }
        if let Some((title, _)) = &self.title {
            budget.string(title)?;
        }
        budget.add(
            self.code_open
                .capacity()
                .checked_mul(std::mem::size_of::<(u64, usize)>() + 32)?,
        )?;
        Some(budget.finish())
    }
    pub fn new(text: String, streaming: bool, ts: Option<i64>) -> Self {
        let title = if streaming { None } else { title(&text) };
        let first_text = match &title {
            Some((_, next)) => (*next < text.len()).then_some(*next),
            None => text.find(|c: char| !c.is_whitespace()),
        };
        let preview = preview(
            if streaming {
                suffix(&text)
            } else {
                &text[first_text.unwrap_or(text.len())..]
            },
            streaming,
        );
        let clock = ts.filter(|ts| *ts != 0).map(crate::tool_log::clock);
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
            viewport: 0.,
            disclosure_epoch: 0,
            fold: None,
            code_open: Default::default(),
        }
    }
    pub fn update(&mut self, text: String, streaming: bool, ts: Option<i64>) {
        let mut fresh = Self::new(text, streaming, ts);
        fresh.expanded = self.expanded;
        fresh.disclosure_epoch = self.disclosure_epoch;
        fresh.viewport = self.viewport;
        fresh.code_open = match &mut self.content {
            Some(content) => content.take_code_open(),
            None => std::mem::take(&mut self.code_open),
        };
        *self = fresh;
    }
    fn body_timeline(&self, open: crate::timeline::CodeOpen) -> Timeline {
        let mut content = Timeline::default();
        content.keep_code_open(open);
        content.set(Item {
            id: BODY_ID.into(),
            ordinal: 0,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                text: self.source[self.body()..].to_owned(),
                streaming: self.streaming,
            },
        });
        content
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
            let open = std::mem::take(&mut self.code_open);
            self.content = Some(Box::new(self.body_timeline(open)));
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
            self.preview = preview(suffix(&self.source), true);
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
            self.body_timeline(self.code_open.clone())
                .selection_text(range)
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        math: &mut Math,
        images: &mut Images,
        cwd: &str,
        (group, ordinal): (crate::timeline_view::Document<'_>, u64),
        place: Place,
    ) -> Option<PaintAction> {
        let scale = ui.theme().text_scale;
        let can_expand = self.can_expand();
        let streaming = self.streaming && place.current;
        crate::work_header::step_card(ui, self.expanded && can_expand, |ui| {
            self.show_header(ui, can_expand, streaming, place.step);
            if !self.expanded || !can_expand {
                return None;
            }
            self.parse();
            let content = self.content.as_ref().unwrap();
            // A code block already folds after its own preview. Give it room
            // for the fold control instead of placing one fold inside another.
            let code_first = content
                .rows
                .front()
                .is_some_and(|row| matches!(row.block.content(), Block::CodeHeader(..)));
            let full = code_first || ui.local(("thought-full", self.disclosure_epoch), || false);
            let limit = if full { 384. } else { 180. } * scale;
            let height = if self.viewport > 0. {
                self.viewport.min(limit)
            } else {
                (content.rows.len() as f32 * 28. * scale).clamp(28. * scale, limit)
            };
            let mut action = None;
            let fold = &mut self.fold;
            crate::work_header::divider(ui);
            ui.column()
                .w_fill()
                .pl(10)
                .pr(14)
                .pt(8)
                .pb(10)
                .gap(4)
                .children(|ui| {
                    let mut theme = ui.theme();
                    theme.foreground = theme.foreground.mix(theme.muted_foreground, 0.65);
                    ui.with_theme(theme, |ui| {
                        let rows = &content.rows;
                        ui.key(self.disclosure_epoch, |ui| {
                            let measured = Self::thought_rows(
                                ui,
                                rows,
                                (&mut action, fold, math, images),
                                cwd,
                                (group, ordinal),
                                height,
                                streaming,
                            );
                            let measured = measured.min(384. * scale);
                            if measured > 0. && (measured - self.viewport).abs() > 0.01 {
                                self.viewport = measured;
                                ui.request_repaint_after(std::time::Duration::ZERO);
                            }
                        });
                    });
                    if !code_first && self.viewport > 180. * scale {
                        let label = assets::t(if full {
                            "item.showLess"
                        } else {
                            "item.showFull"
                        });
                        if ui.button(label).small().ghost().clicked() {
                            ui.local_mut(
                                ("thought-full", self.disclosure_epoch),
                                || false,
                                |value| *value = !full,
                            );
                            ui.request_repaint();
                        }
                    }
                });
            action
        })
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
        let icon = Some(("sparkles", ink));
        let r = crate::work_header::Header {
            hint: Some(&self.preview),
            name: &label,
            icon,
            expanded: can_expand.then_some(expanded),
            clock: self.clock.as_deref(),
        };
        let title = |ui: &mut Ui<'_>, ink| {
            if named.is_some() {
                ui.text(assets::t("item.thought"))
                    .text_size(13.)
                    .text_color(ink);
                ui.text(caption).text_size(12.5).muted().truncate();
            } else {
                ui.text(caption).text_size(13.).text_color(ink).truncate();
            }
        };
        let r = r.show_step(ui, !step, 0., title, |ui| {
            if !expanded && can_expand && named.is_none() {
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
        (action, fold, math, images): (
            &mut Option<PaintAction>,
            &mut Option<usize>,
            &mut Math,
            &mut Images,
        ),
        cwd: &str,
        (group, ordinal): (crate::timeline_view::Document<'_>, u64),
        height: f32,
        streaming: bool,
    ) -> f32 {
        let list = ui.list(rows.len()).estimated_row_height(28).h(height);
        let list = if streaming { list.stick_to_end() } else { list };
        // The body has one message, so its parts are the list's default row indices.
        let list = list.show(|ui, i| {
            let row = &rows[i];
            debug_assert_eq!(row.part, i);
            let line = match row.block.content() {
                Block::CodeFold(_) => {
                    if crate::code_fold_row(ui, &row.block, TEXT_SIZE) == Some(true) {
                        *fold = Some(row.part);
                    }
                    return;
                }
                Block::Highlighted(_) => {
                    crate::CodeLine::before(rows.get(i + 1).map(|next| &next.block))
                }
                _ => crate::CodeLine::Inside,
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
        (group, ordinal): (crate::timeline_view::Document<'_>, u64),
        line: crate::CodeLine,
    ) -> Option<PaintAction> {
        ui.selection_block(group, [ordinal, row.part as u64, 0], |ui| {
            let mut paint = |ui: &mut Ui<'_>| {
                crate::paint_block_sized(
                    ui,
                    &row.block,
                    math,
                    images,
                    cwd,
                    crate::BlockStyle::Reasoning,
                    line,
                )
            };
            // Prose and markup already fill the row. A plain table stacks its separator below.
            match row.block {
                Block::Paragraph(..) | Block::Live(_) | Block::Markup { .. } => paint(ui),
                _ => ui.column().w_fill().gap(0).children(paint),
            }
        })
    }
}

#[cfg(test)]
mod tests;
