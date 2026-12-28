//! The user message bubble, which folds a long message as the original timeline does.

use crate::{assets, hot_sessions::Budget};
use cpui::{FontKind, Ui};
use std::collections::{BTreeMap, HashMap};
#[path = "user_message/code.rs"]
mod code;

/// Presentation only. History, edits, and agent requests keep the original message.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Answer {
    #[serde(rename = "questionItemId", deserialize_with = "question_id")]
    _id: (),
    pub question: String,
    pub answer: String,
}

pub(crate) fn resolved_answers(request: &arco_proto::InteractionRequest) -> Option<Vec<Answer>> {
    use arco_proto::{RequestBody, RequestResolution};
    let (RequestBody::Questions { questions }, Some(RequestResolution::Answered { answers })) =
        (&request.body, &request.resolution)
    else {
        return None;
    };
    // IDs can be opaque and their lexical order need not match the questions.
    let rows: Vec<_> = questions
        .iter()
        .filter_map(|q| {
            let values = answers.get(&q.id).filter(|v| !v.is_empty())?;
            Some(Answer {
                _id: (),
                question: q.text.clone(),
                answer: values.join(if assets::current_language().starts_with("zh") {
                    "、"
                } else {
                    ", "
                }),
            })
        })
        .collect();
    (!rows.is_empty()).then_some(rows)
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

pub(crate) fn answered_card(
    ui: &mut Ui<'_>,
    rows: &[Answer],
    owner: Option<(crate::timeline_view::Document<'_>, u64, usize)>,
) {
    let theme = ui.theme();
    let (size, font) = assets::chat_style();
    let label_size = (size * 0.93).max(11.);
    let bg = theme.background.mix(
        theme.foreground,
        if theme.is_dark() { 0.065 } else { 0.022 },
    );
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
        .px(14)
        .py(12)
        .gap(9)
        .bg(bg)
        .border(1, theme.border)
        .rounded(crate::CARD)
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
                answer_rows(ui, rows, owner, size, font, label_size, muted);
            });
        });
}

fn answer_rows(
    ui: &mut Ui<'_>,
    rows: &[Answer],
    owner: Option<(crate::timeline_view::Document<'_>, u64, usize)>,
    size: f32,
    font: FontKind,
    label_size: f32,
    muted: cpui::Color,
) {
    let theme = ui.theme();
    for (i, pair) in rows.iter().enumerate() {
        if i > 0 {
            ui.separator();
        }
        ui.column().w_fill().gap(4).children(|ui| {
            for (offset, text) in [&pair.question, &pair.answer].into_iter().enumerate() {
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
                        group,
                        [ordinal, part as u64, (2 * i + offset) as u64],
                        draw,
                    );
                } else {
                    draw(ui);
                }
            }
        });
    }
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
    panels: HashMap<u64, BTreeMap<usize, CodePanel>>,
    folds: BTreeMap<(u64, usize), Fold>,
    /// A find result in this message: it opens when shown, as the original reveals it.
    reveal: Option<u64>,
    /// A long code block's control clicked this frame, by item and row part; the timeline
    /// that owns the rows opens or folds it.
    pub(crate) code: Option<(u64, usize)>,
}

#[derive(Default)]
struct Fold {
    spans: Option<Vec<Span>>,
    /// Prepared spans have no calls until the window applies its current agent list.
    callees: Option<u64>,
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
    pub(crate) fn retain_from(&mut self, first: u64) {
        self.panels.retain(|at, _| *at >= first);
        self.panels.shrink_to_fit();
        self.folds = self.folds.split_off(&(first, 0));
        self.reveal = None;
        self.code = None;
    }

    pub(crate) fn reveal(&mut self, ordinal: u64) {
        self.reveal = Some(ordinal);
    }
    pub(crate) fn install(&mut self, key: (u64, usize), bytes: usize, spans: Vec<Span>) {
        let fold = self.folds.entry(key).or_default();
        fold.spans = Some(spans);
        fold.callees = None;
        fold.bytes = bytes;
        fold.tall = None;
    }

    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = Budget::new(limit);
        budget.add(self.folds.len().checked_mul(Fold::ENTRY_BYTES)?)?;
        for fold in self.folds.values() {
            fold.count_spans(&mut budget)?;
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
        // A replacement of another kind reports zero parts, even for a multipart bubble.
        for (_, fold) in self.folds.range_mut((ordinal, 0)..=(ordinal, usize::MAX)) {
            *fold = Fold {
                expanded: parts > 0 && fold.expanded,
                ..Fold::default()
            };
        }
    }
}

pub(crate) struct Span {
    range: std::ops::Range<usize>,
    link: Option<String>,
    /// Markdown and compact model labels can differ from their source.
    body: Option<String>,
    /// Agent ID in the name/ID pairs for this revision of CALLEES.
    call: Option<usize>,
}

impl Span {
    fn text<'a>(&'a self, source: &'a str) -> &'a str {
        self.body
            .as_deref()
            .unwrap_or_else(|| &source[self.range.clone()])
    }
}

thread_local! {
    /// Keep only the current names. Older bubbles retain just the revision.
    static CALLEES: std::cell::RefCell<(u64, Vec<String>)> =
        const { std::cell::RefCell::new((0, Vec::new())) };
}

/// The window says at each frame which agents there are.
pub(crate) fn set_callees(agents: &[arco_proto::AgentInfo]) {
    let names = || agents.iter().flat_map(|agent| [&agent.name, &agent.id]);
    CALLEES.with_borrow_mut(|(revision, known)| {
        if !known.iter().eq(names()) {
            *revision += 1;
            *known = names().cloned().collect();
        }
    });
}

/// Adds the calls of these agents to the spans of a text.
fn with_calls(text: &str, spans: Vec<Span>, names: &[String]) -> Vec<Span> {
    if names.is_empty() || !text.contains('@') {
        return spans;
    }
    let calls = crate::completions::calls_in(text, names.iter().map(String::as_str));
    if calls.is_empty() {
        return spans;
    }
    // Both inputs are in source order. Code and links take precedence over calls.
    let mut merged = Vec::with_capacity(if spans.is_empty() {
        calls.len()
    } else {
        spans.len()
    });
    let mut spans = spans.into_iter().peekable();
    for (range, index) in calls {
        while let Some(span) = spans.next_if(|span| span.range.end <= range.start) {
            merged.push(span);
        }
        if spans
            .peek()
            .is_none_or(|span| range.end <= span.range.start)
        {
            merged.push(Span {
                body: crate::completions::call_label(&text[range.clone()]),
                range,
                link: None,
                call: Some(index | 1),
            });
        }
    }
    merged.extend(spans);
    merged
}

pub(crate) fn spans(text: &str) -> Vec<Span> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    if !text.contains(['`', '[', '<', '~']) && !text.contains("://") {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut events = pulldown_cmark::TextMergeWithOffset::new(Parser::new(text).into_offset_iter());
    while let Some((event, range)) = events.next() {
        let (link, body) = match event {
            Event::Text(_) if text[range.clone()].contains("://") => {
                crate::web_links::for_each_bare(&text[range.clone()], |start, url| {
                    let start = range.start + start;
                    spans.push(Span {
                        range: start..start + url.len(),
                        link: Some(url.into()),
                        body: None,
                        call: None,
                    });
                });
                continue;
            }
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
        spans.push(Span {
            range,
            link,
            body: (!body.is_empty()).then_some(body),
            call: None,
        });
    }
    spans
}

pub(crate) fn visible_text(text: &str) -> String {
    let mut output = String::new();
    let mut start = 0;
    for span in spans(text) {
        output.push_str(&text[start..span.range.start]);
        output.push_str(span.text(text));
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
    let bare = "见 https://example.org/a。";
    assert_eq!(visible_text(bare), bare);
}

#[test]
fn calls_follow_agent_changes_without_overriding_links_or_code() {
    let text = "@Pi [see @Pi](https://example.org) `@Pi` 交给@Pi (M, High) @Pi";
    let key = (1, 0);
    let mut folds = Folds::default();
    folds.install(key, text.len(), spans(text));
    set_callees(&[serde_json::from_value(serde_json::json!({
        "id":"pi", "name":"Pi", "kind":"acp", "installed":true,
        "auth":{"state":"ok","methods":[]},
        "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
    }))
    .unwrap()]);
    let fold = folds.folds.get_mut(&key).unwrap();
    let styled = fold.message_spans(text);
    assert_eq!(
        styled
            .iter()
            .map(|s| (s.text(text), s.call.is_some()))
            .collect::<Vec<_>>(),
        [
            ("@Pi", true),
            ("see @Pi", false),
            ("@Pi", false),
            ("M", true),
            ("@Pi", true),
        ]
    );
    assert!(fold.message_spans("再问@Pi")[0].call.is_some());
    assert_eq!(fold.message_spans(text).len(), 5);
    let mut past = PastBubbles::default();
    let label = past.with_spans(0, text, |s| {
        assert_eq!(s.iter().filter(|span| span.call.is_some()).count(), 3);
        s[1].text(text).as_ptr()
    });
    past.with_spans(0, text, |s| assert_eq!(s[1].text(text).as_ptr(), label));
    set_callees(&[]);
    past.with_spans(0, text, |s| {
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text(text).as_ptr(), label);
    });
    let plain = fold.message_spans(text);
    assert_eq!(plain.len(), 2);
    assert_eq!(plain[0].link.as_deref(), Some("https://example.org"));
}

#[test]
fn past_bubbles_bound_retained_rows_and_markdown_bodies() {
    let mut past = PastBubbles::default();
    for line in 0..=PastBubbles::ROWS {
        past.with_spans(line, "`small`", |_| {});
    }
    assert_eq!(past.rows.len(), PastBubbles::ROWS);
    assert!(!past.rows.contains_key(&0));
    let large = format!("`{}`", "x".repeat(PastBubbles::LIMIT / 2));
    for line in [101, 100] {
        past.with_spans(line, &large, |s| assert_eq!(s.len(), 1));
        assert!((PastBubbles::LIMIT / 2..=PastBubbles::LIMIT).contains(&past.bytes));
    }
    assert_eq!(past.rows.len(), 1);
    assert!(past.rows.contains_key(&100));
    let oversized = format!("`{}`", "x".repeat(PastBubbles::LIMIT));
    let before = past.bytes;
    past.with_spans(99, &oversized, |s| assert_eq!(s.len(), 1));
    assert!(!past.rows.contains_key(&99));
    assert_eq!(past.bytes, before);
}

#[test]
fn replacing_a_multipart_bubble_drops_spans_even_when_the_new_kind_has_no_parts() {
    let mut folds = Folds::default();
    let key = (7, 1);
    let old = "a`b`";
    let new = "中!";
    assert_eq!(old.len(), new.len());
    let fold = folds.folds.entry(key).or_default();
    assert_eq!(fold.message_spans(old).len(), 1);
    folds.invalidate(7, 0);
    folds.invalidate(7, 1);
    let fold = folds.folds.entry(key).or_default();
    assert!(fold.message_spans(new).is_empty());
}

/// A message on its way, dimmed, with a note. `preview` is the start of a long text, because
/// the agent's copy replaces it within seconds, and the bubble stops at the height the agent's
/// copy folds to, so the replacement moves little. The note sits on the side the area keeps in
/// view when it is short, as under an SSH terminal: below the bubble at the end of the
/// timeline, which sticks to its end, and above it in a top-aligned area (`note_first`).
pub(crate) fn outgoing(
    ui: &mut Ui<'_>,
    inset: f32,
    (preview, attachments, checking): (&str, usize, bool),
    note_first: bool,
    last: bool,
    zh: bool,
) {
    let note = match (zh, attachments) {
        (true, _) if checking => "正在检查模型切换…".to_owned(),
        (false, _) if checking => "Checking model switch…".to_owned(),
        (true, 0) => "发送中…".to_owned(),
        (true, n) => format!("发送中… · {n} 个附件"),
        (false, 0) => "Sending…".to_owned(),
        (false, 1) => "Sending… · 1 attachment".to_owned(),
        (false, n) => format!("Sending… · {n} attachments"),
    };
    let (size, font) = crate::assets::chat_style();
    // The bubble's own vertical padding, as `bubble` sets it.
    let padding = (size * 0.6).round().clamp(7., 12.);
    let note_row = |ui: &mut Ui<'_>| {
        ui.row().w_fill().justify_end().children(|ui| {
            ui.text(&note).text_size(12.).muted();
        });
    };
    ui.column()
        .w(cpui::Sizing::Percent(1.))
        .pl(inset + crate::conversation_view::ROW_PAD)
        .pr(inset + crate::conversation_view::ROW_PAD)
        .pt(24.)
        .gap(4)
        .children(|ui| {
            if note_first {
                note_row(ui);
            }
            if !preview.is_empty() {
                ui.column()
                    .w_fill()
                    .max_h(FOLDED + 2. * padding)
                    .overflow_hidden()
                    .opacity(0.7)
                    .children(|ui| {
                        let _ = bubble(ui, preview, size, font, None);
                    });
            }
            if !note_first {
                note_row(ui);
            }
            if last {
                ui.column().h(32).children(|_| {});
            }
        });
}

/// The surface of a bubble. Only what the user wrote is filled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Filled,
    Outlined,
}

pub(crate) fn bubble(
    ui: &mut Ui<'_>,
    text: &str,
    size: f32,
    font: FontKind,
    folds: Option<(&mut Folds, (u64, usize))>,
) -> Option<String> {
    bubble_of(ui, text, size, font, folds, Look::Filled)
}

pub(crate) fn bubble_of(
    ui: &mut Ui<'_>,
    text: &str,
    size: f32,
    font: FontKind,
    folds: Option<(&mut Folds, (u64, usize))>,
    look: Look,
) -> Option<String> {
    let mut temporary;
    let body = match folds {
        Some((folds, key)) => Body::Folded(folds, key),
        None => {
            temporary = Fold::default();
            Body::Whole(temporary.message_spans(text))
        }
    };
    draw_bubble(ui, text, size, font, body, look)
}

enum Body<'a> {
    Folded(&'a mut Folds, (u64, usize)),
    Whole(&'a [Span]),
}

/// Lines counted from the end stay fixed for the lifetime of one immutable history snapshot.
#[derive(Default)]
pub(crate) struct PastBubbles {
    rows: BTreeMap<usize, (Fold, usize)>,
    pub(crate) bytes: usize,
}

impl PastBubbles {
    const LIMIT: usize = 1024 * 1024;
    const ROWS: usize = 64;

    pub(crate) fn with_spans<R>(
        &mut self,
        line: usize,
        text: &str,
        draw: impl FnOnce(&[Span]) -> R,
    ) -> R {
        let (fold, bytes) = self.rows.entry(line).or_default();
        let previous = (fold.bytes, fold.callees);
        let result = draw(fold.message_spans(text));
        if previous == (fold.bytes, fold.callees) {
            return result;
        }
        // Only a new row or a change in agent names can change retained spans.
        self.bytes -= *bytes;
        let mut budget = Budget::new(Self::LIMIT - Fold::ENTRY_BYTES);
        if fold.count_spans(&mut budget).is_none() {
            self.rows.remove(&line);
            return result;
        }
        *bytes = Fold::ENTRY_BYTES + budget.finish();
        self.bytes += *bytes;
        // Keep the rows nearest the reader, whichever way they scroll.
        while self.rows.len() > Self::ROWS || self.bytes > Self::LIMIT {
            let first = *self.rows.first_key_value().unwrap().0;
            let last = *self.rows.last_key_value().unwrap().0;
            let far = if line - first > last - line {
                self.rows.pop_first()
            } else {
                self.rows.pop_last()
            };
            let (_, (_, removed)) = far.unwrap();
            self.bytes -= removed;
        }
        result
    }
}

pub(crate) fn past_bubble(ui: &mut Ui<'_>, text: &str, spans: &[Span]) -> Option<String> {
    let (size, font) = assets::chat_style();
    draw_bubble(ui, text, size, font, Body::Whole(spans), Look::Filled)
}

fn draw_bubble(
    ui: &mut Ui<'_>,
    text: &str,
    size: f32,
    font: FontKind,
    body: Body<'_>,
    look: Look,
) -> Option<String> {
    let palette = assets::current_palette();
    let theme = ui.theme();
    let surface = match look {
        Look::Filled => assets::color(&palette["messageSurface"]),
        Look::Outlined => theme.background,
    };
    let maximum = ui.available_width() * 0.8;
    let line = crate::typography::bubble(size, text);
    let padding = size.clamp(13., 18.);
    let metrics = (
        font,
        ui.theme().text_size(size).to_bits(),
        ui.font_system().revision(),
    );
    let mut clicked = None;
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column()
            .max_w(maximum)
            .px(padding)
            .py((size * 0.6).round().clamp(7., 12.))
            .gap(0)
            .rounded((padding + 1.).min(18.))
            // The corner beside the actions is tighter: the bubble comes from this side.
            .rounded_br(6)
            .bg(surface)
            .when(look == Look::Outlined, |bubble| {
                bubble.border(1, theme.border_strong)
            })
            .children(|ui| {
                // The outer bubble fits short messages. Once it has been capped,
                // every inner column and text node must wrap at the padded width.
                // A fit-sized child can otherwise grow back to a path's min-content width.
                let mut draw = |ui: &mut Ui<'_>, styled: &[Span]| {
                    if !styled.is_empty() {
                        let ink = ui.theme().foreground;
                        let code = ink.alpha(if ui.theme().is_dark() { 0.14 } else { 0.08 });
                        return rich_bubble(
                            ui,
                            text,
                            styled,
                            code,
                            (size, font, line),
                            &mut clicked,
                        );
                    }
                    plain_bubble(ui, text, size, font, line)
                };
                match body {
                    Body::Folded(folds, key) => {
                        folds.folded_body(ui, key, maximum, metrics, surface, |ui, fold| {
                            draw(ui, fold.message_spans(text))
                        });
                    }
                    Body::Whole(styled) => {
                        draw(ui, styled);
                    }
                }
            });
    });
    clicked
}

impl Fold {
    const ENTRY_BYTES: usize = size_of::<Self>() + 64;

    fn count_spans(&self, budget: &mut Budget) -> Option<()> {
        if let Some(spans) = &self.spans {
            budget.add(spans.capacity().checked_mul(size_of::<Span>())?)?;
            for span in spans {
                if let Some(body) = &span.body {
                    budget.string(body)?;
                }
                if let Some(link) = &span.link {
                    budget.string(link)?;
                }
            }
        }
        Some(())
    }

    fn message_spans(&mut self, text: &str) -> &[Span] {
        if self.bytes != text.len() {
            self.spans = None;
            self.callees = None;
            self.tall = None;
            self.bytes = text.len();
        }
        let styled = self.spans.get_or_insert_with(|| spans(text));
        CALLEES.with_borrow(|(revision, callees)| {
            if self.callees == Some(*revision) {
                return;
            }
            if self.callees.is_some() {
                styled.retain(|span| span.call.is_none());
                self.tall = None;
            }
            *styled = with_calls(text, std::mem::take(styled), callees);
            self.callees = Some(*revision);
        });
        styled
    }
}

fn plain_bubble(ui: &mut Ui<'_>, text: &str, size: f32, font: FontKind, line: f32) -> cpui::Rect {
    ui.text(text)
        .font(font)
        .text_size(size)
        .line_height(line)
        .w_fill()
        .selectable()
        .response()
        .rect()
}
fn rich_bubble(
    ui: &mut Ui<'_>,
    text: &str,
    styled: &[Span],
    code: cpui::Color,
    (size, font, line): (f32, FontKind, f32),
    clicked: &mut Option<String>,
) -> cpui::Rect {
    let theme = ui.theme();
    let mark = styled
        .iter()
        .any(|span| span.link.as_deref().is_some_and(crate::rich_text::is_web))
        .then(|| crate::rich_text::web_mark(ui, size));
    let side = size * theme.text_scale;
    let icons = CALLEES.with_borrow(|(_, names)| {
        styled
            .iter()
            .filter_map(|span| {
                let id = names.get(span.call?)?;
                span.body.as_ref()?;
                Some(assets::icon_color_at(ui, id, true, theme.foreground, side))
            })
            .collect::<Vec<_>>()
    });
    let mut icons = icons.iter();
    ui.column()
        .w_fill()
        .gap(0)
        .children_with_response(|ui| {
            let mut preview = None;
            let (key, hit) = ui
                .rich_text::<&str>(|rich| {
                    let mut start = 0;
                    for span in styled.iter() {
                        if span.range.start > start {
                            rich.text(&text[start..span.range.start]);
                        }
                        let raw = span.text(text);
                        if let Some(href) = span.link.as_deref() {
                            if let Some((icon, side)) = &mark
                                && crate::rich_text::is_web(href)
                            {
                                rich.reference(raw, href, Some((icon, *side)));
                                if let Some(hit) = rich.last_link_hover() {
                                    preview = Some((hit, href));
                                }
                            } else {
                                rich.link(raw, href)
                                    .text_color(crate::work_header::token("infoForeground"));
                            }
                        } else if span.call.is_some() && span.body.is_some() {
                            if let Some(icon) = icons.next() {
                                rich.inline_image("\u{2060}", icon, side, side, side * 0.84);
                                rich.text("\u{a0}");
                            }
                            rich.text(raw).font_weight(cpui::FontWeight::MEDIUM);
                        } else if span.call.is_some() {
                            rich.text(raw)
                                .font_weight(cpui::FontWeight::MEDIUM)
                                .text_color(crate::completions::ink(&theme));
                        } else {
                            rich.code(raw)
                                .text_size(size * crate::typography::INLINE_SCALE)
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
                .pointer_key();
            *clicked = crate::web_links::target((key, hit));
            if let Some((hit, url)) = preview {
                crate::rich_text::address_hint(ui, &hit, url);
            } else if hit.hovered() {
                let names: Vec<_> = styled
                    .iter()
                    .filter(|s| s.call.is_some() && s.body.is_some())
                    .map(|s| &text[s.range.clone()])
                    .collect();
                if !names.is_empty() {
                    ui.tooltip(&hit, names.join("\n"));
                }
            }
        })
        .1
        .rect()
}
impl Folds {
    fn folded_body(
        &mut self,
        ui: &mut Ui<'_>,
        key: (u64, usize),
        maximum: f32,
        metrics: (FontKind, u32, u64),
        surface: cpui::Color,
        body: impl FnOnce(&mut Ui<'_>, &mut Fold) -> cpui::Rect,
    ) {
        let fold = self.folds.entry(key).or_default();
        if self.reveal == Some(key.0) {
            self.reveal = None;
            fold.expanded = true;
        }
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
            let rect = body(ui, fold);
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
    }
}

/// A file attached to the message: its type's icon and its name in a chip on the bubble's surface,
/// right-aligned with the bubble.
pub(crate) fn attachment(ui: &mut Ui<'_>, name: &str) {
    let palette = assets::current_palette();
    let surface = assets::color(&palette["messageSurface"]);
    let maximum = ui.available_width() * 0.8;
    ui.row().w_fill().justify_end().children(|ui| {
        ui.row()
            .max_w(maximum)
            .h(30)
            .px(10)
            .gap(7)
            .items_center()
            .rounded(10)
            .bg(surface)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::file_icon(ui, name, 15., 0.)
                    .unwrap_or_else(|| assets::icon_color_at(ui, "file", false, muted, 15.));
                ui.image(&icon).size(15, 15);
                ui.text(name).text_size(12.5).truncate();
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
