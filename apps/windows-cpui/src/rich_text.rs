use super::*;

#[cfg(test)]
mod tests;

struct FileLabel {
    path: String,
    name: String,
    lines: Option<String>,
}
struct FileSpan {
    at: usize,
    label: std::rc::Rc<FileLabel>,
    icon: Option<cpui::Bitmap>,
}

// Return only the allocation to this UI thread, never a bitmap or a link.
thread_local! {
    static ICONS: RefCell<Vec<FileSpan>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    static TEXTS: RefCell<Option<Vec<cpui::Response>>> = const { RefCell::new(None) };
}

/// Collects selectable texts into a buffer shared by successive rows. CPUI answers a right click on such a
/// text with a menu of its own, unless the text itself is given another one.
pub(super) fn with_texts<R>(texts: &mut Vec<cpui::Response>, draw: impl FnOnce() -> R) -> R {
    texts.clear();
    let outer = TEXTS.replace(Some(std::mem::take(texts)));
    let result = draw();
    *texts = TEXTS.replace(outer).unwrap_or_default();
    result
}

pub(super) fn note_text(text: cpui::Response) {
    TEXTS.with_borrow_mut(|texts| texts.iter_mut().for_each(|texts| texts.push(text)));
}

/// Short body paragraphs often alternate ordinary and bold text. CPUI measures
/// every potential break in a wrapping rich label on every frame. Use its single
/// line layout only when the same fonts and weights fit in the current column.
pub(super) fn message_paragraph(
    ui: &mut Ui<'_>,
    runs: &document::ParagraphRuns,
    size: f32,
    math: &mut Math,
    font: cpui::FontKind,
) -> Option<String> {
    let metrics = runs.metrics();
    let line = metrics.line(size, font);
    if !fits_one_line(ui, runs, size, font) {
        let layout = TextLayout {
            size,
            font,
            heading: false,
            align: cpui::Align::Start,
            line,
            metrics: Some(metrics),
        };
        return paint_runs(ui, runs, layout, math, None);
    }
    let text = ui.rich_text::<()>(|rich| {
        for run in runs.iter() {
            rich.text(&run.text)
                .font_weight(typography::weight(run, false));
        }
    });
    let text = text.w_fill().font(font).text_size(size).line_height(line);
    note_text(text.truncate().selectable().response());
    None
}

fn fits_one_line(ui: &mut Ui<'_>, runs: &[Run], size: f32, font: cpui::FontKind) -> bool {
    short_line_fits(ui, runs, size, font, false)
}

fn short_line_fits(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    font: cpui::FontKind,
    syntax: bool,
) -> bool {
    let max_runs = if syntax { 32 } else { 8 };
    if !(2..=max_runs).contains(&runs.len()) {
        return false;
    }
    let mut bytes = 0;
    for run in runs {
        bytes += run.text.len();
        if bytes > 192
            || !(plain_run(run) || (syntax && syntax_token(run)))
            || run
                .text
                .contains(['\n', '\r', '\t', '\u{2028}', '\u{2029}'])
        {
            return false;
        }
    }
    // available_width registers the column for same-frame reflow on resize.
    let room = ui.available_width();
    let size = ui.theme().text_size(size);
    let fonts = ui.font_system().clone();
    // The scope follows the virtual row. Keep just the advance while it is
    // visible, and compare with the current width even on a cache hit.
    let key = ("line-advance", fonts.revision(), font, size.to_bits(), runs);
    let width = ui.local(key, || {
        let face = cpui::Font::new(font, size);
        runs.iter()
            .map(|run| {
                let mut weighted = face.weight(typography::weight(run, false));
                weighted.italic = run.italic;
                fonts.measure(weighted, &run.text)
            })
            .sum::<f32>()
    });
    width.ceil() + 4. <= room
}

fn syntax_token(run: &Run) -> bool {
    run.role.is_some()
        && !run.text.is_empty()
        && !run.math
        && !run.code
        && run.link.is_none()
        && !run.annotation
}

pub(super) fn runs(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    heading: bool,
    math: &mut Math,
    font: cpui::FontKind,
) -> Option<String> {
    runs_aligned(ui, runs, size, heading, math, font, None)
}

struct TextLayout {
    size: f32,
    heading: bool,
    font: cpui::FontKind,
    align: cpui::Align,
    line: f32,
    metrics: Option<typography::ParagraphMetrics>,
}

pub(super) fn runs_aligned(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    heading: bool,
    math: &mut Math,
    font: cpui::FontKind,
    cell: Option<(cpui::Align, f32)>,
) -> Option<String> {
    let line = typography::line(size, font, runs);
    let layout = TextLayout {
        size,
        font,
        heading,
        align: cell.map_or(cpui::Align::Start, |(align, _)| align),
        line,
        metrics: None,
    };
    paint_runs(ui, runs, layout, math, cell.map(|(_, width)| width))
}

fn paint_runs(
    ui: &mut Ui<'_>,
    runs: &[Run],
    layout: TextLayout,
    math: &mut Math,
    cell_width: Option<f32>,
) -> Option<String> {
    // Plain paragraphs and headings need no rich spans, link targets or inline images.
    if let [run] = runs
        && plain_run(run)
    {
        let text = ui
            .text(&run.text)
            .w(cell_width.map_or(cpui::Sizing::FILL, cpui::Sizing::Fixed))
            .font(layout.font)
            .text_size(layout.size)
            .font_weight(typography::weight(run, layout.heading))
            .text_align(layout.align)
            .line_height(layout.line)
            .selectable();
        note_text(text.response());
        return None;
    }
    // Rich runs measure available space for wrapping and formulas in their parent.
    if let Some(width) = cell_width {
        ui.column()
            .w(width)
            .children(|ui| ui.with_width_estimate(width, |ui| paint_rich(ui, runs, layout, math)))
    } else {
        paint_rich(ui, runs, layout, math)
    }
}

fn paint_rich(
    ui: &mut Ui<'_>,
    runs: &[Run],
    layout: TextLayout,
    math: &mut Math,
) -> Option<String> {
    // CPUI references add 5 px. Keep the same total advance as document_table::measure_cell.
    let icon_size = (layout.size * 16. / 15.).round() + 1.;
    let content = inline_content(ui, runs, layout.metrics, icon_size);
    let mark = content.web.then(|| web_mark(ui, layout.size));
    let single_line = !layout.heading
        && (fits_code_line(ui, runs, layout.size, layout.font)
            || mark
                .as_ref()
                .is_some_and(|(_, size)| fits_reference(ui, runs, &layout, *size)));
    let style = InlineStyle::new(ui, &layout, icon_size, content.files.is_some());
    let icons = content.files.as_deref().unwrap_or_default();
    // A bitmap cannot break across lines. CPUI can repeat the whole image on
    // each fragment when its backing string wraps. Keep oversized expressions
    // selectable as source and let them reflow with the surrounding paragraph.
    let formula = content.math.then(|| {
        let (em, scale) = Math::metrics(ui, layout.size);
        (ui.available_width(), em, scale)
    });
    let secondary = ui.input().secondary;
    let touch = ui.input().touch;
    let mut hovered = None;
    let label = ui
        .rich_text::<&str>(|rich| {
            let mut spans = icons.iter().peekable();
            for (at, run) in runs.iter().enumerate() {
                let file = spans.next_if(|span| span.at == at);
                let icon = file.and_then(|span| span.icon.as_ref());
                if !style.embed(rich, run, math, formula) {
                    let label = file
                        .filter(|_| !adjacent_link(run, runs.get(at + 1)))
                        .map(|span| span.label.as_ref());
                    let leading = mark
                        .as_ref()
                        .filter(|_| at == 0 || !adjacent_link(run, runs.get(at - 1)));
                    if let Some(hit) = style.draw(rich, run, label, icon, leading) {
                        hovered = Some(hit);
                    }
                }
            }
        })
        .w_fill()
        .font(layout.font)
        .text_size(layout.size)
        .text_align(layout.align)
        .line_height(layout.line)
        .selectable();
    // Skip wrapping only when every token fits in the current column.
    let label = if single_line { label.truncate() } else { label };
    // A long press has a secondary target but no hover. For a mouse over plain
    // text, keep the paragraph's own secondary response for the preview menu.
    let (link, text) = if secondary && (touch || hovered.is_some()) {
        label.pointer_key()
    } else {
        label.key_with_response()
    };
    if !secondary || link.is_none() {
        note_text(text);
    }
    if let Some((hit, url)) = hovered
        && is_web(url)
    {
        address_hint(ui, &hit, url);
    }
    if let Some(mut icons) = content.files
        && icons.capacity() <= 256
    {
        icons.clear();
        ICONS.set(icons);
    }
    crate::web_links::target((link, text))
}

/// Keep syntax colors and selection even when wrapping can be skipped.
fn fits_code_line(ui: &mut Ui<'_>, runs: &[Run], size: f32, font: cpui::FontKind) -> bool {
    font == cpui::FontKind::Mono
        && runs.first().is_some_and(|run| run.role.is_some())
        && short_line_fits(ui, runs, size, font, true)
}

fn plain_run(run: &Run) -> bool {
    !run.text.is_empty()
        && !run.italic
        && !run.strike
        && !run.math
        && !run.code
        && run.link.is_none()
        && run.role.is_none()
        && !run.annotation
}

pub(crate) fn address_hint(ui: &mut Ui<'_>, hit: &cpui::Response, url: &str) {
    if !ui.input().down && !ui.has_overlay() && url.len() <= 2048 && !url.contains(['\n', '\r']) {
        ui.tooltip(hit, url);
    }
}

pub(crate) fn is_web(link: &str) -> bool {
    link.get(..8)
        .is_some_and(|v| v.eq_ignore_ascii_case("https://"))
        || link
            .get(..7)
            .is_some_and(|v| v.eq_ignore_ascii_case("http://"))
}

/// Use the local icon cache. Rendering a transcript never requests a favicon.
pub(crate) fn web_mark(ui: &Ui<'_>, size: f32) -> (cpui::Bitmap, f32) {
    let side = (size * 0.94).round();
    let ink = ui.theme().muted_foreground;
    (assets::icon_color_at(ui, "globe", false, ink, side), side)
}

/// A short, standalone link needs no line-break scan when it fits. Only its
/// measured advance is cached, so a resized column immediately reflows.
fn fits_reference(ui: &mut Ui<'_>, runs: &[Run], layout: &TextLayout, icon: f32) -> bool {
    let [r] = runs else {
        return false;
    };
    if r.text.len() > 256
        || r.text.contains(['\r', '\n', '\t', '\u{2028}', '\u{2029}'])
        || r.math
        || r.code
        || r.annotation
    {
        return false;
    }
    let room = ui.available_width();
    let mut font = cpui::Font::new(layout.font, ui.theme().text_size(layout.size))
        .weight(typography::weight(r, false));
    font.italic = r.italic;
    let fonts = ui.font_system().clone();
    let key = (
        "web-link-width",
        fonts.revision(),
        layout.font,
        font.size.to_bits(),
        r.bold,
        r.heading,
        r.italic,
        &r.text,
    );
    let advance = ui.local(key, || fonts.measure(font, &r.text));
    advance.ceil() + icon + 5. + 4. <= room
}

fn adjacent_link(run: &Run, other: Option<&Run>) -> bool {
    run.link.is_some() && other.is_some_and(|other| other.link == run.link)
}

/// Measure, draw and select the same file name and line range.
pub(crate) fn file_caption<'a>(
    text: &'a str,
    path: &'a str,
    lines: Option<&str>,
) -> (&'a str, Option<String>) {
    let name = document::file_link_label(text, path);
    let lines = lines
        .or_else(|| document::label_lines(text))
        .map(|s| format!(":{}", document::lines_text(s)));
    // Labels without a path separator or extension can still say "Dockerfile:24".
    let name = lines
        .as_deref()
        .and_then(|suffix| name.strip_suffix(suffix))
        .filter(|base| !base.is_empty())
        .unwrap_or(name);
    (name, lines)
}

fn file_label(
    ui: &mut Ui<'_>,
    link: &str,
    text: &str,
    cache: bool,
) -> Option<std::rc::Rc<FileLabel>> {
    let build = || {
        let (path, lines) = document::file_link(link)?;
        let (name, lines) = file_caption(text, path, lines);
        Some(std::rc::Rc::new(FileLabel {
            path: path.into(),
            name: name.into(),
            lines,
        }))
    };
    // Keep only visible-row text. Theme, font, image and click target are live.
    if cache && link.len() + text.len() <= 2048 {
        ui.local(("file-label", link, text), build)
    } else {
        build()
    }
}

#[derive(Default)]
struct InlineContent {
    web: bool,
    math: bool,
    files: Option<Vec<FileSpan>>,
}

// Collect everything that needs the UI before the rich text closure borrows it.
fn inline_content(
    ui: &mut Ui<'_>,
    runs: &[Run],
    metrics: Option<typography::ParagraphMetrics>,
    icon_size: f32,
) -> InlineContent {
    let mut content = InlineContent::default();
    if let Some(metrics) = metrics
        && !metrics.links
    {
        content.math = metrics.math;
        return content;
    }
    let mut candidates = 0;
    for (at, r) in runs.iter().enumerate() {
        content.math |= r.math;
        let Some(link) = r.link.as_deref() else {
            continue;
        };
        if is_web(link) {
            content.web = true;
            continue;
        }
        let icons = content.files.get_or_insert_with(|| ICONS.take());
        if r.code || (at > 0 && adjacent_link(r, runs.get(at - 1))) {
            continue;
        }
        // Count file candidates, including rejected targets, rather than unrelated text runs.
        candidates += 1;
        let Some(label) = file_label(ui, link, &r.text, candidates <= 32) else {
            continue;
        };
        let icon = if r.math {
            None
        } else {
            assets::file_icon(ui, &label.path, icon_size, 0.)
        };
        icons.push(FileSpan { at, label, icon });
    }
    content
}

struct InlineStyle {
    size: f32,
    heading: bool,
    color: cpui::Color,
    dark: bool,
    chip: cpui::Color,
    link_color: cpui::Color,
    muted: cpui::Color,
    icon_size: f32,
}
impl InlineStyle {
    fn new(ui: &Ui<'_>, layout: &TextLayout, icon_size: f32, files: bool) -> Self {
        let color = ui.theme().foreground;
        let dark = ui.theme().is_dark();
        // Inline code keeps the ink of its sentence and stands on a faint wash of it.
        let chip = color.alpha(if dark { 0.14 } else { 0.07 });
        let link_color = if files {
            work_header::token("infoForeground")
        } else {
            color
        };
        let muted = ui.theme().muted_foreground;
        Self {
            size: layout.size,
            heading: layout.heading,
            color,
            dark,
            chip,
            link_color,
            muted,
            icon_size,
        }
    }

    fn embed<'a>(
        &self,
        rich: &mut cpui::RichTextUi<'_, '_, &'a str>,
        r: &'a Run,
        math: &mut Math,
        formula: Option<(f32, f32, f32)>,
    ) -> bool {
        let Self {
            size, muted, color, ..
        } = *self;
        if r.annotation {
            rich.text(&r.text)
                .mono()
                .text_size((size.min(15.) * 0.82).max(10.))
                .text_color(muted);
            return true;
        }
        if r.math
            && let Some((room, em, scale)) = formula
            && let Some(image) = math.get(&r.text, em, scale, color, false)
            && image.width <= room
        {
            // CPUI splits even image runs at newlines and tabs. Keep the bitmap
            // in one piece without shifting byte offsets in the document.
            let breaks = ['\r', '\n', '\t'];
            let flat = r.text.contains(breaks).then(|| r.text.replace(breaks, " "));
            rich.inline_image(
                flat.as_deref().unwrap_or(&r.text),
                &image.bitmap,
                image.width,
                image.height,
                image.baseline,
            );
            return true;
        }
        false
    }

    fn draw<'a>(
        &self,
        rich: &mut cpui::RichTextUi<'_, '_, &'a str>,
        r: &'a Run,
        file: Option<&FileLabel>,
        icon: Option<&cpui::Bitmap>,
        mark: Option<&(cpui::Bitmap, f32)>,
    ) -> Option<(cpui::Response, &'a str)> {
        let run = match r.link.as_deref() {
            Some(link) if is_web(link) => {
                let reference =
                    rich.reference(&r.text, link, mark.map(|(icon, size)| (icon, *size)));
                if r.code {
                    reference
                        .mono()
                        .text_size(self.size * typography::INLINE_SCALE)
                } else {
                    reference
                }
            }
            Some(link) if r.code => rich
                .link(&r.text, link)
                .mono()
                .bg(self.chip)
                .text_color(self.link_color)
                .text_size(self.size * typography::INLINE_SCALE),
            Some(link) => {
                let text = file.map_or(&r.text, |file| &file.name);
                // A reference reserves space for the icon without adding selectable bytes.
                if let Some(icon) = icon {
                    rich.reference(text, link, Some((icon, self.icon_size)))
                } else {
                    rich.link(text, link)
                }
                .text_color(self.link_color)
            }
            None if r.code => rich
                .code(&r.text)
                .bg(self.chip)
                .text_size(self.size * typography::INLINE_SCALE),
            None => rich.text(&r.text),
        };
        self.decorate(run, r);

        let link = r.link.as_deref()?;
        // CPUI reports hover only for the last link. Keep the name's hit before adding the range.
        let mut hit = rich.last_link_hover();
        if let Some(lines) = file.and_then(|file| file.lines.as_ref()) {
            self.decorate(rich.link(lines, link).text_color(self.muted), r);
            hit = hit.or_else(|| rich.last_link_hover());
        }
        hit.map(|hit| (hit, link))
    }

    fn decorate(&self, mut run: cpui::TextRun<'_>, r: &Run) {
        if r.bold || self.heading || r.heading {
            run = run.font_weight(typography::weight(r, self.heading));
        }
        if r.italic {
            run = run.italic();
        }
        if r.strike {
            run = run.line_through();
        }
        if let Some(color) = r
            .role
            .and_then(|role| crate::syntax::color(role, self.dark))
        {
            run.text_color(color);
        }
    }
}
