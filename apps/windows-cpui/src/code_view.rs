use crate::document::{Block, Run};
use cpui::{Font, FontKind, Ui};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct CodeView {
    pub(crate) source: SourceRuns,
    diff: HashMap<String, Vec<Run>>,
    widths: HashMap<String, f32>,
    metrics: Option<(String, u32, u64)>,
    pub(crate) width: f32,
    source_measured: bool,
    diff_measured: bool,
    inserted: Vec<String>,
    #[cfg(test)]
    measured_bytes: usize,
}
impl CodeView {
    pub(crate) fn source(&mut self, text: &str, language: &str) {
        *self = Self::default();
        let count = text.lines().count();
        if count <= 200 {
            let mut syntax = crate::syntax::Code::new(language);
            self.source = SourceRuns {
                language: language.into(),
                rows: text
                    .lines()
                    .map(|line| Some(spans(&mut syntax, line)))
                    .collect(),
                ..Default::default()
            };
            return;
        }
        // Long files draw lines that are not ready yet highlighted on their own, and with cores
        // to spare a worker reads the whole file in order and replaces them.
        self.source = SourceRuns {
            language: language.into(),
            rows: std::iter::repeat_with(|| None).take(count).collect(),
            ready: crate::workspace::spare_cores()
                .then(|| highlight_in_background(text, language))
                .flatten(),
            #[cfg(test)]
            on_demand: 0,
            #[cfg(test)]
            on_demand_time: Default::default(),
        };
    }
    pub(crate) fn line(&mut self, text: &str, language: &str) -> &[Run] {
        if !self.diff.contains_key(text) {
            if self.diff.len() >= 512 {
                self.diff.clear();
            }
            self.diff.insert(text.into(), highlight(text, language));
        }
        &self.diff[text]
    }
    pub(crate) fn measure(
        &mut self,
        ui: &Ui<'_>,
        family: &str,
        texts: impl IntoIterator<Item = impl AsRef<str>>,
    ) {
        self.measure_at(ui, family, texts, ui.theme().text_size(12.));
    }
    pub(crate) fn measure_at(
        &mut self,
        ui: &Ui<'_>,
        family: &str,
        texts: impl IntoIterator<Item = impl AsRef<str>>,
        size: f32,
    ) {
        let key = (family.into(), size.to_bits(), ui.font_system().revision());
        if self.metrics.as_ref() != Some(&key) {
            self.metrics = Some(key);
            self.widths.clear();
            self.width = 0.;
            self.source_measured = false;
        }
        for text in texts {
            let text = text.as_ref();
            #[cfg(test)]
            {
                self.measured_bytes += text.len();
            }
            if self.widths.len() >= 512 && !self.widths.contains_key(text) {
                self.widths.clear();
            }
            let width = if let Some(width) = self.widths.get(text) {
                *width
            } else {
                let width = ui
                    .font_system()
                    .measure(Font::new(FontKind::Mono, size), text)
                    .ceil();
                self.widths.insert(text.into(), width);
                width
            };
            self.width = self.width.max(width);
        }
    }
    pub(crate) fn measure_source(&mut self, ui: &Ui<'_>, family: &str, lines: &[String]) {
        if self.metrics.as_ref() != Some(&metrics(ui, family)) || !self.source_measured {
            self.measure(ui, family, widest(lines.iter().map(String::as_str)));
            self.source_measured = true;
        }
    }
    pub(crate) fn measure_diff(
        &mut self,
        ui: &Ui<'_>,
        family: &str,
        rows: &[arco_proto::rpc::GitReviewRow],
    ) {
        if self.metrics.as_ref() != Some(&metrics(ui, family)) || !self.diff_measured {
            self.measure(ui, family, widest(rows.iter().map(|row| row.text.as_str())));
            self.diff_measured = true;
            self.inserted.clear();
        } else if !self.inserted.is_empty() {
            let inserted = std::mem::take(&mut self.inserted);
            self.measure(ui, family, &inserted);
        }
    }
    pub(crate) fn inserted(&mut self, texts: Vec<String>) {
        self.inserted.extend(texts);
    }
}
type Batch = Vec<(usize, Vec<Run>)>;
fn highlight_in_background(text: &str, language: &str) -> Option<std::sync::mpsc::Receiver<Batch>> {
    let (send, ready) = std::sync::mpsc::channel();
    let (text, language) = (text.to_owned(), language.to_owned());
    crate::history_load::background(move || {
        // One parser for the whole file, so comments and strings carry across lines.
        let mut syntax = crate::syntax::Code::unbounded(&language);
        let mut batch = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let runs = if line.len() > 512 {
                highlight(line, &language)
            } else {
                spans(&mut syntax, line)
            };
            batch.push((i, runs));
            // A dropped receiver means another file replaced this one.
            if batch.len() == 64 && send.send(std::mem::take(&mut batch)).is_err() {
                return;
            }
        }
        let _ = send.send(batch);
    })
    .ok()?;
    Some(ready)
}
#[derive(Default)]
pub(crate) struct SourceRuns {
    language: String,
    rows: Vec<Option<Vec<Run>>>,
    ready: Option<std::sync::mpsc::Receiver<Batch>>,
    #[cfg(test)]
    pub(crate) on_demand: usize,
    #[cfg(test)]
    pub(crate) on_demand_time: std::time::Duration,
}
impl SourceRuns {
    pub(crate) fn get(&mut self, i: usize, text: &str) -> Option<&[Run]> {
        self.take_ready();
        let language = &self.language;
        let row = self.rows.get_mut(i)?;
        #[cfg(test)]
        if row.is_none() {
            self.on_demand += 1;
            let start = std::time::Instant::now();
            *row = Some(highlight(text, language));
            self.on_demand_time += start.elapsed();
        }
        Some(row.get_or_insert_with(|| highlight(text, language)))
    }
    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        self.ready = None;
    }
    fn take_ready(&mut self) {
        let Some(ready) = &self.ready else { return };
        let finished = loop {
            match ready.try_recv() {
                Ok(batch) => fill(&mut self.rows, batch),
                Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
            }
        };
        if finished {
            self.ready = None;
        }
    }
    /// Milliseconds per line to highlight `lines` one after another on this thread.
    #[cfg(test)]
    pub(crate) fn bulk_ms_per_line(lines: &[String], language: &str) -> f64 {
        let start = std::time::Instant::now();
        for line in lines {
            std::hint::black_box(highlight(line, language));
        }
        start.elapsed().as_secs_f64() * 1000. / lines.len().max(1) as f64
    }
    /// Waits for the background worker, if any, to finish.
    #[cfg(test)]
    pub(crate) fn finish(&mut self) {
        if let Some(ready) = self.ready.take() {
            for batch in ready.iter() {
                fill(&mut self.rows, batch);
            }
        }
    }
    /// Highlights every row not drawn yet, so a later scroll measures drawing alone.
    #[cfg(test)]
    pub(crate) fn highlight_all(&mut self, lines: &[String]) {
        self.finish();
        for (row, line) in self.rows.iter_mut().zip(lines) {
            row.get_or_insert_with(|| highlight(line, &self.language));
        }
    }
}
// The worker reads the file in order, so its runs replace the line-by-line guesses drawn first.
fn fill(rows: &mut [Option<Vec<Run>>], batch: Batch) {
    for (i, runs) in batch {
        if let Some(row) = rows.get_mut(i) {
            *row = Some(runs);
        }
    }
}
// Printable ASCII in a monospace font widens with its length, so the longest
// such line stands for all of them; other lines are measured one by one.
fn widest<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut longest: Option<&str> = None;
    let mut others = Vec::new();
    for text in texts {
        if !text.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            others.push(text);
        } else if longest.is_none_or(|l| text.len() > l.len()) {
            longest = Some(text);
        }
    }
    others.extend(longest);
    others
}
fn metrics(ui: &Ui<'_>, family: &str) -> (String, u32, u64) {
    (
        family.into(),
        ui.theme().text_size(12.).to_bits(),
        ui.font_system().revision(),
    )
}
fn highlight(text: &str, language: &str) -> Vec<Run> {
    if text.len() > 512 {
        return vec![Run {
            text: text.into(),
            ..Default::default()
        }];
    }
    spans(&mut crate::syntax::Code::new(language), text)
}
fn spans(syntax: &mut crate::syntax::Code, text: &str) -> Vec<Run> {
    match syntax.lines(&format!("{text}\n")).pop() {
        Some(Block::Highlighted(runs)) => runs,
        _ => Vec::new(),
    }
}
pub(crate) fn paint(ui: &mut Ui<'_>, runs: &[Run], width: cpui::Sizing) -> cpui::Response {
    paint_inner(ui, runs, None, 20., width)
}
pub(crate) fn paint_at(ui: &mut Ui<'_>, runs: &[Run], size: f32, line_height: f32) {
    paint_inner(ui, runs, Some(size), line_height, cpui::Sizing::FILL);
}
fn paint_inner(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: Option<f32>,
    line_height: f32,
    width: cpui::Sizing,
) -> cpui::Response {
    let theme = ui.theme();
    let dark = theme.is_dark();
    let paragraph = ui
        .rich_text::<()>(|rich| {
            for run in runs {
                let mut span = rich.text(&run.text);
                if run.italic {
                    span = span.italic();
                }
                if let Some(role) = run.role.and_then(|role| crate::syntax::color(role, dark)) {
                    span.text_color(role);
                }
            }
            if runs.is_empty() {
                rich.text(" ");
            }
        })
        .w(width)
        .font(FontKind::Mono)
        .line_height(line_height)
        .selectable();
    let response = if let Some(size) = size {
        paragraph.text_size(size).response()
    } else {
        paragraph.text_sm().response()
    };
    crate::rich_text::note_text(response);
    response
}

pub(crate) fn theme(ui: &Ui<'_>) -> cpui::Theme {
    let original = ui.theme();
    let mut theme = original;
    theme.control_height_sm = 20. * original.text_scale;
    theme.font_size_sm = original.text_size(12.);
    theme
}

/// Web's `.file-preview-scrollbar`: shown whenever the content overflows, 10 px down the side and
/// 6 px along the bottom, in the theme's scrollbar colors. Like Web's, it keeps its own strip so
/// that it never covers text.
pub(crate) fn preview_scrollbar<'u, 'a>(list: cpui::List<'u, 'a>) -> cpui::List<'u, 'a> {
    let palette = crate::assets::current_palette();
    list.scrollbar(cpui::Scrollbar::Auto)
        .scrollbar_gutter()
        .scrollbar_thumb(cpui::ScrollbarThumb {
            width: 10.,
            height: 6.,
            radius: 3.,
            color: crate::assets::color(&palette["scrollbarThumb"]),
            hover: crate::assets::color(&palette["scrollbarThumbHover"]),
        })
}

pub(crate) fn copy<'a>(
    lines: impl IntoIterator<Item = &'a str>,
    range: cpui::SelectionRange,
) -> String {
    let mut out = String::new();
    for (index, line) in lines
        .into_iter()
        .enumerate()
        .skip(range.start.order[0] as usize)
        .take((range.end.order[0].saturating_sub(range.start.order[0]) + 1) as usize)
    {
        let bound = |byte: usize| {
            let mut byte = byte.min(line.len());
            while !line.is_char_boundary(byte) {
                byte -= 1;
            }
            byte
        };
        let start = if index as u64 == range.start.order[0] {
            bound(range.start.byte)
        } else {
            0
        };
        let end = if index as u64 == range.end.order[0] {
            bound(range.end.byte)
        } else {
            line.len()
        };
        if index as u64 > range.start.order[0] {
            out.push('\n');
        }
        out.push_str(&line[start.min(end)..end]);
    }
    out
}

// Preserve whole-line shaping for scripts with joining or bidi reordering.
pub(crate) fn independent_pieces(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_ascii()
            || matches!(c,
        '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7af}' |
        '\u{f900}'..='\u{faff}' | '\u{fe10}'..='\u{fe4f}' |
        '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{323af}')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn context_width_updates_measure_only_inserted_text_and_font_changes_rescan_once() {
        struct Page {
            code: CodeView,
            rows: Vec<arco_proto::rpc::GitReviewRow>,
        }
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.code.measure_diff(ui, "", &self.rows);
            }
        }
        let row = |text| arco_proto::rpc::GitReviewRow {
            kind: arco_proto::rpc::GitReviewRowKind::Context,
            old_line: None,
            new_line: None,
            text,
        };
        let mut d = crate::test_driver::Driver::new(Page {
            code: CodeView::default(),
            rows: vec![row("initial".into())],
        });
        let mut expected = "initial".len();
        for page in 0..20 {
            let text = format!("new context {page}");
            expected += text.len();
            d.app.code.inserted(vec![text.clone()]);
            d.app.rows.insert(0, row(text));
            d.frame();
            d.frame();
            assert_eq!(d.app.code.measured_bytes, expected);
        }
        let before = d.app.code.measured_bytes;
        let width = d.app.code.width;
        d.ctx.set_system_text_scale(1.5);
        d.frame();
        d.frame();
        // The rescan measures only the longest plain ASCII row, "new context 19".
        assert_eq!(d.app.code.measured_bytes - before, "new context 19".len());
        assert!(d.app.code.width > width);
    }
    #[test]
    fn source_syntax_keeps_multiline_comments_and_copy_uses_original_utf8_offsets() {
        let mut code = CodeView::default();
        code.source("/* comment\ncontinues */\nlet value = 42;\n", "rust");
        verify_source_tokens(&mut code);
        code.source.finish();
        if crate::workspace::spare_cores() {
            let row = code.source.rows[1].as_deref().unwrap();
            assert!(row.iter().any(|run| run.role == Some(1)));
        }
        let widths = widest(["ab", "abcd", "中文", "abc\tx", "abc"].into_iter());
        assert_eq!(widths, ["中文", "abc\tx", "abcd"]);
        let range = cpui::SelectionRange {
            start: cpui::SelectionPoint {
                order: [0, 0, 0],
                byte: 3,
            },
            end: cpui::SelectionPoint {
                order: [2, 0, 0],
                byte: 6,
            },
        };
        assert_eq!(
            copy(["中文 alpha", "", "尾行 rest"], range),
            "文 alpha\n\n尾行"
        );
    }

    fn verify_source_tokens(code: &mut crate::code_view::CodeView) {
        assert!(
            code.source.rows[1]
                .as_ref()
                .unwrap()
                .iter()
                .any(|run| run.role == Some(1))
        );
        assert!(
            code.source.rows[2]
                .as_ref()
                .unwrap()
                .iter()
                .any(|run| run.role == Some(2))
        );
        let long: Vec<String> = (0..300)
            .map(|i| format!("let value_{i} = \"{i}\";"))
            .collect();
        let runs = |runs: &[Run]| -> Vec<(String, Option<u8>)> {
            runs.iter()
                .map(|run| (run.text.clone(), run.role))
                .collect()
        };
        let mut lazy = SourceRuns {
            language: "rust".into(),
            rows: std::iter::repeat_with(|| None).take(300).collect(),
            ..Default::default()
        };
        let on_demand = runs(lazy.get(250, &long[250]).unwrap());
        assert_eq!(on_demand, runs(&highlight(&long[250], "rust")));
        assert!(on_demand.iter().any(|(_, role)| role.is_some()));
        assert_eq!(lazy.rows.iter().filter(|row| row.is_some()).count(), 1);
        assert!(lazy.get(300, "").is_none());
        code.source(&long.join("\n"), "rust");
        code.source.finish();
        assert_eq!(
            code.source.rows.iter().all(Option::is_some),
            crate::workspace::spare_cores()
        );
        code.source.highlight_all(&long);
        for (i, line) in long.iter().enumerate() {
            let row = code.source.rows[i].as_deref().unwrap();
            assert_eq!(runs(row), runs(&highlight(line, "rust")));
        }
        let mut commented = vec!["/* comment".to_owned(), "continues */".to_owned()];
        commented.extend(long.iter().cloned());
        assert!(
            highlight(&commented[1], "rust")
                .iter()
                .all(|run| run.role != Some(1))
        );
        code.source(&commented.join("\n"), "rust");
    }
}
