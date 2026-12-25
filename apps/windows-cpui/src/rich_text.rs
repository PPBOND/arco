use super::*;

#[cfg(test)]
mod tests;

struct FileLabel {
    path: String,
    name: String,
    lines: Option<String>,
}
struct FileSpan {
    label: std::rc::Rc<FileLabel>,
    icon: Option<cpui::Bitmap>,
}

// Return only the allocation to this UI thread, never a bitmap or a link.
thread_local! {
    static ICONS: RefCell<Vec<Option<FileSpan>>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    static TEXTS: RefCell<Option<Vec<cpui::Response>>> = const { RefCell::new(None) };
}

/// Draws and returns the texts in it that can be selected. CPUI answers a right click on such a
/// text with a menu of its own, unless the text itself is given another one.
pub(super) fn with_texts<R>(draw: impl FnOnce() -> R) -> (R, Vec<cpui::Response>) {
    let outer = TEXTS.replace(Some(Vec::new()));
    let result = draw();
    (result, TEXTS.replace(outer).unwrap_or_default())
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
            links: metrics.links,
            math: metrics.math,
        };
        return paint_runs(ui, runs, layout, math);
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
    runs_aligned(ui, runs, size, heading, math, font, cpui::Align::Start)
}

struct TextLayout {
    size: f32,
    heading: bool,
    font: cpui::FontKind,
    align: cpui::Align,
    line: f32,
    links: bool,
    math: bool,
}

pub(super) fn runs_aligned(
    ui: &mut Ui<'_>,
    runs: &[Run],
    size: f32,
    heading: bool,
    math: &mut Math,
    font: cpui::FontKind,
    align: cpui::Align,
) -> Option<String> {
    let line = typography::line(size, font, runs);
    let layout = TextLayout {
        size,
        font,
        heading,
        align,
        line,
        links: runs.iter().any(|run| run.link.is_some()),
        math: runs.iter().any(|run| run.math),
    };
    paint_runs(ui, runs, layout, math)
}

fn paint_runs(
    ui: &mut Ui<'_>,
    runs: &[Run],
    layout: TextLayout,
    math: &mut Math,
) -> Option<String> {
    // Plain paragraphs and headings need no rich spans, link targets or inline images.
    if let [run] = runs
        && plain_run(run)
    {
        let text = ui
            .text(&run.text)
            .w_fill()
            .font(layout.font)
            .text_size(layout.size)
            .font_weight(typography::weight(run, layout.heading))
            .text_align(layout.align)
            .line_height(layout.line)
            .selectable();
        note_text(text.response());
        return None;
    }
    paint_rich(ui, runs, layout, math)
}

fn paint_rich(
    ui: &mut Ui<'_>,
    runs: &[Run],
    layout: TextLayout,
    math: &mut Math,
) -> Option<String> {
    let mut web = false;
    let mut files = false;
    if layout.links {
        for link in runs.iter().filter_map(|r| r.link.as_deref()) {
            if is_web(link) {
                web = true;
            } else {
                files = true;
            }
        }
    }
    let mark = web.then(|| web_mark(ui, layout.size));
    let single_line = !layout.heading
        && (fits_code_line(ui, runs, layout.size, layout.font)
            || mark
                .as_ref()
                .is_some_and(|(_, size)| fits_reference(ui, runs, &layout, *size)));
    let style = InlineStyle::new(ui, layout.size, layout.heading, files);
    let mut icons = if files {
        file_icons(ui, runs, style.icon_size)
    } else {
        Vec::new()
    };
    // A bitmap cannot break across lines. CPUI can repeat the whole image on
    // each fragment when its backing string wraps. Keep oversized expressions
    // selectable as source and let them reflow with the surrounding paragraph.
    let math_room = layout.math.then(|| ui.available_width());
    let secondary = ui.input().secondary || ui.input().middle_released;
    let mut preview = None;
    let mut over_link = false;
    let label = ui
        .rich_text::<&str>(|rich| {
            for (at, run) in runs.iter().enumerate() {
                let file = icons.get(at).and_then(Option::as_ref);
                let icon = file.and_then(|span| span.icon.as_ref());
                if !style.embed(rich, run, icon, math, math_room) {
                    let label = file
                        .filter(|_| !adjacent_link(run, runs.get(at + 1)))
                        .map(|span| span.label.as_ref());
                    let leading = mark
                        .as_ref()
                        .filter(|_| at == 0 || !adjacent_link(run, runs.get(at - 1)));
                    style.draw(rich, run, label, leading);
                    over_link |= run.link.is_some() && rich.last_link_hover().is_some();
                    if web
                        && let Some(url) = run.link.as_deref()
                        && let Some(hit) = rich.last_link_hover()
                        && is_web(url)
                    {
                        preview = Some((hit, url));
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
    let clicked = if secondary && over_link {
        // A link has a menu of its own.
        crate::web_links::target(label.pointer_key())
    } else {
        let (link, text) = label.key_with_response();
        note_text(text);
        link.map(str::to_owned)
    };
    if let Some((hit, url)) = preview {
        address_hint(ui, &hit, url);
    }
    if !icons.is_empty() && icons.capacity() <= 256 {
        icons.clear();
        ICONS.set(icons);
    }
    clicked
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

fn file_label(ui: &mut Ui<'_>, at: usize, run: &Run) -> Option<std::rc::Rc<FileLabel>> {
    let link = run.link.as_deref()?;
    if is_web(link) {
        return None;
    }
    let build = || {
        let (path, lines) = document::file_link(link)?;
        let name = document::file_link_label(&run.text, path);
        let lines = lines
            .or_else(|| document::label_lines(&run.text))
            .map(|s| format!(":{}", document::lines_text(s)));
        Some(std::rc::Rc::new(FileLabel {
            path: path.into(),
            name: name.into(),
            lines,
        }))
    };
    // Keep only visible-row text. Theme, font, image and click target are live.
    if at < 32 && link.len() + run.text.len() <= 2048 {
        ui.local(("file-label", link, &run.text), build)
    } else {
        build()
    }
}

fn file_icons(ui: &mut Ui<'_>, runs: &[Run], icon_size: f32) -> Vec<Option<FileSpan>> {
    let mut icons = ICONS.take();
    icons.extend((0..runs.len()).map(|at| {
        let r = &runs[at];
        let starts = at == 0 || !adjacent_link(r, runs.get(at - 1));
        if !starts || r.code {
            return None;
        }
        let label = file_label(ui, at, r)?;
        let icon = if r.math {
            None
        } else {
            assets::file_icon(ui, &label.path, icon_size, 6.)
        };
        Some(FileSpan { label, icon })
    }));
    icons
}

struct InlineStyle {
    size: f32,
    heading: bool,
    color: cpui::Color,
    scale: f32,
    dark: bool,
    chip: cpui::Color,
    link_color: cpui::Color,
    muted: cpui::Color,
    icon_size: f32,
}
impl InlineStyle {
    fn new(ui: &Ui<'_>, size: f32, heading: bool, links: bool) -> Self {
        let color = ui.theme().foreground;
        let scale = ui.scale_factor() * ui.zoom();
        let dark = ui.theme().is_dark();
        // Inline code keeps the ink of its sentence and stands on a faint wash of it.
        let chip = color.alpha(if dark { 0.14 } else { 0.07 });
        let link_color = if links {
            work_header::token("infoForeground")
        } else {
            color
        };
        let muted = ui.theme().muted_foreground;
        // A link to a file starts with its type's icon, 16 pixels at the 15-pixel text with 6 after
        // it, and sits a little above the baseline as the text's middle does.
        let icon_size = (size * 16. / 15.).round();
        Self {
            size,
            heading,
            color,
            scale,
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
        icon: Option<&cpui::Bitmap>,
        math: &mut Math,
        math_room: Option<f32>,
    ) -> bool {
        let Self {
            size,
            scale,
            muted,
            color,
            icon_size,
            ..
        } = *self;
        if r.annotation {
            rich.text(&r.text)
                .mono()
                .text_size((size.min(15.) * 0.82).max(10.))
                .text_color(muted);
            return true;
        }
        if let Some(icon) = icon {
            // An image run needs text to be laid out; a word joiner keeps the icon on the
            // name's line and copies as nothing visible.
            rich.inline_image(
                "\u{2060}",
                icon,
                icon_size + 6.,
                icon_size,
                icon_size * 0.75,
            );
        }
        if r.math
            && let Some(image) = math.get(&r.text, size * 1.21, scale, color, false)
            && image.width <= math_room.unwrap_or_default()
        {
            rich.inline_image(
                &r.text,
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
        mark: Option<&(cpui::Bitmap, f32)>,
    ) {
        let Self {
            size,
            chip,
            heading,
            dark,
            ..
        } = *self;
        let mut run = if r.code && r.link.is_none() {
            rich.code(&r.text)
                .bg(chip)
                .text_size(size * typography::INLINE_SCALE)
        } else if let Some(link) = r.link.as_deref() {
            if is_web(link) {
                let reference =
                    rich.reference(&r.text, link, mark.map(|(icon, size)| (icon, *size)));
                if r.code {
                    reference.mono().text_size(size * typography::INLINE_SCALE)
                } else {
                    reference
                }
            } else {
                self.link(rich, r, link, file)
            }
        } else {
            rich.text(&r.text)
        };
        if r.bold || heading || r.heading {
            run = run.font_weight(typography::weight(r, heading));
        }
        if r.italic {
            run = run.italic();
        }
        if r.strike {
            run = run.line_through();
        }
        if let Some(color) = r.role.and_then(|role| crate::syntax::color(role, dark)) {
            run.text_color(color);
        }
    }

    fn link<'a, 'r>(
        &self,
        rich: &'r mut cpui::RichTextUi<'_, '_, &'a str>,
        r: &'a Run,
        link: &'a str,
        file: Option<&FileLabel>,
    ) -> cpui::TextRun<'r> {
        let Self {
            size,
            heading,
            link_color,
            muted,
            chip,
            ..
        } = *self;
        match file {
            // A file reads as its name, then the lines it points at in a quieter ink.
            Some(file) => {
                let label = &file.name;
                match &file.lines {
                    Some(lines) => {
                        {
                            let name = rich.link(label, link).text_color(link_color);
                            let name = if r.bold || heading || r.heading {
                                name.font_weight(cpui::FontWeight::SEMIBOLD)
                            } else {
                                name
                            };
                            if r.italic {
                                name.italic();
                            }
                        }
                        rich.link(lines, link).text_color(muted)
                    }
                    None => rich.link(label, link).text_color(link_color),
                }
            }
            None if r.code => rich
                .link(&r.text, link)
                .mono()
                .bg(chip)
                .text_color(link_color)
                .text_size(size * typography::INLINE_SCALE),
            None => rich.link(&r.text, link).text_color(link_color),
        }
    }
}
