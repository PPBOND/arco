use super::*;

#[path = "preview_html.rs"]
mod preview_html;

pub(super) fn markdown_impl<I>(
    text: &str,
    review: bool,
    capture: Option<&mut stream::Capture>,
) -> (Vec<Block<I>>, Vec<(u32, u32)>) {
    render(text, review, capture, false)
}

pub(crate) fn history_markdown(text: &str) -> Vec<PreparedBlock> {
    render(text, false, None, true).0
}

fn render<I>(
    text: &str,
    review: bool,
    capture: Option<&mut stream::Capture>,
    folded_history: bool,
) -> (Vec<Block<I>>, Vec<(u32, u32)>) {
    let links = text.contains("://");
    let mut renderer = Renderer::new(capture, review, links);
    renderer.folded_history = folded_history;
    let mut ranges = Vec::new();
    let mut review_lines = review.then(|| ReviewLines::new(text));
    let events = Parser::new_ext(
        text,
        Options::ENABLE_TABLES
            | Options::ENABLE_MATH
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS,
    )
    .into_offset_iter();
    let render = |(event, offset)| {
        if let Some(capture) = &mut renderer.structure.capture {
            capture.event(&event, &offset);
        }
        if let Some(lines) = &mut review_lines {
            lines.begin(&event, &offset);
        }
        renderer.event(event, text, offset);
        if let Some(lines) = &mut review_lines {
            lines.record(&mut ranges, renderer.out.len(), renderer.has_text());
        }
    };
    if links && text.contains('[') {
        pulldown_cmark::TextMergeWithOffset::new(events).for_each(render);
    } else {
        events.for_each(render);
    }
    renderer.flush();
    if let Some(lines) = &mut review_lines {
        lines.record(&mut ranges, renderer.out.len(), false);
    }
    crate::document_table::attach(&mut renderer.out, &renderer.table_ranges);
    settle_markup(&mut renderer.out);
    (renderer.out, ranges)
}

struct ReviewLines {
    line_starts: Vec<usize>,
    source: std::ops::Range<usize>,
    depth: usize,
    pending: Option<usize>,
}
impl ReviewLines {
    fn new(text: &str) -> Self {
        Self {
            line_starts: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
            source: 0..0,
            depth: 0,
            pending: None,
        }
    }
    fn begin(&mut self, event: &Event<'_>, offset: &std::ops::Range<usize>) {
        if self.depth == 0 {
            self.source = offset.clone();
        }
        match event {
            Event::Start(_) => self.depth += 1,
            Event::End(_) => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
    }
    fn record(&mut self, ranges: &mut Vec<(u32, u32)>, count: usize, has_text: bool) {
        if ranges.len() != count {
            extend_ranges(
                ranges,
                &self.line_starts,
                &self.source,
                self.pending.take(),
                count,
            );
        }
        if has_text {
            self.pending.get_or_insert(self.source.start);
        } else {
            self.pending = None;
        }
    }
}

fn extend_ranges(
    ranges: &mut Vec<(u32, u32)>,
    line_starts: &[usize],
    source: &std::ops::Range<usize>,
    pending_source: Option<usize>,
    count: usize,
) {
    let start = source.start.min(pending_source.unwrap_or(source.start));
    let lines = (
        line_starts.partition_point(|&at| at <= start) as u32,
        line_starts.partition_point(|&at| at <= source.end.saturating_sub(1)) as u32,
    );
    ranges.resize(count, lines);
}

struct Renderer<'a, I> {
    links: bool,
    review: bool,
    structure: Structure<'a>,
    out: Vec<Block<I>>,
    runs: Vec<Run>,
    size: f32,
    bold: bool,
    italic: bool,
    heading: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
    link_start: usize,
    image: Option<(String, String, Run)>,
    previews: Vec<(String, String)>,
    comment: bool,
    html_code: bool,
    hidden_tag: Option<html5ever::LocalName>,
    syntax: crate::syntax::Code,
    code_header: Option<usize>,
    folded_history: bool,
    table_start: Option<(usize, Vec<pulldown_cmark::Alignment>)>,
    table_ranges: Vec<(std::ops::Range<usize>, Vec<pulldown_cmark::Alignment>)>,
    header: bool,
    cells: Vec<Vec<Run>>,
}

impl<'a, I> Renderer<'a, I> {
    fn new(capture: Option<&'a mut stream::Capture>, review: bool, links: bool) -> Self {
        Self {
            links,
            review,
            structure: Structure {
                capture,
                ..Default::default()
            },
            out: Vec::new(),
            runs: Vec::new(),
            size: crate::typography::BODY,
            bold: false,
            italic: false,
            heading: false,
            strike: false,
            code: false,
            link: None,
            link_start: 0,
            image: None,
            previews: Vec::new(),
            comment: false,
            html_code: false,
            hidden_tag: None,
            syntax: crate::syntax::Code::new(""),
            code_header: None,
            folded_history: false,
            table_start: None,
            table_ranges: Vec::new(),
            header: false,
            cells: Vec::new(),
        }
    }

    fn has_text(&self) -> bool {
        !self.runs.is_empty() || !self.previews.is_empty()
    }

    fn flush(&mut self) {
        // A list item that holds only an image puts its marker beside the preview.
        if !self.runs.is_empty() || (!self.structure.markers.is_empty() && self.previews.is_empty())
        {
            self.out.push(self.structure.wrap(Block::Paragraph(
                std::mem::take(&mut self.runs).into(),
                self.size,
            )));
        }
        let mut seen = std::collections::HashSet::new();
        for (path, alt) in std::mem::take(&mut self.previews) {
            if seen.insert(path.clone()) {
                self.out
                    .push(self.structure.wrap(Block::InlineImage { path, alt }));
            }
        }
    }

    fn event(&mut self, event: Event<'_>, text: &str, offset: std::ops::Range<usize>) {
        match event {
            // Use the complete source range so tags split across lines stay intact.
            Event::Start(Tag::HtmlBlock) if self.review => {
                self.preview_html(&text[offset]);
                self.end_paragraph(false);
                self.hidden_tag = None;
                self.html_code = false;
                self.link = None;
                self.italic = false;
                self.strike = false;
            }
            Event::Html(_) if self.review => {}
            Event::InlineHtml(s) if self.review => self.preview_html(&s),
            _ if self.hidden_tag.is_some() => {}
            Event::Start(Tag::Image { dest_url, .. }) => {
                self.image = Some((
                    dest_url.into_string(),
                    String::new(),
                    self.text_run(String::new(), self.code),
                ))
            }
            Event::End(TagEnd::Image) => self.end_image(),
            Event::Text(text) | Event::Code(text) | Event::Html(text) | Event::InlineHtml(text)
                if self.image.is_some() =>
            {
                self.image.as_mut().unwrap().1.push_str(&text)
            }
            Event::SoftBreak | Event::HardBreak if self.image.is_some() => {
                self.image.as_mut().unwrap().1.push('\n')
            }
            Event::Start(Tag::Heading { level, .. }) => {
                self.size = crate::typography::heading_size(level as u8);
                self.heading = true;
            }
            Event::Start(Tag::Strong) => self.bold = true,
            Event::End(TagEnd::Strong) => self.bold = false,
            Event::Start(Tag::Emphasis) => self.italic = true,
            Event::End(TagEnd::Emphasis) => self.italic = false,
            Event::Start(Tag::Strikethrough) => self.strike = true,
            Event::End(TagEnd::Strikethrough) => self.strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                self.link = Some(dest_url.into_string());
                self.link_start = self.runs.len();
            }
            Event::End(TagEnd::Link) => self.end_link(),
            Event::Start(Tag::List(_) | Tag::Item | Tag::BlockQuote(_))
            | Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => {
                self.container(event, text, offset.start)
            }
            Event::Start(Tag::Table(_) | Tag::TableHead)
            | Event::End(
                TagEnd::Table | TagEnd::TableCell | TagEnd::TableHead | TagEnd::TableRow,
            ) => self.table(event, text, offset.start),
            Event::Start(Tag::CodeBlock(kind)) => self.start_code(kind, text, offset.start),
            Event::End(TagEnd::CodeBlock) => {
                self.code = false;
                if let Some(capture) = &mut self.structure.capture {
                    capture.end_code(text, &offset);
                }
                if !self.settle_diagram(text, &offset) {
                    if self.folded_history {
                        self.finish_history_code();
                    }
                    self.out.push(self.structure.wrap(Block::CodeEnd));
                }
            }
            Event::End(TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item) => {
                self.end_paragraph(matches!(event, Event::End(TagEnd::Paragraph)))
            }
            event => self.content(event),
        }
    }

    fn text_run(&self, text: String, code: bool) -> Run {
        Run {
            text,
            code: code || self.html_code,
            bold: self.bold,
            italic: self.italic,
            strike: self.strike,
            heading: self.heading,
            link: self.link.clone(),
            ..Default::default()
        }
    }

    fn end_image(&mut self) {
        if let Some((path, alt, mut caption)) = self.image.take() {
            let label = if alt.is_empty() {
                path.clone()
            } else {
                alt.clone()
            };
            let local = crate::inline_images::candidate(&path);
            self.bold = caption.bold;
            self.italic = caption.italic;
            self.strike = caption.strike;
            self.heading = caption.heading;
            self.link = caption.link.clone();
            // A preview whose label only repeats its path shows without the label.
            if !local || !repeats_image_path(&alt, &path) {
                caption.text = if local { label } else { format!("[{label}]") };
                // A web image is not fetched; its caption opens it in the browser.
                let web = ["http://", "https://"].iter().any(|scheme| {
                    path.get(..scheme.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
                });
                caption.link = caption
                    .link
                    .or_else(|| (local || web).then(|| path.clone()));
                self.runs.push(caption);
            }
            if local {
                self.previews.push((path, alt));
            }
        }
    }
    fn end_link(&mut self) {
        if let Some(path) = self
            .link
            .take()
            .filter(|path| crate::inline_images::candidate(path))
        {
            let start = self.link_start.min(self.runs.len());
            let label: String = self.runs[start..]
                .iter()
                .map(|run| run.text.as_str())
                .collect();
            if repeats_image_path(&label, &path) {
                self.runs.truncate(start);
            }
            self.previews.push((path, label));
        }
    }

    fn container(&mut self, event: Event<'_>, text: &str, start_offset: usize) {
        match event {
            Event::Start(Tag::List(start)) => {
                if self.has_text() {
                    self.flush();
                }
                self.structure.list(start);
                if let Some(capture) = &mut self.structure.capture {
                    capture.enter_list(self.structure.next, text, start_offset, start);
                }
            }
            Event::End(TagEnd::List(_)) => {
                self.flush();
                if let Some(list) = self.structure.lists.pop() {
                    if !list.ordered {
                        self.structure.unordered = self.structure.unordered.saturating_sub(1);
                    }
                    self.structure.path.truncate(list.path);
                }
                self.structure.markers.clear();
                if let Some(capture) = &mut self.structure.capture {
                    capture.leave();
                }
            }
            Event::Start(Tag::Item) => self.structure.item(),
            Event::Start(Tag::BlockQuote(_)) => {
                if self.has_text() {
                    self.flush();
                }
                self.structure.next += 1;
                self.structure.path.push(Indent::Quote {
                    id: self.structure.next,
                });
                if let Some(capture) = &mut self.structure.capture {
                    capture.enter_quote(self.structure.next, text, start_offset);
                }
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.flush();
                self.structure.path.pop();
                if let Some(capture) = &mut self.structure.capture {
                    capture.leave();
                }
            }
            _ => unreachable!(),
        }
    }
    fn table(&mut self, event: Event<'_>, text: &str, start_offset: usize) {
        match event {
            Event::Start(Tag::Table(align)) => {
                if self.has_text() {
                    self.flush();
                }
                self.table_start = Some((self.out.len(), align));
                if let Some(capture) = &mut self.structure.capture {
                    capture.table(text, start_offset);
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some((start, align)) = self.table_start.take() {
                    self.table_ranges.push((start..self.out.len(), align));
                }
            }
            Event::Start(Tag::TableHead) => self.header = true,
            Event::End(TagEnd::TableCell) => self.cells.push(std::mem::take(&mut self.runs)),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                self.out.push(self.structure.wrap(Block::Table(
                    std::mem::take(&mut self.cells).into(),
                    self.header,
                )));
                self.flush();
                self.header = false;
            }
            _ => unreachable!(),
        }
    }

    // Keep the full source for copying and expansion. Only the visible
    // prefix needs highlighting before a history page can be displayed.
    fn finish_history_code(&mut self) {
        let Some(header) = self.code_header else {
            return;
        };
        let Block::CodeHeader(_, source) = self.out[header].content() else {
            return;
        };
        let lines = source.lines().count();
        let (visible, hidden) = if lines > CODE_FOLD {
            let end = source.match_indices('\n').nth(CODE_SHOWN - 1).unwrap().0 + 1;
            (&source[..end], lines - CODE_SHOWN)
        } else {
            (source.as_str(), 0)
        };
        let blocks = self.syntax.lines_as(visible);
        self.out
            .extend(blocks.into_iter().map(|block| self.structure.wrap(block)));
        if hidden > 0 {
            self.out.push(self.structure.wrap(Block::CodeFold(hidden)));
        }
    }

    fn start_code(&mut self, kind: pulldown_cmark::CodeBlockKind<'_>, text: &str, start: usize) {
        if self.has_text() {
            self.flush();
        }
        self.code = true;
        let language = match kind {
            pulldown_cmark::CodeBlockKind::Fenced(info) => {
                info.split_whitespace().next().unwrap_or("").to_owned()
            }
            _ => String::new(),
        };
        self.syntax = crate::syntax::Code::new(&language);
        if let Some(capture) = &mut self.structure.capture {
            capture.code(text, start, &language);
        }
        self.code_header = Some(self.out.len());
        self.out.push(
            self.structure
                .wrap(Block::CodeHeader(language, String::new())),
        );
    }
    /// Replaces the rows of a closed ```mermaid fence with one diagram, keeping the container
    /// layout of its header. A streaming reply and a reviewed document keep the code: the first
    /// would redraw on every chunk, and the second maps each source line to a row.
    fn settle_diagram(&mut self, text: &str, range: &std::ops::Range<usize>) -> bool {
        if self.review || self.structure.capture.is_some() {
            return false;
        }
        let Some(header) = self.code_header else {
            return false;
        };
        let Some(Block::CodeHeader(language, source)) = self.out.get(header).map(Block::content)
        else {
            return false;
        };
        if !language.eq_ignore_ascii_case("mermaid")
            || source.trim().is_empty()
            || source.len() > crate::diagrams::MAX_SOURCE
            || !super::fence_closed(text, range)
        {
            return false;
        }
        let source = source.clone();
        self.out.truncate(header + 1);
        *self.out[header].content_mut() = Block::Diagram(source);
        true
    }
    fn end_paragraph(&mut self, paragraph: bool) {
        if self.review
            && paragraph
            && self.structure.path.is_empty()
            && self.runs.iter().any(|r| r.text == "\n")
        {
            outline::compact(&mut self.runs);
        } else if !self.review && paragraph && self.previews.is_empty() && !self.heading {
            outline::paragraph(
                &mut self.runs,
                self.size,
                &mut self.out,
                &mut self.structure,
                &mut self.table_ranges,
            );
        }
        self.flush();
        self.size = crate::typography::BODY;
        self.bold = false;
        self.heading = false;
    }

    fn content(&mut self, event: Event<'_>) {
        match event {
            Event::Text(s) if self.code => {
                if let Some(Block::CodeHeader(_, text)) = self
                    .code_header
                    .and_then(|i| self.out.get_mut(i))
                    .map(Block::content_mut)
                {
                    text.push_str(&s);
                }
                if self.folded_history {
                    return;
                }
                self.out.extend(
                    self.syntax
                        .lines_as(&s)
                        .into_iter()
                        .map(|block| self.structure.wrap(block)),
                );
            }
            Event::Code(s) => self.runs.push(self.text_run(s.into_string(), true)),
            Event::Html(s) | Event::InlineHtml(s)
                if self.comment || s.trim_start().starts_with("<!--") =>
            {
                self.comment = !s.contains("-->");
            }
            Event::Text(s) if self.links && self.link.is_none() && s.contains("://") => {
                let mut at = 0;
                crate::web_links::for_each_bare(&s, |start, url| {
                    if start > at {
                        self.runs.push(self.text_run(s[at..start].into(), false));
                    }
                    let mut run = self.text_run(url.into(), false);
                    run.link = Some(url.into());
                    self.runs.push(run);
                    at = start + url.len();
                });
                if at < s.len() {
                    self.runs.push(self.text_run(s[at..].into(), false));
                }
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => {
                self.runs.push(self.text_run(s.into_string(), false))
            }
            Event::SoftBreak | Event::HardBreak => {
                self.runs.push(self.text_run("\n".into(), false))
            }
            Event::InlineMath(s) => self.runs.push(Run {
                text: s.into_string(),
                math: true,
                ..Default::default()
            }),
            Event::DisplayMath(s) => {
                if self.has_text() {
                    self.flush();
                }
                self.out
                    .push(self.structure.wrap(Block::Formula(s.into_string())));
            }
            Event::Rule => {
                if self.has_text() {
                    self.flush();
                }
                self.out.push(self.structure.wrap(Block::Rule));
            }
            Event::TaskListMarker(done) => {
                if let Some(marker) = self.structure.markers.last_mut() {
                    marker.kind = MarkerKind::Task(done);
                }
            }
            _ => {}
        }
    }
}
