//! Global conversation search. Decode the index's marked snippets once per
//! response. The frame loop only lays out visible results.
use crate::{Conversation, assets};
use arco_proto::rpc::{SearchHit, SearchResult};
use cpui::{Key, Ui};
use serde_json::json;
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Search {
    pub(crate) query: String,
    open: bool,
    due: Option<Instant>,
    pub(crate) waiting: bool,
    results: Vec<ResultRow>,
    active: usize,
    limit: usize,
    more: bool,
    navigated: bool,
    reset_scroll: bool,
}

struct ResultRow {
    hit: SearchHit,
    // Plain text and byte ranges. Escaped user markup remains literal.
    text: String,
    marks: Vec<std::ops::Range<usize>>,
}

fn plain(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

impl ResultRow {
    fn new(mut hit: SearchHit) -> Self {
        let source = std::mem::take(&mut hit.snippet);
        if !source.contains(['&', '<', '\r', '\n', '\t']) {
            return Self {
                hit,
                text: source,
                marks: Vec::new(),
            };
        }
        let mut text = String::with_capacity(source.len());
        let mut marks = Vec::new();
        let mut rest = source.as_str();
        while let Some((before, after)) = rest.split_once("<mark>") {
            let Some((matched, tail)) = after.split_once("</mark>") else {
                break;
            };
            let prefix = plain(before);
            // Put the first hit in view even after a long unbroken path or code block.
            if marks.is_empty() {
                if let Some((at, _)) = prefix.char_indices().rev().nth(13) {
                    text.push('…');
                    text.push_str(&prefix[at..]);
                } else {
                    text.push_str(&prefix);
                }
            } else {
                text.push_str(&prefix);
            }
            let at = text.len();
            text.push_str(&plain(matched));
            if text.len() > at {
                marks.push(at..text.len());
            }
            rest = tail;
        }
        text.push_str(&plain(rest));
        let text = if text.contains(['\r', '\n', '\t']) {
            text.replace(['\r', '\n', '\t'], " ")
        } else {
            text
        };
        Self { hit, text, marks }
    }

    fn highlighted(&self, ui: &mut Ui<'_>, title: bool) {
        let theme = ui.theme();
        let highlight = theme
            .background
            .mix(theme.accent, if theme.is_dark() { 0.32 } else { 0.13 });
        ui.rich_text::<()>(|rich| {
            let mut start = 0;
            for span in &self.marks {
                if start < span.start {
                    rich.text(&self.text[start..span.start]);
                }
                rich.bold(&self.text[span.clone()])
                    .text_color(theme.foreground.mix(theme.accent, 0.65))
                    .bg(highlight);
                start = span.end;
            }
            if start < self.text.len() {
                rich.text(&self.text[start..]);
            }
        })
        .text_size(if title { 14. } else { 12. })
        .text_color(if title {
            theme.foreground
        } else {
            theme.muted_foreground
        })
        .w_fill()
        .truncate();
    }
}

/// Preserve the original spelling and byte boundaries of a name.
pub(crate) fn matched_label(ui: &mut Ui<'_>, text: &str, query: &str, size: f32) {
    let theme = ui.theme();
    let query = query.trim_matches('"');
    let matched = if query.is_empty() {
        None
    } else {
        text.char_indices().find_map(|(at, _)| {
            let end = at + query.len();
            text.get(at..end)
                .filter(|s| s.eq_ignore_ascii_case(query))
                .map(|_| at..end)
        })
    };
    if let Some(span) = matched {
        ui.rich_text::<()>(|rich| {
            if span.start > 0 {
                rich.text(&text[..span.start]);
            }
            rich.bold(&text[span.clone()])
                .text_color(theme.foreground.mix(theme.accent, 0.65))
                .bg(theme.background.mix(theme.accent, 0.15));
            if span.end < text.len() {
                rich.text(&text[span.end..]);
            }
        })
        .text_size(size)
        .w_fill()
        .truncate();
    } else {
        ui.text(text)
            .text_size(size)
            .font_medium()
            .w_fill()
            .truncate();
    }
}

impl Search {
    pub(crate) fn receive(&mut self, result: SearchResult) {
        let selected = self
            .results
            .get(self.active)
            .filter(|_| self.navigated)
            .map(|r| r.hit.thread.id.clone());
        self.more = self.due.is_none()
            && self.limit > 0
            && self.limit < 100
            && result.hits.len() == self.limit;
        self.results.clear();
        self.results
            .extend(result.hits.into_iter().map(ResultRow::new));
        self.active = selected
            .and_then(|id| self.results.iter().position(|r| r.hit.thread.id == id))
            .unwrap_or(0);
        self.waiting = false;
    }
}

#[path = "search/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "search/panel.rs"]
mod panel;
