use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc::SyncSender,
    },
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, Term, TermDamage, TermMode, cell::Flags, color::Colors},
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb, Timeout},
};
use serde::Serialize;

const HISTORY: usize = 5_000;

pub(crate) type Parser = Processor<SyncDeadline>;

#[derive(Default)]
pub(crate) struct SyncDeadline(pub(crate) Option<Instant>);

impl Timeout for SyncDeadline {
    fn set_timeout(&mut self, duration: Duration) {
        self.0
            .get_or_insert_with(|| Instant::now() + duration.min(Duration::from_millis(80)));
    }

    fn clear_timeout(&mut self) {
        self.0 = None;
    }

    fn pending_timeout(&self) -> bool {
        self.0.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Size {
    cols: usize,
    rows: usize,
}

impl Size {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.clamp(2, 320).into(),
            rows: rows.clamp(1, 100).into(),
        }
    }

    pub(crate) fn cols(self) -> usize {
        self.cols
    }
    pub(crate) fn rows(self) -> usize {
        self.rows
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub revision: u32,
    pub full: bool,
    pub cols: usize,
    pub rows: usize,
    pub offset: usize,
    pub history: usize,
    pub background: u32,
    pub cursor: Option<(usize, usize, &'static str)>,
    pub app_cursor: bool,
    pub alt_screen: bool,
    pub exit_code: Option<u32>,
    pub lines: Vec<(usize, Vec<Span>)>,
    pub has_selection: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selection: Vec<(usize, usize, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    Word,
    Line,
}

// Cell column, width, foreground, background, rendition bits, and text.
#[derive(Serialize)]
pub struct Span(pub usize, pub usize, pub u32, pub u32, pub u8, pub String);

struct Replies {
    tx: SyncSender<Option<Vec<u8>>>,
    budget: Cell<(Instant, usize)>,
    dimensions: Arc<AtomicU32>,
    background: Arc<AtomicU32>,
}

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        let (mut start, mut bytes) = self.budget.get();
        if start.elapsed() >= Duration::from_millis(50) {
            start = Instant::now();
            bytes = 0;
        }
        if bytes >= 4096 {
            return;
        }
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::ColorRequest(index, reply) => reply(unpack(
                Palette::new(self.background.load(Ordering::Relaxed)).indexed(index),
            )),
            Event::TextAreaSizeRequest(reply) => {
                let size = self.dimensions.load(Ordering::Relaxed);
                reply(WindowSize {
                    num_lines: (size >> 16) as u16,
                    num_cols: size as u16,
                    cell_width: 8,
                    cell_height: 18,
                })
            }
            _ => return,
        };
        self.budget.set((start, bytes + reply.len()));
        if bytes + reply.len() <= 4096 {
            let _ = self.tx.try_send(Some(reply.into_bytes()));
        }
    }
}

pub(crate) struct Screen {
    term: Term<Replies>,
    size: Size,
    dimensions: Arc<AtomicU32>,
    background: Arc<AtomicU32>,
    revision: u32,
    dirty: bool,
    offset: usize,
    output_finished: bool,
    exit_code: Option<u32>,
    selection_line: bool,
}

impl Screen {
    pub(crate) fn new(size: Size, background: u32, input: SyncSender<Option<Vec<u8>>>) -> Self {
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let dimensions = Arc::new(AtomicU32::new((size.rows as u32) << 16 | size.cols as u32));
        let background = Arc::new(AtomicU32::new(background & 0xffffff));
        let replies = Replies {
            tx: input,
            budget: Cell::new((Instant::now(), 0)),
            dimensions: Arc::clone(&dimensions),
            background: Arc::clone(&background),
        };
        Self {
            term: Term::new(config, &size, replies),
            size,
            dimensions,
            background,
            revision: 0,
            dirty: true,
            offset: 0,
            output_finished: false,
            exit_code: None,
            selection_line: false,
        }
    }

    pub(crate) fn advance(&mut self, parser: &mut Parser, bytes: &[u8]) {
        parser.advance(&mut self.term, bytes);
        self.dirty |= parser.sync_timeout().0.is_none();
    }

    pub(crate) fn flush_sync(&mut self, parser: &mut Parser) {
        if parser.sync_timeout().0.is_some() {
            parser.stop_sync(&mut self.term);
            self.dirty = true;
        }
    }

    pub(crate) fn finish_output(&mut self) {
        self.output_finished = true;
        self.dirty = true;
    }

    pub(crate) fn set_exit(&mut self, code: u32) {
        self.exit_code = Some(code);
        self.dirty = true;
    }
    pub(crate) fn exit_code(&self) -> Option<u32> {
        self.exit_code
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }

    pub(crate) fn resize(&mut self, size: Size) {
        self.size = size;
        self.dimensions.store(
            (size.rows as u32) << 16 | size.cols as u32,
            Ordering::Relaxed,
        );
        self.term.resize(size);
        self.dirty = true;
    }

    pub(crate) fn bottom(&mut self) {
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
            self.dirty = true;
        }
    }

    fn selection_point(&self, row: usize, column: usize) -> Point {
        Point::new(
            Line(row.min(self.size.rows - 1) as i32 - self.term.grid().display_offset() as i32),
            Column(column.min(self.size.cols - 1)),
        )
    }

    pub(crate) fn start_selection(
        &mut self,
        row: usize,
        column: usize,
        right: bool,
        kind: SelectionKind,
    ) -> bool {
        self.selection_line = kind == SelectionKind::Line;
        let kind = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
        };
        let mut selection = Selection::new(kind, self.selection_point(row, column), side(right));
        if kind != SelectionType::Simple
            && let Some(range) = selection.to_range(&self.term)
        {
            // Freeze resolved boundaries to avoid rescanning a soft-wrapped word
            // on every output or scroll frame.
            selection = Selection::new(SelectionType::Simple, range.start, Side::Left);
            selection.update(range.end, Side::Right);
        }
        let changed = self.term.selection.as_ref() != Some(&selection);
        self.term.selection = Some(selection);
        self.dirty |= changed;
        changed
    }

    pub(crate) fn update_selection(&mut self, row: usize, column: usize, right: bool) -> bool {
        let point = self.selection_point(row, column);
        let Some(selection) = self.term.selection.as_mut() else {
            return self.start_selection(row, column, right, SelectionKind::Simple);
        };
        let before = selection.clone();
        selection.update(point, side(right));
        let changed = before != *selection;
        if changed {
            self.selection_line = false;
        }
        self.dirty |= changed;
        changed
    }

    pub(crate) fn clear_selection(&mut self) -> bool {
        let changed = self.term.selection.take().is_some();
        self.selection_line = false;
        self.dirty |= changed;
        changed
    }

    pub(crate) fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().map(|mut text| {
            if self.selection_line {
                text.push('\n');
            }
            text
        })
    }

    pub(crate) fn input(&self, text: String, paste: bool) -> (Vec<u8>, bool) {
        let bytes = if paste {
            let text = text
                .replace(['\x1b', '\0'], "")
                .replace("\r\n", "\r")
                .replace('\n', "\r");
            if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
                format!("\x1b[200~{text}\x1b[201~").into_bytes()
            } else {
                text.into_bytes()
            }
        } else {
            text.into_bytes()
        };
        (bytes, self.term.grid().display_offset() != 0)
    }

    pub(crate) fn frame(&mut self, since: Option<u32>, scroll: i32) -> Option<Frame> {
        self.scroll_viewport(scroll);
        let offset = self.term.grid().display_offset();
        let full = since != Some(self.revision) || offset != self.offset;
        if !full && !self.dirty {
            return None;
        }
        let (full, dirty_lines) = match self.term.damage() {
            TermDamage::Partial(lines) if !full => {
                (false, lines.map(|bounds| bounds.line).collect())
            }
            _ => (true, (0..self.size.rows).collect::<Vec<_>>()),
        };
        let content = self.term.renderable_content();
        let selection = self.visible_selection(content.selection, offset);
        let palette = Palette::new(self.background.load(Ordering::Relaxed));
        let bg = palette.color(content.colors, Color::Named(NamedColor::Background));
        let cursor = Self::frame_cursor(content.cursor, offset);
        let lines = dirty_lines
            .into_iter()
            .map(|row| {
                let line = &self.term.grid()[Line(row as i32 - offset as i32)];
                (
                    row,
                    spans(
                        content.colors,
                        palette,
                        bg,
                        (0..self.size.cols).map(|col| &line[Column(col)]),
                    ),
                )
            })
            .collect();
        let frame = Frame {
            revision: self.revision.wrapping_add(1),
            full,
            cols: self.size.cols,
            rows: self.size.rows,
            offset,
            history: self.term.history_size(),
            background: bg,
            cursor,
            app_cursor: content.mode.contains(TermMode::APP_CURSOR),
            alt_screen: content.mode.contains(TermMode::ALT_SCREEN),
            exit_code: self.exit_code.filter(|_| self.output_finished),
            lines,
            has_selection: content.selection.is_some(),
            selection,
        };
        self.term.reset_damage();
        self.revision = frame.revision;
        self.offset = offset;
        self.dirty = false;
        Some(frame)
    }

    fn visible_selection(
        &self,
        selection_range: Option<alacritty_terminal::selection::SelectionRange>,
        offset: usize,
    ) -> Vec<(usize, usize, usize)> {
        let mut selection = Vec::new();
        if let Some(range) = selection_range {
            for row in 0..self.size.rows {
                let line = Line(row as i32 - offset as i32);
                if line < range.start.line || line > range.end.line {
                    continue;
                }
                let mut start = if line == range.start.line || range.is_block {
                    range.start.column.0
                } else {
                    0
                };
                let mut end = if line == range.end.line || range.is_block {
                    range.end.column.0
                } else {
                    self.size.cols - 1
                };
                let cells = &self.term.grid()[line];
                if cells[Column(start)].flags.contains(Flags::WIDE_CHAR_SPACER) {
                    start = start.saturating_sub(1);
                }
                if cells[Column(end)].flags.contains(Flags::WIDE_CHAR) {
                    end = (end + 1).min(self.size.cols - 1);
                }
                selection.push((row, start, end - start + 1));
            }
        }
        selection
    }

    fn frame_cursor(
        cursor: alacritty_terminal::term::RenderableCursor,
        offset: usize,
    ) -> Option<(usize, usize, &'static str)> {
        match cursor.shape {
            _ if offset != 0 => None,
            CursorShape::Hidden => None,
            shape => Some((
                cursor.point.line.0 as usize,
                cursor.point.column.0,
                match shape {
                    CursorShape::Underline => "underline",
                    CursorShape::Beam => "beam",
                    _ => "block",
                },
            )),
        }
    }

    fn scroll_viewport(&mut self, scroll: i32) {
        if scroll != 0 {
            let old = self.term.grid().display_offset();
            self.term.scroll_display(Scroll::Delta(
                scroll.clamp(-(HISTORY as i32), HISTORY as i32),
            ));
            self.dirty |= old != self.term.grid().display_offset();
        }
    }

    pub(crate) fn set_background(&self, background: u32) -> bool {
        let background = background & 0xffffff;
        self.background.swap(background, Ordering::Relaxed) != background
    }
}

fn side(right: bool) -> Side {
    if right { Side::Right } else { Side::Left }
}

fn spans<'a>(
    colors: &Colors,
    palette: Palette,
    default_bg: u32,
    cells: impl Iterator<Item = &'a alacritty_terminal::term::cell::Cell>,
) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut ascii_run = false;
    for (col, cell) in cells.enumerate() {
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let fg = palette.color(colors, cell.fg);
        let bg = palette.color(colors, cell.bg);
        let flags = cell.flags;
        let (fg, bg, style) = cell_style(fg, bg, flags);
        let width = if flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };
        let ch = if flags.contains(Flags::HIDDEN) {
            ' '
        } else {
            cell.c
        };
        let marks = if flags.contains(Flags::HIDDEN) {
            &[][..]
        } else {
            cell.zerowidth().unwrap_or_default()
        };
        let ascii = ch.is_ascii() && marks.is_empty() && width == 1;
        if ascii
            && ascii_run
            && let Some(span) = spans.last_mut()
            && span.0 + span.1 == col
            && (span.2, span.3, span.4) == (fg, bg, style)
        {
            span.1 += 1;
            span.5.push(ch);
            continue;
        }
        ascii_run = ascii;
        if ch == ' ' && marks.is_empty() && bg == default_bg && style & 12 == 0 {
            continue;
        }
        let mut text = String::new();
        text.push(ch);
        text.extend(marks.iter().take(16));
        spans.push(Span(col, width, fg, bg, style, text));
    }
    trim_background(&mut spans, default_bg);
    spans
}

fn cell_style(mut fg: u32, mut bg: u32, flags: Flags) -> (u32, u32, u8) {
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(Flags::DIM) {
        fg = dim(fg, bg);
    }
    let style = u8::from(flags.contains(Flags::BOLD))
        | (u8::from(flags.contains(Flags::ITALIC)) << 1)
        | (u8::from(flags.intersects(Flags::ALL_UNDERLINES)) << 2)
        | (u8::from(flags.contains(Flags::STRIKEOUT)) << 3);
    (fg, bg, style)
}

fn trim_background(spans: &mut [Span], default_bg: u32) {
    if let Some(span) = spans
        .last_mut()
        .filter(|span| span.5.is_ascii() && span.3 == default_bg && span.4 & 12 == 0)
    {
        span.1 = span.5.trim_end_matches(' ').len();
        span.5.truncate(span.1);
    }
}

#[derive(Clone, Copy)]
struct Palette {
    background: u32,
    foreground: u32,
    ansi: &'static [u32; 16],
}

impl Palette {
    fn new(background: u32) -> Self {
        const ON_DARK: [u32; 16] = [
            0x252931, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            0x616b83, 0xff899d, 0xb5e683, 0xffcd83, 0x8eb6ff, 0xcdaaff, 0x99e4ff, 0xffffff,
        ];
        const ON_LIGHT: [u32; 16] = [
            0x24262b, 0xb42335, 0x366014, 0x79520d, 0x214d9f, 0x722f9e, 0x11616a, 0x526071,
            0x596274, 0xab3144, 0x487121, 0x80590d, 0x365fb1, 0x7844a0, 0x146f7c, 0x3b4758,
        ];
        let [_, r, g, b] = background.to_be_bytes();
        let light = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 >= 138_000;
        let (foreground, ansi) = if light {
            (0x202630, &ON_LIGHT)
        } else {
            (0xe2e8f0, &ON_DARK)
        };
        Self {
            background,
            foreground,
            ansi,
        }
    }

    fn color(self, colors: &Colors, color: Color) -> u32 {
        let index = match color {
            Color::Spec(rgb) => return pack(rgb),
            Color::Indexed(index) => index as usize,
            Color::Named(name) => name as usize,
        };
        colors[index]
            .map(pack)
            .unwrap_or_else(|| self.indexed(index))
    }

    fn indexed(self, index: usize) -> u32 {
        const CUBE: [u32; 6] = [0, 95, 135, 175, 215, 255];
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let n = index - 16;
                (CUBE[n / 36] << 16) | (CUBE[n / 6 % 6] << 8) | CUBE[n % 6]
            }
            232..=255 => (8 + 10 * (index as u32 - 232)) * 0x010101,
            257 | 268 => self.background,
            259..=266 => dim(self.ansi[index - 259], self.background),
            _ => self.foreground,
        }
    }
}

fn dim(color: u32, background: u32) -> u32 {
    ((color >> 1) & 0x7f7f7f) + ((background >> 1) & 0x7f7f7f)
}

fn pack(rgb: Rgb) -> u32 {
    u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b])
}

fn unpack(rgb: u32) -> Rgb {
    let [_, r, g, b] = rgb.to_be_bytes();
    Rgb { r, g, b }
}
