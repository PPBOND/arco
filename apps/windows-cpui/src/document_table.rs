use crate::{
    assets,
    document::{Block, Run},
    math::Math,
};
use cpui::{Align, Font, FontKind, Scrollbar, Ui};
use pulldown_cmark::Alignment;
use std::{
    cell::RefCell,
    ops::Range,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

// Each row is immutable once attached. Layout, copy and painting share its runs.
type Cells = Arc<[Vec<Run>]>;

#[derive(Clone)]
pub(crate) struct RowLayout {
    table: Arc<Table>,
    row: usize,
    preview: Option<Arc<Cells>>,
}

struct Table {
    align: Vec<Alignment>,
    state: Mutex<State>,
    // Independent of the measurement cache. Only the UI publishes horizontal scroll.
    offset: AtomicU32,
}

struct TableRow {
    cells: Cells,
    header: bool,
}

#[derive(Default)]
struct State {
    rows: Vec<TableRow>,
    measured: Option<Measured>,
    provisional: Weak<Cells>,
}

pub(crate) struct TableStyle {
    pub size: f32,
    pub font: FontKind,
    /// Reasoning tables span the inset viewport. Message tables hug their content.
    pub fill: bool,
}

struct Measured {
    key: (FontKind, u32, u64, bool),
    widths: Vec<f32>,
    fitted: Option<(u32, Arc<[f32]>, f32)>,
    next_row: usize,
    next_column: usize,
    frame: Option<Duration>,
}

struct MeasureBudget {
    frame: (Duration, u64),
    started: Instant,
    cells: usize,
}
thread_local! {
    static MEASURE_BUDGET: RefCell<Option<MeasureBudget>> = const { RefCell::new(None) };
}

impl RowLayout {
    fn copy_text(&self) -> String {
        let state = self.table.state.lock().unwrap();
        let preview = state.provisional.upgrade();
        let rows = state
            .rows
            .iter()
            .map(|row| &row.cells)
            .chain(preview.as_deref());
        let mut text = String::new();
        for (row, cells) in rows.enumerate() {
            if row > 0 {
                text.push('\n');
            }
            for (column, runs) in cells.iter().enumerate() {
                if column > 0 {
                    text.push('\t');
                }
                for run in runs {
                    text.push_str(&run.text);
                }
            }
        }
        text
    }

    pub(crate) fn is_first(&self) -> bool {
        self.row == 0
    }
    pub(crate) fn is_last(&self) -> bool {
        self.last_in(&self.table.state.lock().unwrap())
    }

    fn last_in(&self, state: &State) -> bool {
        // A replacement preview and its committed row reuse the same row index.
        if let Some(token) = &self.preview {
            return state.provisional.as_ptr() == Arc::as_ptr(token);
        }
        self.row + 1 == state.rows.len() && state.provisional.strong_count() == 0
    }
}

pub(crate) fn layout<I>(block: &Block<I>) -> Option<RowLayout> {
    match block {
        Block::Markup { layout, .. } => layout.table.clone(),
        _ => None,
    }
}

pub(crate) fn attach<I>(blocks: &mut [Block<I>], ranges: &[(Range<usize>, Vec<Alignment>)]) {
    for (range, align) in ranges {
        let table = Arc::new(Table {
            align: align.clone(),
            state: Mutex::new(State::default()),
            offset: AtomicU32::new(0),
        });
        append_to(&table, &mut blocks[range.clone()], false);
    }
}

pub(crate) fn append<I>(previous: &RowLayout, blocks: &mut [Block<I>]) {
    append_to(&previous.table, blocks, true);
}

pub(crate) fn provisional<I>(previous: &RowLayout, blocks: &mut [Block<I>]) {
    let mut state = previous.table.state.lock().unwrap();
    for block in blocks {
        let Block::Table(cells, false) = block.content() else {
            continue;
        };
        let token = Arc::new(cells.clone());
        state.provisional = Arc::downgrade(&token);
        block.ensure_markup().table = Some(RowLayout {
            table: previous.table.clone(),
            row: state.rows.len(),
            preview: Some(token),
        });
    }
}

fn append_to<I>(table: &Arc<Table>, blocks: &mut [Block<I>], body_only: bool) {
    let mut state = table.state.lock().unwrap();
    for block in blocks {
        let Block::Table(cells, header) = block.content() else {
            continue;
        };
        if body_only && *header {
            continue;
        }
        let row = state.rows.len();
        state.provisional = Weak::new();
        state.rows.push(TableRow {
            cells: cells.clone(),
            header: *header,
        });
        block.ensure_markup().table = Some(RowLayout {
            table: table.clone(),
            row,
            preview: None,
        });
    }
}

fn widths(preferred: &[f32], minimum: f32, available: f32) -> Vec<f32> {
    let total: f32 = preferred.iter().sum();
    let count = preferred.len() as f32;
    if count == 0. {
        return Vec::new();
    }
    if total <= available {
        preferred.to_vec()
    } else {
        let room = (available - minimum * count).max(0.);
        let excess = total - minimum * count;
        preferred
            .iter()
            .map(|width| {
                minimum
                    + if excess > 0. {
                        (width - minimum) * (room / excess).min(1.)
                    } else {
                        0.
                    }
            })
            .collect()
    }
}

fn artifact(cells: &[Run]) -> Option<(&str, &str, &'static str)> {
    let [run] = cells else { return None };
    let link = run.link.as_deref()?;
    let (path, lines) = crate::document::file_link(link)?;
    if lines.is_some() || run.math || run.annotation {
        return None;
    }
    Some((
        link,
        crate::document::file_link_label(&run.text, path),
        crate::file_links::artifact_icon(path)?,
    ))
}

const CELL_PAD: f32 = 12.;

fn artifact_icon_size(size: f32) -> f32 {
    (size * 1.1).round()
}

fn measure_cell(
    ui: &Ui<'_>,
    runs: &[Run],
    header: bool,
    size: f32,
    font: FontKind,
    math: &mut Math,
) -> f32 {
    let fonts = ui.font_system();
    if let Some((_, name, _)) = artifact(runs) {
        let face = Font::new(font, ui.theme().text_size(size));
        return fonts.measure(face, name).ceil()
            + artifact_icon_size(size)
            + 5.
            + 2. * CELL_PAD
            + 6.;
    }
    let mut width = 0.;
    let mut line: f32 = 0.;
    for (index, run) in runs.iter().enumerate() {
        if run.annotation {
            let size = ui.theme().text_size((size.min(15.) * 0.82).max(10.));
            line += fonts.measure(Font::new(FontKind::Mono, size), &run.text);
            continue;
        }
        let mut label = run.text.as_str();
        let mut lines = None;
        if let Some(link) = run.link.as_deref()
            && (index == 0 || runs[index - 1].link != run.link)
        {
            if crate::rich_text::is_web(link) {
                line += (size * 0.94).round() + 5.;
            } else if !run.code
                && let Some((path, range)) = crate::document::file_link(link)
            {
                line += (size * 16. / 15.).round() + 6.;
                // Rich text keeps each original span when a link spans several runs.
                if runs.get(index + 1).is_none_or(|next| next.link != run.link) {
                    (label, lines) = crate::rich_text::file_caption(label, path, range);
                }
            }
        }
        if run.math {
            let (em, scale) = Math::metrics(ui, size);
            if let Some(image) = math.get(&run.text, em, scale, ui.theme().foreground, false) {
                line += image.width;
                continue;
            }
        }
        let font = if run.code {
            Font::new(
                FontKind::Mono,
                ui.theme().text_size(size * crate::typography::INLINE_SCALE),
            )
        } else {
            Font::new(font, ui.theme().text_size(size))
        }
        .weight(crate::typography::weight(run, header));
        let font = if run.italic { font.italic() } else { font };
        for (index, text) in label.split('\n').enumerate() {
            if index > 0 {
                width = f32::max(width, line);
                line = 0.;
            }
            line += fonts.measure(font, text);
        }
        if let Some(lines) = lines {
            line += fonts.measure(font, &lines);
        }
        if run.code && run.link.is_none() {
            // CPUI pads both sides of a code span, but not a monospace link.
            line += 2. * 4.;
        }
    }
    f32::max(width, line).ceil() + 2. * CELL_PAD + 3.
}

fn fitted_widths(preferred: &[f32], minimum: f32, available: f32, fill: bool) -> Vec<f32> {
    let mut fit = widths(preferred, minimum, available);
    if fill && !fit.is_empty() {
        let extra = (available - fit.iter().sum::<f32>()).max(0.) / fit.len() as f32;
        for width in &mut fit {
            *width += extra;
        }
    }
    fit
}

fn measured_widths(
    ui: &mut Ui<'_>,
    row: &RowLayout,
    style: &TableStyle,
    math: &mut Math,
    available: f32,
) -> (Arc<[f32]>, f32, bool) {
    let size = style.size * 0.9;
    let font = style.font;
    let key = (
        font,
        ui.theme().text_size(size).to_bits(),
        ui.font_system().revision(),
        style.fill,
    );
    let minimum = 6. * size + 24.;
    // With no room above the column minima, preferred widths cannot affect the fit.
    let fixed = available <= minimum * row.table.align.len() as f32;
    let mut state = row.table.state.lock().unwrap();
    let last = row.last_in(&state);
    // Scrolling a settled table needs neither a second lock for the last row
    // nor a transfer of its measurement buffers for every visible cell row.
    if let Some(measured) = &state.measured
        && measured.key == key
        && (fixed || measured.next_row == state.rows.len())
        && let Some((width, fit, total)) = &measured.fitted
        && *width == available.to_bits()
    {
        return (fit.clone(), *total, last);
    }
    let mut measured = state
        .measured
        .take()
        .filter(|measured| measured.key == key)
        .unwrap_or_else(|| Measured {
            key,
            widths: vec![minimum; row.table.align.len()],
            fitted: None,
            next_row: 0,
            next_column: 0,
            frame: None,
        });
    if !fixed {
        measure_visible_cells(ui, &state.rows, &mut measured, size, font, math, minimum);
        if measured.next_row < state.rows.len() {
            ui.request_repaint();
        }
    }
    fit_columns(&state, &mut measured, size, minimum, available, style.fill);
    let (_, fit, total) = measured.fitted.as_ref().unwrap();
    let result = (fit.clone(), *total, last);
    state.measured = Some(measured);
    result
}

fn measure_visible_cells(
    ui: &mut Ui<'_>,
    rows: &[TableRow],
    measured: &mut Measured,
    size: f32,
    font: FontKind,
    math: &mut Math,
    minimum: f32,
) {
    let now = ui.elapsed();
    if measured.next_row == rows.len() || measured.frame == Some(now) {
        return;
    }
    measured.frame = Some(now);
    MEASURE_BUDGET.with_borrow_mut(|budget| {
        let frame = (now, ui.font_system().revision());
        if budget.as_ref().is_none_or(|budget| budget.frame != frame) {
            *budget = Some(MeasureBudget {
                frame,
                started: Instant::now(),
                cells: 0,
            });
        }
        let budget = budget.as_mut().unwrap();
        for row in &rows[measured.next_row..] {
            for runs in &row.cells[measured.next_column..] {
                if budget.cells >= 128
                    || (budget.cells > 0 && budget.started.elapsed() >= Duration::from_millis(1))
                {
                    return;
                }
                let column = measured.next_column;
                if measured.widths.len() <= column {
                    measured.widths.resize(column + 1, minimum);
                    measured.fitted = None;
                }
                let value = measure_cell(ui, runs, row.header, size, font, math);
                if value > measured.widths[column] {
                    measured.widths[column] = value;
                    measured.fitted = None;
                }
                measured.next_column += 1;
                budget.cells += 1;
            }
            measured.next_row += 1;
            measured.next_column = 0;
        }
    });
}

fn fit_columns(
    state: &State,
    measured: &mut Measured,
    size: f32,
    minimum: f32,
    available: f32,
    fill: bool,
) {
    // All visible rows of this table share the fitted column widths. Invalidate
    // only on a width change, new column or different font/viewport.
    if measured
        .fitted
        .as_ref()
        .is_none_or(|(key, _, _)| *key != available.to_bits())
    {
        // Numbered exports have one extra, compact column for the source ID.
        let numbered = state
            .rows
            .first()
            .and_then(|row| row.cells.first()?.first())
            .is_some_and(|run| run.annotation);
        let min = if numbered {
            minimum.min((available / measured.widths.len().max(1) as f32).max(size * 4. + 20.))
        } else {
            minimum
        };
        let fit = fitted_widths(&measured.widths, min, available, fill);
        let total = fit.iter().sum();
        measured.fitted = Some((available.to_bits(), fit.into(), total));
    }
}

pub(crate) fn row(
    ui: &mut Ui<'_>,
    layout: &RowLayout,
    cells: &[Vec<Run>],
    header: bool,
    style: TableStyle,
    math: &mut Math,
) -> Option<String> {
    let available = (ui.available_width() - 2.).max(1.);
    let (widths, content_width, last) = measured_widths(ui, layout, &style, math, available);
    let first = layout.is_first();
    // Each row draws its part of one frame, which is as wide as the columns.
    let width = content_width.min(available) + 2.;
    let overflow = content_width > available + 0.5;
    let palette = assets::current_palette();
    let [border, page] = ["border", "background"].map(|token| assets::color(&palette[token]));
    let muted = crate::code_surface();
    let round = |edge: bool, radius: f32| if edge { radius } else { 0. };
    let mut clicked = None;
    ui.column().w_fill().gap(0).children(|ui| {
        // The measured width is from the previous layout. A fixed width here would
        // keep a virtual row wider than its pane after a resize or zoom.
        let response = ui
            .column()
            .w_fill()
            .max_w(width)
            .gap(0)
            .px(1)
            .pt(if first { 1. } else { 0. })
            .pb(1)
            .rounded_t(round(first, crate::CARD))
            .rounded_b(round(last, crate::CARD))
            .bg(border)
            .children(|ui| {
                // A fitting row needs clipping but no scroll state or wheel handling.
                let row = if overflow {
                    ui.scroll().flex_row().scrollbar(if last {
                        Scrollbar::Hover
                    } else {
                        Scrollbar::Never
                    })
                } else {
                    ui.row().overflow_hidden()
                };
                row.w_fill()
                    .gap(0)
                    .rounded_t(round(first, crate::CARD - 1.))
                    .rounded_b(round(last, crate::CARD - 1.))
                    .bg(if header { muted } else { page })
                    // A body row under the pointer is tinted, so the eye keeps its line across
                    // wide columns.
                    .when(!header, |row| {
                        row.hover(|style| style.bg(page.mix(muted, 0.6)))
                    })
                    .children_with_response(|ui| {
                        clicked = paint_cells(
                            ui,
                            layout,
                            cells,
                            header,
                            &style,
                            math,
                            (&widths, content_width),
                        );
                    })
                    .1
            });
        // Keep a stable viewport while individual cells finish measuring.
        // Only a table that actually overflows needs shared scroll state.
        if overflow {
            sync_viewport(ui, layout, &response);
        }
        if first {
            table_copy_button(ui, layout, &response, (width, available + 2.), muted);
        }
    });
    clicked
}

fn sync_viewport(ui: &mut Ui<'_>, layout: &RowLayout, response: &cpui::Response) {
    let actual = ui.scroll_metrics(response).map(|metrics| metrics.offset);
    let offset = &layout.table.offset;
    let shared = f32::from_bits(offset.load(Ordering::Relaxed));
    // The widget keeps its input across streaming edits, but may later show another table.
    let moved = ui.local_mut(
        "table-pan",
        || (Weak::<Table>::new(), 0f32),
        |(owner, previous)| {
            let moved = if owner.as_ptr() == Arc::as_ptr(&layout.table) {
                actual.filter(|&x| (x - *previous).abs() > 0.1)
            } else {
                *owner = Arc::downgrade(&layout.table);
                None
            };
            *previous = moved.unwrap_or(shared);
            moved
        },
    );
    if let Some(x) = moved {
        offset.store(x.to_bits(), Ordering::Relaxed);
        ui.request_repaint();
    } else if (actual.unwrap_or_default() - shared).abs() > 0.1 {
        ui.set_scroll_offset(response, shared);
    }
}

fn paint_cells(
    ui: &mut Ui<'_>,
    layout: &RowLayout,
    cells: &[Vec<Run>],
    header: bool,
    style: &TableStyle,
    math: &mut Math,
    (widths, content_width): (&[f32], f32),
) -> Option<String> {
    let mut clicked = None;
    let size = style.size * 0.9;
    let font = style.font;
    // The row owns the insets so a plain text cell needs only its label.
    ui.row()
        .w(content_width)
        .px(CELL_PAD)
        .py(if header { 7. } else { 6.5 })
        .gap(2. * CELL_PAD)
        .items_center()
        .children(|ui| {
            for (column, cell) in cells.iter().enumerate() {
                let align = match layout.table.align.get(column) {
                    Some(Alignment::Center) => Align::Center,
                    Some(Alignment::Right) => Align::End,
                    _ => Align::Start,
                };
                let width = widths.get(column).map_or(6. * size, |w| w - 2. * CELL_PAD);
                let action = match artifact(cell) {
                    Some(file) => artifact_link(ui, file, size, font, align, width),
                    None => crate::runs_aligned(
                        ui,
                        cell,
                        size,
                        header,
                        math,
                        font,
                        Some((align, width)),
                    ),
                };
                if action.is_some() {
                    clicked = action;
                }
            }
        });
    clicked
}

fn artifact_link(
    ui: &mut Ui<'_>,
    (link, label, icon): (&str, &str, &str),
    size: f32,
    font: FontKind,
    align: Align,
    width: f32,
) -> Option<String> {
    let side = artifact_icon_size(size);
    let tint = crate::work_header::token(match icon {
        "archive" => "warningForeground",
        "layers" => "successForeground",
        "file-cog" => "infoForeground",
        _ => "mutedForeground",
    });
    let mark = assets::icon_color_at(ui, icon, false, tint, side);
    let mut hint = None;
    let hit = ui
        .rich_text::<&str>(|rich| {
            rich.reference(label, link, Some((&mark, side)));
            hint = rich.last_link_hover();
        })
        .w(width)
        .font(font)
        .text_size(size)
        .line_height(size * 1.55)
        .text_align(align)
        .selectable()
        .pointer_key();
    if let Some(hit) = hint {
        crate::rich_text::address_hint(ui, &hit, link);
    }
    crate::web_links::target(hit)
}

/// Copies the whole table. It stands beside a narrow table and in the corner of a wide one.
fn table_copy_button(
    ui: &mut Ui<'_>,
    layout: &RowLayout,
    response: &cpui::Response,
    (width, room): (f32, f32),
    surface: cpui::Color,
) {
    let show_copy = response.hovered() || ui.input().touch;
    let side = ui.theme().control_height_sm;
    let beside = room - width >= side + 4.;
    ui.row()
        .absolute()
        .left(if beside {
            width + 4.
        } else {
            width - side - 3.
        })
        .top(3)
        .rounded(6)
        .when(!beside, |button| button.bg(surface))
        .opacity(if show_copy { 1. } else { 0. })
        .hover(|style| style.opacity(1.))
        .focus_within(|style| style.opacity(1.))
        .children(|ui| {
            if assets::button(ui, "copy", assets::t("raw.copyAll")) {
                ui.copy_text(layout.copy_text());
            }
        });
}

#[cfg(test)]
mod tests;

#[cfg(all(test, windows))]
mod view_tests;
