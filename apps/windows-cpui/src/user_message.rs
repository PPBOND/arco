//! The user message bubble, which folds a long message as the original timeline does.

use crate::assets;
use cpui::{FontKind, Ui};
use std::collections::HashMap;

/// Presentation only. History, edits, and agent requests keep the original message.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Answer {
    #[serde(rename = "questionItemId", deserialize_with = "question_id")]
    _id: (),
    pub question: String,
    pub answer: String,
}

fn question_id<'de, D: serde::Deserializer<'de>>(de: D) -> Result<(), D::Error> {
    use serde::{Deserialize, de::Error};
    let key = String::deserialize(de)?;
    let (tool, item, _): (String, String, u32) =
        serde_json::from_str(&key).map_err(D::Error::custom)?;
    if tool != "request_user_input_async" || item.is_empty() {
        return Err(D::Error::custom("unknown question reference"));
    }
    Ok(())
}

pub(crate) fn answers(text: &str) -> Option<Vec<Answer>> {
    // Only a complete envelope qualifies. Keep pasted examples and malformed JSON verbatim.
    const OPEN: &str = "<send_user_message_question_reply>";
    const CLOSE: &str = "</send_user_message_question_reply>";
    if text.len() > 256 * 1024 || text.len() < OPEN.len() + CLOSE.len() {
        return None;
    }
    let body = text
        .trim_start()
        .strip_prefix(OPEN)?
        .trim_end()
        .strip_suffix(CLOSE)?;
    let rows: Vec<Answer> = serde_json::from_str(body).ok()?;
    (!rows.is_empty() && rows.len() <= 64 && rows.iter().all(|r| !r.answer.trim().is_empty()))
        .then_some(rows)
}

pub(crate) fn copy_text(text: &str) -> std::borrow::Cow<'_, str> {
    match answers(text) {
        Some(rows) => rows
            .into_iter()
            .flat_map(|r| [r.question, r.answer])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
        None => text.into(),
    }
}

pub(crate) fn answered_card(ui: &mut Ui<'_>, rows: &[Answer], owner: Option<(&str, u64, usize)>) {
    let theme = ui.theme();
    let (size, font) = assets::chat_style();
    let label_size = (size * 0.93).max(11.);
    let bg = theme
        .background
        .mix(theme.foreground, if theme.is_dark() { 0.09 } else { 0.045 });
    let muted = theme.muted_foreground.mix(theme.foreground, 0.14);
    let check = assets::icon_color_at(
        ui,
        "circle-check",
        false,
        crate::work_header::token("success"),
        16.,
    );
    ui.row()
        .w_fill()
        .items_start()
        .px(16)
        .py(14)
        .gap(11)
        .bg(bg)
        .rounded(11)
        .clip_children()
        .children(|ui| {
            ui.column().pt(2).children(|ui| {
                ui.image(&check).size(16, 16);
            });
            ui.column().w_fill().gap(8).children(|ui| {
                ui.text(assets::t("request.answered"))
                    .font_medium()
                    .text_size(label_size)
                    .line_height(label_size * 1.5);
                for (i, pair) in rows.iter().enumerate() {
                    ui.column().w_fill().gap(3).children(|ui| {
                        for (offset, text) in [&pair.question, &pair.answer].into_iter().enumerate()
                        {
                            if text.is_empty() {
                                continue;
                            }
                            let draw = |ui: &mut Ui<'_>| {
                                let px = if offset == 0 { label_size } else { size };
                                ui.text(text)
                                    .w_fill()
                                    .font(font)
                                    .text_size(px)
                                    .line_height(px * 1.55)
                                    .text_color(if offset == 0 { muted } else { theme.foreground })
                                    .selectable();
                            };
                            if let Some((group, ordinal, part)) = owner {
                                ui.selection_block(
                                    ("conversation", group),
                                    [ordinal, part as u64, (2 * i + offset) as u64],
                                    draw,
                                );
                            } else {
                                draw(ui);
                            }
                        }
                    });
                }
            });
        });
}

/// The original folds a message to 176 pixels (`max-h-44`)...
pub(crate) const FOLDED: f32 = 176.;
/// ...once it is more than 12 pixels taller; folding less would hide less than the fold takes.
const SLACK: f32 = 12.;
/// The fade over the last folded line, the original's `1.75rem` mask.
const FADE: f32 = 28.;

/// Each message's fold: how tall its text is at a bubble width, and whether the reader opened
/// it. The height comes from the layout already done for the frame, so nothing is measured
/// twice; it is kept so a message scrolled back into view folds at once instead of first
/// showing whole, and a resize refolds a message only once at the new width.
#[derive(Default)]
pub(crate) struct Folds {
    panels: HashMap<u64, std::collections::BTreeMap<usize, CodePanel>>,
    folds: HashMap<(u64, usize), Fold>,
    /// A find result in this message: it opens when shown, as the original reveals it.
    reveal: Option<u64>,
    /// A long code block's control clicked this frame, by item and row part; the timeline
    /// that owns the rows opens or folds it.
    pub(crate) code: Option<(u64, usize)>,
}

#[derive(Default)]
struct Fold {
    spans: Option<std::rc::Rc<Vec<Span>>>,
    /// The text it was measured for, by length: an edited message is measured again.
    bytes: usize,
    /// The bubble's maximum width and whether the text is taller than the fold there.
    tall: Option<(f32, (FontKind, u32, u64), bool)>,
    expanded: bool,
}

#[derive(Default)]
struct CodePanel {
    last: usize,
    metrics: (u32, u64),
    width: f32,
    offset: f32,
}

impl Folds {
    pub(crate) fn reveal(&mut self, ordinal: u64) {
        self.reveal = Some(ordinal);
    }
    pub(crate) fn install(&mut self, key: (u64, usize), bytes: usize, spans: Vec<Span>) {
        let fold = self.folds.entry(key).or_default();
        fold.spans = Some(std::rc::Rc::new(spans));
        fold.bytes = bytes;
        fold.tall = None;
    }

    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(
            self.folds
                .capacity()
                .checked_mul(std::mem::size_of::<Fold>() + 64)?,
        )?;
        for fold in self.folds.values() {
            if let Some(spans) = &fold.spans {
                budget.add(spans.capacity().checked_mul(std::mem::size_of::<Span>())?)?;
                for span in spans.iter() {
                    budget.string(&span.body)?;
                    if let Some(link) = &span.link {
                        budget.string(link)?;
                    }
                }
            }
        }
        for panels in self.panels.values() {
            budget.add(
                64 + panels
                    .len()
                    .checked_mul(std::mem::size_of::<CodePanel>() + 64)?,
            )?;
        }
        Some(budget.finish())
    }

    pub(crate) fn invalidate(&mut self, ordinal: u64, parts: usize) {
        self.panels.remove(&ordinal);
        for part in 0..parts {
            if let Some(fold) = self.folds.get_mut(&(ordinal, part)) {
                fold.spans = None;
                fold.tall = None;
            }
        }
    }

    pub(crate) fn unwrapped<R>(
        &mut self,
        ui: &mut Ui<'_>,
        rows: &imbl::Vector<crate::timeline::Row>,
        at: usize,
        runs: &[crate::document::Run],
        size: f32,
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> R {
        use crate::document::Block;
        let row = &rows[at];
        let panels = self.panels.entry(row.ordinal).or_default();
        // A virtual row may appear before its header. Walk back only through unindexed lines.
        let previous = panels
            .range(..=row.part)
            .next_back()
            .map(|(&start, p)| (start, p.last));
        let first = at - row.part;
        let mut start = row.part;
        while start > 0 {
            if let Some((known, last)) = previous
                && start <= last + 1
            {
                start = known;
                break;
            }
            if !matches!(
                rows[first + start - 1].block.content(),
                Block::Highlighted(_)
            ) {
                break;
            }
            start -= 1;
        }
        let panel = panels.entry(start).or_default();
        panel.last = panel.last.max(row.part);
        let size = ui.theme().text_size(size * 0.9);
        let metrics = (size.to_bits(), ui.font_system().revision());
        if panel.metrics != metrics {
            panel.metrics = metrics;
            panel.width = 0.;
            panel.offset = 0.;
        }
        let mut natural = ui.local_mut(
            "code-line-width",
            || None::<((u32, u64), Vec<String>, f32)>,
            |old| {
                old.as_ref()
                    .filter(|(key, text, _)| {
                        *key == metrics
                            && text
                                .iter()
                                .map(String::as_str)
                                .eq(runs.iter().map(|r| r.text.as_str()))
                    })
                    .map(|v| v.2)
            },
        );
        if natural.is_none() {
            let font = cpui::Font::new(FontKind::Mono, size);
            let width = runs
                .iter()
                .map(|run| ui.font_system().measure(font, &run.text))
                .sum::<f32>()
                .ceil()
                + 26.;
            let text = runs.iter().map(|run| run.text.clone()).collect::<Vec<_>>();
            ui.local_mut(
                "code-line-width",
                || None,
                |cache| *cache = Some((metrics, text, width)),
            );
            natural = Some(width);
        }
        let natural = natural.unwrap();
        if natural > panel.width {
            panel.width = natural;
            ui.request_repaint();
        }
        let viewport = ui.available_width();
        let width = panel.width.max(viewport);
        let last = !rows.get(at + 1).is_some_and(|next| {
            next.ordinal == row.ordinal && matches!(next.block.content(), Block::Highlighted(_))
        });
        let (result, area) = ui
            .scroll()
            .flex_row()
            .w_fill()
            .gap(0)
            .scrollbar(if last {
                cpui::Scrollbar::Hover
            } else {
                cpui::Scrollbar::Never
            })
            .children_with_response(|ui| ui.column().w(width).children(draw));
        let observed = ui.local("code-line-pan", || None::<((u32, u64), f32)>);
        let actual = ui.scroll_offset(&area);
        if let Some((key, old)) = observed
            && key == metrics
            && let Some(layout) = ui.scroll_metrics(&area)
            && (actual - old.min(layout.max_offset())).abs() > 0.5
        {
            panel.offset = actual;
            ui.request_repaint();
        }
        panel.offset = panel.offset.min(width - viewport);
        if ui.scroll_metrics(&area).is_none() || (actual - panel.offset).abs() > 0.5 {
            ui.set_scroll_offset(&area, panel.offset);
        }
        ui.local_mut(
            "code-line-pan",
            || None,
            |position| *position = Some((metrics, panel.offset)),
        );
        result
    }
}

pub(crate) struct Span {
    range: std::ops::Range<usize>,
    link: Option<String>,
    body: String,
}

pub(crate) fn spans(text: &str) -> Vec<Span> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    if !text.contains(['`', '[', '<', '~']) {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut events = Parser::new(text).into_offset_iter();
    while let Some((event, range)) = events.next() {
        let (link, mut body) = match event {
            Event::Code(code) => (None, code.into_string()),
            Event::Start(tag @ (Tag::Link { .. } | Tag::CodeBlock(_))) => {
                let link = if let Tag::Link { dest_url, .. } = tag {
                    Some(dest_url.into_string())
                } else {
                    None
                };
                let mut body = String::new();
                for (inner, _) in events.by_ref() {
                    match inner {
                        Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) => body.push_str(&s),
                        Event::SoftBreak | Event::HardBreak => body.push('\n'),
                        Event::End(TagEnd::Link | TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                if link.is_none() && body.ends_with('\n') {
                    body.pop();
                }
                (link, body)
            }
            _ => continue,
        };
        if body.is_empty() {
            body.push_str(&text[range.clone()]);
        }
        spans.push(Span { range, link, body });
    }
    spans
}

pub(crate) fn visible_text(text: &str) -> String {
    let mut output = String::new();
    let mut start = 0;
    for span in spans(text) {
        output.push_str(&text[start..span.range.start]);
        output.push_str(&span.body);
        start = span.range.end;
    }
    output.push_str(&text[start..]);
    output
}

#[test]
fn user_markdown_spans_keep_unicode_source_ranges_and_skip_nested_syntax() {
    let text = "中文 [文档](https://example.com) and `代码`\n\n```rs\nlet s = 1;\n```";
    let spans = spans(text);
    assert_eq!(spans.len(), 3);
    assert_eq!(visible_text(text), "中文 文档 and 代码\n\nlet s = 1;");
    assert_eq!(visible_text("[`a.rs`](src/a.rs) & `text`"), "a.rs & text");
    assert_eq!(spans[0].link.as_deref(), Some("https://example.com"));
    assert_eq!(&text[spans[0].range.clone()], "[文档](https://example.com)");
    assert_eq!(&text[spans[1].range.clone()], "`代码`");
    assert!(text[spans[2].range.clone()].contains("let s = 1;"));
}

pub(crate) fn bubble(
    ui: &mut Ui<'_>,
    text: &str,
    size: f32,
    font: FontKind,
    mut folds: Option<(&mut Folds, (u64, usize))>,
) -> Option<String> {
    let palette = assets::current_palette();
    let surface = assets::color(&palette["messageSurface"]);
    let maximum = ui.available_width() * 0.8;
    let line = crate::typography::bubble(size, text);
    let padding = size.clamp(13., 18.);
    let metrics = (
        font,
        ui.theme().text_size(size).to_bits(),
        ui.font_system().revision(),
    );
    let styled = if let Some((state, key)) = folds.as_mut() {
        let fold = state.folds.entry(*key).or_default();
        if fold.bytes != text.len() {
            fold.spans = None;
            fold.tall = None;
            fold.bytes = text.len();
        }
        fold.spans
            .get_or_insert_with(|| std::rc::Rc::new(spans(text)))
            .clone()
    } else {
        std::rc::Rc::new(spans(text))
    };
    let mut clicked = None;
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column()
            .max_w(maximum)
            .px(padding)
            .py((size * 0.6).round().clamp(7., 12.))
            .gap(0)
            .rounded((padding + 1.).min(18.))
            .bg(surface)
            .children(|ui| {
                // The outer bubble fits short messages. Once it has been capped,
                // every inner column and text node must wrap at the padded width.
                // A fit-sized child can otherwise grow back to a path's min-content width.
                let mut body = |ui: &mut Ui<'_>| {
                    if !styled.is_empty() {
                        let ink = crate::work_header::token("infoForeground");
                        let code = assets::color(&palette["muted"]);
                        return ui
                            .column()
                            .w_fill()
                            .gap(0)
                            .children_with_response(|ui| {
                                clicked = ui
                                    .rich_text::<&str>(|rich| {
                                        let mut start = 0;
                                        for span in styled.iter() {
                                            if span.range.start > start {
                                                rich.text(&text[start..span.range.start]);
                                            }
                                            let raw = span.body.as_str();
                                            if let Some(href) = span.link.as_deref() {
                                                rich.link(raw, href).text_color(ink);
                                            } else {
                                                rich.text(raw)
                                                    .mono()
                                                    .text_size(
                                                        size * crate::typography::INLINE_SCALE,
                                                    )
                                                    .bg(code);
                                            }
                                            start = span.range.end;
                                        }
                                        if start < text.len() {
                                            rich.text(&text[start..]);
                                        }
                                    })
                                    .font(font)
                                    .text_size(size)
                                    .line_height(line)
                                    .w_fill()
                                    .selectable()
                                    .clicked_key()
                                    .map(str::to_owned);
                            })
                            .1
                            .rect();
                    }
                    ui.text(text)
                        .font(font)
                        .text_size(size)
                        .line_height(line)
                        .w_fill()
                        .selectable()
                        .response()
                        .rect()
                };
                let Some((folds, key)) = folds else {
                    body(ui);
                    return;
                };
                if folds.reveal == Some(key.0) {
                    folds.reveal = None;
                    folds.folds.entry(key).or_default().expanded = true;
                }
                let fold = folds.folds.entry(key).or_default();
                let tall = fold
                    .tall
                    .filter(|(width, key, _)| *key == metrics && (width - maximum).abs() < 0.5)
                    .map(|(_, _, tall)| tall);
                // Not measured at this width yet: hold it at the most a message shows unfolded,
                // as the original does, so a long one does not flash at full height.
                let clip = match tall {
                    _ if fold.expanded => None,
                    Some(true) => Some(FOLDED),
                    Some(false) => None,
                    None => Some(FOLDED + SLACK),
                };
                let mut area = ui.column().w_fill().gap(0);
                if let Some(clip) = clip {
                    area = area.max_h(clip).overflow_hidden();
                }
                let rect = area.children(|ui| {
                    let rect = body(ui);
                    if clip == Some(FOLDED) {
                        ui.column()
                            .absolute()
                            .inset_x(0)
                            .bottom(0)
                            .h(FADE)
                            .bg_gradient(cpui::Gradient::linear(180., surface.alpha(0.), surface))
                            .children(|_| {});
                    }
                    rect
                });
                // The text keeps its own height inside the clip, so last frame's layout is the
                // measurement.
                if rect.h > 0. {
                    fold.tall = Some((maximum, metrics, rect.h > FOLDED + SLACK));
                }
                if tall == Some(true) && toggle(ui, fold.expanded) {
                    fold.expanded = !fold.expanded;
                }
            });
    });
    clicked
}

/// A file attached to the message as the original's chip: a small file icon and the name in
/// muted monospace on the bubble's surface, right-aligned with the bubble.
pub(crate) fn attachment(ui: &mut Ui<'_>, name: &str) {
    let palette = assets::current_palette();
    let surface = assets::color(&palette["messageSurface"]);
    let maximum = ui.available_width() * 0.8;
    ui.row().w_fill().justify_end().children(|ui| {
        ui.row()
            .max_w(maximum)
            .h(22)
            .px(6)
            .gap(4)
            .items_center()
            .rounded(6)
            .bg(surface)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "file", false, muted, 12.);
                ui.image(&icon).size(12, 12);
                ui.text(name)
                    .mono()
                    .text_size(12.)
                    .text_color(muted)
                    .truncate();
            });
    });
}

/// The original's extra-small muted ghost button below the text.
fn toggle(ui: &mut Ui<'_>, expanded: bool) -> bool {
    let mut theme = ui.theme();
    theme.font_size_sm = 12.;
    theme.control_height_sm = 24.;
    theme.foreground = theme.muted_foreground;
    ui.row().pt(4).children(|ui| {
        ui.with_theme(theme, |ui| {
            ui.button(assets::t(if expanded {
                "item.showLess"
            } else {
                "item.showFull"
            }))
            .ghost()
            .small()
            .expanded(expanded)
            .clicked()
        })
    })
}
