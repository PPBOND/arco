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
    observed: Arc<AtomicU32>,
    _preview: Option<Arc<Cells>>,
}

struct Table {
    align: Vec<Alignment>,
    state: Mutex<State>,
}

struct Cell {
    column: usize,
    header: bool,
    row: Cells,
}

#[derive(Default)]
struct State {
    cells: Vec<Cell>,
    rows: usize,
    offset: f32,
    measured: Option<Measured>,
    provisional: Option<(usize, Weak<Cells>)>,
}

struct Measured {
    key: (FontKind, u32, u64),
    widths: Vec<f32>,
    fitted: Option<(u32, Arc<[f32]>, f32)>,
    next: usize,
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
        let mut text = String::new();
        let mut first = true;
        let mut cell = |column, runs: &[Run]| {
            if !first {
                text.push(if column == 0 { '\n' } else { '\t' });
            }
            first = false;
            for run in runs {
                text.push_str(&run.text);
            }
        };
        for entry in &state.cells {
            cell(entry.column, &entry.row[entry.column]);
        }
        if let Some((row, preview)) = &state.provisional
            && *row == state.rows
            && let Some(preview) = preview.upgrade()
        {
            for (column, runs) in preview.iter().enumerate() {
                cell(column, runs);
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
        let preview = state
            .provisional
            .as_ref()
            .is_some_and(|(row, token)| *row == state.rows && token.strong_count() != 0);
        self.row + 1 == state.rows + usize::from(preview)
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
        state.provisional = Some((state.rows, Arc::downgrade(&token)));
        block.ensure_markup().table = Some(RowLayout {
            table: previous.table.clone(),
            row: state.rows,
            observed: Arc::new(AtomicU32::new(f32::NAN.to_bits())),
            _preview: Some(token),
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
        let row = state.rows;
        for column in 0..cells.len() {
            state.cells.push(Cell {
                column,
                header: *header,
                row: cells.clone(),
            });
        }
        state.rows += 1;
        block.ensure_markup().table = Some(RowLayout {
            table: table.clone(),
            row,
            observed: Arc::new(AtomicU32::new(f32::NAN.to_bits())),
            _preview: None,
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

fn measure_cell(ui: &Ui<'_>, cell: &Cell, size: f32, font: FontKind, math: &mut Math) -> f32 {
    let mut width = 0.;
    let mut line: f32 = 0.;
    for run in &cell.row[cell.column] {
        if run.math
            && let Some(image) = math.get(
                &run.text,
                size * 1.21,
                ui.scale_factor() * ui.zoom(),
                ui.theme().foreground,
                false,
            )
        {
            line += image.width;
            continue;
        }
        let font = if run.code {
            Font::new(FontKind::Mono, size * crate::typography::INLINE_SCALE)
        } else {
            Font::new(font, size)
        }
        .weight(crate::typography::weight(run, cell.header));
        let font = if run.italic { font.italic() } else { font };
        for (index, text) in run.text.split('\n').enumerate() {
            if index > 0 {
                width = f32::max(width, line);
                line = 0.;
            }
            line += ui.font_system().measure(font, text);
        }
        if run.code {
            line += 4.;
        }
    }
    f32::max(width, line) + 24.
}

fn measured_widths(
    ui: &mut Ui<'_>,
    row: &RowLayout,
    size: f32,
    font: FontKind,
    math: &mut Math,
    available: f32,
) -> (Arc<[f32]>, f32, bool) {
    let key = (font, size.to_bits(), ui.font_system().revision());
    let minimum = 6. * size + 24.;
    let mut state = row.table.state.lock().unwrap();
    let last = row.last_in(&state);
    // Scrolling a settled table needs neither a second lock for the last row
    // nor a transfer of its measurement buffers for every visible cell row.
    if let Some(measured) = &state.measured
        && measured.key == key
        && measured.next == state.cells.len()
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
            next: 0,
            frame: None,
        });
    if measured.next < state.cells.len() && measured.frame != Some(ui.elapsed()) {
        measured.frame = Some(ui.elapsed());
        MEASURE_BUDGET.with_borrow_mut(|budget| {
            let frame = (ui.elapsed(), ui.font_system().revision());
            if budget.as_ref().is_none_or(|budget| budget.frame != frame) {
                *budget = Some(MeasureBudget {
                    frame,
                    started: Instant::now(),
                    cells: 0,
                });
            }
            let budget = budget.as_mut().unwrap();
            while measured.next < state.cells.len()
                && budget.cells < 128
                && (budget.cells == 0 || budget.started.elapsed() < Duration::from_millis(1))
            {
                let cell = &state.cells[measured.next];
                if measured.widths.len() <= cell.column {
                    measured.widths.resize(cell.column + 1, minimum);
                    measured.fitted = None;
                }
                let value = measure_cell(ui, cell, size, font, math);
                if value > measured.widths[cell.column] {
                    measured.widths[cell.column] = value;
                    measured.fitted = None;
                }
                measured.next += 1;
                budget.cells += 1;
            }
        });
    }
    // All visible rows of this table share the fitted column widths. Invalidate
    // only on a width change, new column or different font/viewport.
    if measured
        .fitted
        .as_ref()
        .is_none_or(|(key, _, _)| *key != available.to_bits())
    {
        // Numbered exports have one extra, compact column for the source ID.
        let numbered = state
            .cells
            .first()
            .and_then(|c| c.row[c.column].first())
            .is_some_and(|run| run.annotation);
        let min = if numbered {
            minimum.min((available / measured.widths.len().max(1) as f32).max(size * 4. + 20.))
        } else {
            minimum
        };
        let fit = widths(&measured.widths, min, available);
        let total = fit.iter().sum();
        measured.fitted = Some((available.to_bits(), fit.into(), total));
    }
    let (_, fit, total) = measured.fitted.as_ref().unwrap();
    let result = (fit.clone(), *total, last);
    if measured.next < state.cells.len() {
        ui.request_repaint();
    }
    state.measured = Some(measured);
    result
}

pub(crate) fn row(
    ui: &mut Ui<'_>,
    layout: &RowLayout,
    cells: &[Vec<Run>],
    header: bool,
    size: f32,
    font: FontKind,
    math: &mut Math,
) -> Option<String> {
    let palette = assets::current_palette();
    let available = (ui.available_width() - 2.).max(1.);
    let (widths, content_width, last) =
        measured_widths(ui, layout, size * 0.9, font, math, available);
    let first = layout.is_first();
    let mut clicked = None;
    ui.column()
        .w_fill()
        .gap(0)
        .px(1)
        .pt(if first { 1. } else { 0. })
        .pb(1)
        .clip_children()
        .children(|ui| {
            let (_, response) = ui
                .scroll()
                .flex_row()
                .w_fill()
                .gap(0)
                .scrollbar(if last {
                    Scrollbar::Hover
                } else {
                    Scrollbar::Never
                })
                .children_with_response(|ui| {
                    let muted = assets::color(&palette["muted"]);
                    let background = assets::color(&palette["background"]);
                    ui.row()
                        .w(content_width)
                        .gap(0)
                        .items_stretch()
                        .bg(background)
                        // A body row under the pointer is tinted, so the eye keeps its line
                        // across wide columns.
                        .when(!header, |row| {
                            row.hover(|style| style.bg(background.mix(muted, 0.6)))
                        })
                        .children(|ui| {
                            for (column, cell) in cells.iter().enumerate() {
                                let align = match layout.table.align.get(column) {
                                    Some(Alignment::Center) => Align::Center,
                                    Some(Alignment::Right) => Align::End,
                                    _ => Align::Start,
                                };
                                ui.column()
                                    .w(widths.get(column).copied().unwrap_or(6. * size * 0.9 + 24.))
                                    .px(12)
                                    .py(6.4)
                                    .children(|ui| {
                                        if let Some(link) = crate::runs_aligned(
                                            ui,
                                            cell,
                                            size * 0.9,
                                            header,
                                            math,
                                            font,
                                            align,
                                        ) {
                                            clicked = Some(link);
                                        }
                                    });
                            }
                        });
                });
            // Keep a stable viewport while individual cells finish measuring.
            // Only a table that actually overflows needs shared scroll state.
            if content_width > available + 0.5 {
                let actual = ui.scroll_offset(&response);
                let previous = f32::from_bits(layout.observed.load(Ordering::Relaxed));
                let mut state = layout.table.state.lock().unwrap();
                let laid_out = ui.scroll_metrics(&response).is_some();
                if laid_out && previous.is_finite() && (actual - previous).abs() > 0.1 {
                    state.offset = actual;
                    ui.request_repaint();
                }
                if !laid_out || (actual - state.offset).abs() > 0.1 {
                    ui.set_scroll_offset(&response, state.offset);
                }
                layout
                    .observed
                    .store(state.offset.to_bits(), Ordering::Relaxed);
                drop(state);
            }
            if !last {
                let border = assets::color(&palette["border"]);
                ui.row()
                    .absolute()
                    .left(1)
                    .bottom(0)
                    .w(content_width.min(available))
                    .h(1)
                    .bg(if header {
                        border
                    } else {
                        assets::color(&palette["background"]).mix(border, 0.64)
                    })
                    .children(|_| {});
            }
            if !first {
                return;
            }
            let show_copy = response.hovered() || ui.input().touch;
            ui.row()
                .absolute()
                .right(2)
                .top(1)
                .opacity(if show_copy { 1. } else { 0. })
                .hover(|style| style.opacity(1.))
                .focus_within(|style| style.opacity(1.))
                .children(|ui| {
                    if assets::button(ui, "copy", assets::t("raw.copyAll")) {
                        ui.copy_text(layout.copy_text());
                    }
                });
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn columns_fit_the_content_keep_six_em_minima_and_scroll_when_they_cannot_fit() {
        assert_eq!(widths(&[120., 240.], 100., 400.), [120., 240.]);
        assert_eq!(widths(&[120., 240.], 100., 270.), [108.75, 161.25]);
        assert_eq!(widths(&[120., 240.], 100., 180.), [100., 100.]);
        assert!(widths(&[], 100., 180.).is_empty());
    }

    #[test]
    fn streamed_rows_share_layout_and_do_not_revisit_previous_cells() {
        let mut header = crate::document::markdown("| Name | Count |\n| :--- | ---: |\n");
        let original = layout(&header[0]).unwrap();
        assert!(original.is_first() && original.is_last());
        for index in 0..256 {
            let mut next = crate::document::markdown(&format!(
                "| Name | Count |\n| :--- | ---: |\n| Row {index} | {index} |\n"
            ));
            let body = next
                .iter()
                .position(|block| matches!(block.content(), Block::Table(_, false)))
                .unwrap();
            next.drain(..body);
            append(&original, &mut next);
            let added = layout(&next[0]).unwrap();
            assert!(Arc::ptr_eq(&original.table, &added.table));
            assert_eq!(added.row, index + 1);
            assert!(!original.is_last() && added.is_last());
            header.extend(next);
        }
        let state = original.table.state.lock().unwrap();
        assert_eq!(state.rows, 257);
        assert_eq!(state.cells.len(), 514);
        let Block::Table(cells, _) = header[1].content() else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(cells, &state.cells[2].row));
        assert!(Arc::ptr_eq(cells, &state.cells[3].row));
        assert_eq!(original.table.align, [Alignment::Left, Alignment::Right]);
        drop(state);
        let text = original.copy_text();
        assert_eq!(text.lines().count(), 257);
        assert!(text.starts_with("Name\tCount\nRow 0\t0\n"));
        assert!(text.ends_with("Row 255\t255"));
    }

    #[test]
    fn partial_table_rows_share_geometry_without_enqueuing_cells_and_release_their_last_row_on_drop_or_commit()
     {
        let header = crate::document::markdown("| A | B |\n| --- | --- |\n");
        let original = layout(&header[0]).unwrap();
        let mut pending =
            crate::document::markdown("| A | B |\n| --- | --- |\n| pending | partial |\n");
        pending.remove(0);
        provisional(&original, &mut pending);
        let preview = layout(&pending[0]).unwrap();
        assert!(Arc::ptr_eq(&original.table, &preview.table));
        assert!(!original.is_last() && preview.is_last());
        assert_eq!(preview.copy_text(), "A\tB\npending\tpartial");
        {
            let state = original.table.state.lock().unwrap();
            assert_eq!((state.rows, state.cells.len()), (1, 2));
        }
        drop(preview);
        drop(pending);
        assert!(original.is_last());
        assert_eq!(original.copy_text(), "A\tB");
        let mut committed =
            crate::document::markdown("| A | B |\n| --- | --- |\n| complete | body |\n");
        committed.remove(0);
        let mut pending = committed.clone();
        provisional(&original, &mut pending);
        append(&original, &mut committed);
        assert!(!original.is_last() && layout(&committed[0]).unwrap().is_last());
        let state = original.table.state.lock().unwrap();
        assert_eq!((state.rows, state.cells.len()), (2, 4));
    }
}

#[cfg(all(test, windows))]
mod view_tests {
    use super::*;
    use crate::{inline_images, test_driver::Driver};
    use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

    struct Page {
        blocks: Vec<Block>,
        math: Math,
        images: inline_images::Images,
        paint_rows: usize,
        virtualized: bool,
        top: Option<usize>,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::json!({}), ui.theme().is_dark());
            ui.column().w_fill().children(|ui| {
                if self.virtualized {
                    let list = ui
                        .list(self.blocks.len())
                        .w(cpui::Sizing::FILL)
                        .h(90)
                        .estimated_row_height(34)
                        .row_key(|i| i)
                        .show(|ui, i| {
                            crate::paint_block(
                                ui,
                                &self.blocks[i],
                                &mut self.math,
                                &mut self.images,
                                "",
                            );
                        });
                    if let Some(top) = self.top.take() {
                        ui.set_top_row(&list, top, 0.);
                    }
                } else {
                    for (index, block) in self.blocks.iter().take(self.paint_rows).enumerate() {
                        ui.key(index, |ui| {
                            crate::paint_block(ui, block, &mut self.math, &mut self.images, "")
                        });
                    }
                }
            });
        }
    }
    fn bounds(d: &Driver<Page>, text: &str) -> cpui::accesskit::Rect {
        d.nodes()
            .into_iter()
            .find(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
            .unwrap_or_else(|| panic!("Missing table cell {text}"))
            .1
            .bounds()
            .unwrap()
    }
    #[test]
    fn one_header_action_copies_body_rows_not_present_in_the_view() {
        let mut d = Driver::with_size(
            Page {
                blocks: crate::document::markdown(
                    "| First | Second |\n| --- | --- |\n| One | Two |\n| Hidden | 尾 |\n",
                ),
                math: Math::default(),
                images: inline_images::Images::default(),
                paint_rows: 2,
                virtualized: false,
                top: None,
            },
            480.,
            180.,
        );
        d.frame();
        let header = bounds(&d, "First");
        d.ctx.input.pointer = Some((32., ((header.y0 + header.y1) / 2.) as f32));
        d.frame();
        let label = assets::t("raw.copyAll");
        let copies = d
            .nodes()
            .into_iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .collect::<Vec<_>>();
        assert_eq!(copies.len(), 1);
        let button = copies[0].1.bounds().unwrap();
        let clicked = d.click_at((
            ((button.x0 + button.x1) * 0.5) as f32,
            ((button.y0 + button.y1) * 0.5) as f32,
        ));
        assert_eq!(
            clicked.clipboard.or_else(|| d.frame().clipboard).as_deref(),
            Some("First\tSecond\nOne\tTwo\nHidden\t尾")
        );
    }

    #[test]
    fn table_rows_keep_shared_columns_and_horizontal_scroll_across_font_changes_without_unbounded_first_frame_measurement()
     {
        for (width, dpi, zoom, dark) in [
            (900., 1., 1., false),
            (300., 1.25, 1., false),
            (600., 1.25, 1.5, true),
        ] {
            let blocks = crate::document::markdown(
                "| First | Second | Third | Fourth |\n| :--- | :---: | ---: | --- |\n| A longer first cell | Body two | Body three | Body four |\n| Tail first | Tail two | Tail three | Tail four |\n",
            );
            let fonts = assets::fonts(&serde_json::json!({}));
            let mut d = Driver {
                r: Offscreen::with_fonts(width, 600., dpi, &fonts).unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..if dark { Theme::dark() } else { Theme::light() }
                }),
                app: Page {
                    blocks,
                    math: Math::default(),
                    images: inline_images::Images::default(),
                    paint_rows: usize::MAX,
                    virtualized: false,
                    top: None,
                },
            };
            d.ctx.set_zoom(zoom);
            for _ in 0..5 {
                d.frame();
            }
            for column in [
                ["First", "A longer first cell", "Tail first"],
                ["Second", "Body two", "Tail two"],
                ["Third", "Body three", "Tail three"],
                ["Fourth", "Body four", "Tail four"],
            ] {
                let header = bounds(&d, column[0]);
                for text in &column[1..] {
                    let body = bounds(&d, text);
                    assert!(
                        (header.x0 - body.x0).abs() < 0.5 && (header.x1 - body.x1).abs() < 0.5,
                        "Columns drift: {header:?}, {body:?}"
                    );
                }
                assert!(header.x1 - header.x0 >= 6. * 14. * 0.9 - 1.);
            }
            let before = bounds(&d, "First");
            if width / zoom < 4. * (6. * 14. * 0.9 + 24.) {
                let body = bounds(&d, "A longer first cell");
                d.ctx.input.pointer = Some((40., ((body.y0 + body.y1) / 2.) as f32));
                d.ctx.input.scroll_x = 180.;
                for _ in 0..5 {
                    d.frame();
                }
                let after = bounds(&d, "First");
                assert!(
                    after.x0 < before.x0 - 20.,
                    "Horizontal input did not scroll the table: {before:?}, {after:?}"
                );
                assert!((after.x0 - bounds(&d, "A longer first cell").x0).abs() < 0.5);
            }
            let initial = layout(&d.app.blocks[0]).unwrap();
            let revision = initial
                .table
                .state
                .lock()
                .unwrap()
                .measured
                .as_ref()
                .unwrap()
                .key
                .2;
            d.r = Offscreen::with_fonts(
                width,
                600.,
                dpi,
                &assets::fonts(&serde_json::json!({"fontSans":"Arial"})),
            )
            .unwrap();
            for _ in 0..3 {
                d.frame();
            }
            assert_ne!(
                revision,
                initial
                    .table
                    .state
                    .lock()
                    .unwrap()
                    .measured
                    .as_ref()
                    .unwrap()
                    .key
                    .2
            );
        }
        let mut source = String::from("| Name | Count |\n| --- | --- |\n");
        for index in 0..512 {
            source.push_str(&format!("| Row {index} | {index} |\n"));
        }
        let mut d = Driver::with_size(
            Page {
                blocks: crate::document::markdown(&source),
                math: Math::default(),
                images: inline_images::Images::default(),
                paint_rows: 3,
                virtualized: true,
                top: None,
            },
            150.,
            400.,
        );
        let table = layout(&d.app.blocks[0]).unwrap();
        assert!(
            table
                .table
                .state
                .lock()
                .unwrap()
                .measured
                .as_ref()
                .unwrap()
                .next
                <= 128
        );
        for _ in 0..2048 {
            d.frame();
            let state = table.table.state.lock().unwrap();
            if state.measured.as_ref().unwrap().next == state.cells.len() {
                break;
            }
        }
        {
            let mut state = table.table.state.lock().unwrap();
            assert_eq!(state.measured.as_ref().unwrap().next, state.cells.len());
            state.offset = 30.;
        }
        for _ in 0..3 {
            d.frame();
        }
        let initial = bounds(&d, "Name");
        d.app.top = Some(100);
        for _ in 0..3 {
            d.frame();
        }
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.value() == Some("Name")),
            "Header must actually leave the virtual list"
        );
        d.app.top = Some(0);
        for _ in 0..4 {
            d.frame();
        }
        let restored = bounds(&d, "Name");
        assert!(
            (initial.x0 - restored.x0).abs() < 0.5,
            "Virtual re-entry reset the table offset: {initial:?}, {restored:?}"
        );
        assert!((table.table.state.lock().unwrap().offset - 30.).abs() < 0.1);
    }
}
