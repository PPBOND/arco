use super::*;

pub(super) fn grid(
    ui: &mut Ui<'_>,
    tab: &mut Tab,
    background: u32,
    focused: &mut bool,
    header: Option<&cpui::Response>,
    terminal_height: f32,
) {
    let font = Font::mono(13.);
    let cell = ui.font_system().measure(font, "M").max(1.);
    let height = 18.;
    let width = ui.available_width();
    let cols = (width / cell).floor().clamp(2., 320.) as u16;
    let rows = (terminal_height / height).floor().clamp(1., 100.) as u16;
    update_frame(ui, tab, height, Size::new(cols, rows), background);
    let response = draw_terminal(ui, tab, background, (width, cell, height), rows, font);
    tab.viewport = Some(response.rect());
    let blocked =
        ui.has_overlay() || !ui.window_focused() || ui.input().cancel || ui.input().secondary;
    if blocked {
        tab.dragging = false;
    }
    if !blocked && std::mem::take(&mut tab.focus_on_show) {
        ui.focus(&response);
    }
    if !blocked && (response.pressed() || response.clicked() || response.secondary_clicked()) {
        ui.focus(&response);
    }
    if !blocked && let Some(pointer) = ui.pointer() {
        select_cells(ui, tab, &response, pointer, (cell, height, cols, rows));
    }
    if !ui.input().down {
        tab.dragging = false;
        tab.drag_scroll = None;
    }
    *focused = ui.is_focused(&response) || response.clicked() || response.pressed();
    terminal_menu(ui, tab, &response);
    // Enter may have selected this tab in the menu before we requested focus.
    let input_blocked = blocked || ui.has_overlay() || !response.focused();
    if !input_blocked
        && let Some(ime) = ui.ime_on(&response)
        && !ime.text().is_empty()
        && tab.exited.is_none()
    {
        // Do not forward a following Enter when the terminal rejected this paste.
        if !tab.input(ime.text().into(), ime.pasted()) {
            return;
        }
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
    if ui.is_focused(&response) && ui.input().preedit.is_empty() && !input_blocked {
        terminal_shortcuts(ui, tab, header, rows);
        // CPUI also uses Tab for focus traversal after the terminal reads the shortcuts.
        if tab.exited.is_none() {
            ui.take_key(Key::Tab);
        }
    }
}

fn update_frame(ui: &mut Ui<'_>, tab: &mut Tab, height: f32, size: Size, background: u32) {
    let mut scroll = std::mem::take(&mut tab.scroll);
    if !ui.input().command
        && !ui.input().secondary
        && !ui.has_overlay()
        && ui
            .pointer()
            .is_some_and(|(x, y)| tab.viewport.is_some_and(|r| r.contains(x, y)))
    {
        let lines = wheel_lines(&mut tab.wheel, ui.input().scroll, height);
        if tab.alt_screen && tab.exited.is_none() {
            if let Some(bytes) = wheel_keys(lines, tab.app_cursor) {
                tab.input(bytes, false);
            }
        } else {
            scroll = scroll.saturating_sub(lines).clamp(-5000, 5000);
        }
    }
    if let Some(session) = &tab.session {
        match session.resize(size) {
            Ok(()) => tab.resize_error = None,
            Err(e) => {
                // The output goes on at the old size until a later try succeeds.
                tab.resize_error = Some(e.to_string());
                ui.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        if let Some(frame) = session.frame(tab.revision, scroll, background) {
            if frame.full || tab.lines.len() != frame.rows {
                tab.lines.clear();
                tab.lines.resize_with(frame.rows, Vec::new);
            }
            for (row, line) in frame.lines {
                if let Some(target) = tab.lines.get_mut(row) {
                    *target = line;
                }
            }
            tab.frame_background = Some(frame.background);
            tab.cursor = frame.cursor;
            tab.app_cursor = frame.app_cursor;
            tab.alt_screen = frame.alt_screen;
            // The last output can still be draining after poll observed process exit.
            tab.exited = frame.exit_code.or(tab.exited);
            tab.selection = frame.selection;
            tab.has_selection = frame.has_selection;
            tab.revision = Some(frame.revision);
        }
    }
}

fn draw_terminal(
    ui: &mut Ui<'_>,
    tab: &Tab,
    background: u32,
    (width, cell, height): (f32, f32, f32),
    rows: u16,
    font: Font,
) -> cpui::Response {
    ui.canvas(Sizing::FILL, Sizing::FILL)
        .ime()
        .keys(&[
            Key::Escape,
            Key::Tab,
            Key::F1,
            Key::F2,
            Key::F3,
            Key::F4,
            Key::F5,
            Key::F6,
            Key::F7,
            Key::F8,
            Key::F9,
            Key::F10,
            Key::F11,
            Key::F12,
            Key::PageUp,
            Key::PageDown,
        ])
        .aria_label(crate::assets::t("ssh.title"))
        .paint(|p| {
            let background = tab.frame_background.unwrap_or(background);
            p.rect(
                Rect::new(0., 0., width, rows as f32 * height),
                Color::hex(background),
            );
            paint_backgrounds(p, tab, cell, height, background);
            paint_text(p, tab, cell, height, font);
            if let Some((row, col, shape)) = tab.cursor {
                let caret = match shape {
                    "underline" => {
                        Rect::new(col as f32 * cell, (row + 1) as f32 * height - 2., cell, 2.)
                    }
                    "beam" => Rect::new(col as f32 * cell, row as f32 * height, 2., height),
                    _ => Rect::new(col as f32 * cell, row as f32 * height, cell, height),
                };
                // The terminal's own default text colour, so the caret shows on light and dark
                // backgrounds alike.
                let ink = Color::hex(ink(background));
                p.rect(caret, ink.alpha(if shape == "block" { 0.55 } else { 1. }));
                p.ime_caret(caret);
                if let Some(ime) = p.ime() {
                    p.text(
                        font,
                        (col as f32 * cell, row as f32 * height),
                        ime.preedit(),
                        ink,
                    );
                }
            }
        })
}
fn paint_backgrounds(
    p: &mut cpui::Painter<'_>,
    tab: &Tab,
    cell: f32,
    height: f32,
    background: u32,
) {
    for (row, line) in tab.lines.iter().enumerate() {
        for Span(col, count, _, bg, _, _) in line {
            if *bg == background {
                continue;
            }
            p.rect(
                Rect::new(
                    *col as f32 * cell,
                    row as f32 * height,
                    *count as f32 * cell,
                    height,
                ),
                Color::hex(*bg),
            );
        }
    }
    for &(row, col, count) in &tab.selection {
        p.rect(
            Rect::new(
                col as f32 * cell,
                row as f32 * height,
                count as f32 * cell,
                height,
            ),
            Color::hex(0x8db5e2).alpha(0.4),
        );
    }
}
fn paint_text(p: &mut cpui::Painter<'_>, tab: &Tab, cell: f32, height: f32, font: Font) {
    for (row, line) in tab.lines.iter().enumerate() {
        for Span(col, count, fg, _, style, text) in line {
            let mut font = font;
            if style & 1 != 0 {
                font.weight = cpui::FontWeight::BOLD;
            }
            if style & 2 != 0 {
                font.italic = true;
            }
            p.text(
                font,
                (*col as f32 * cell, row as f32 * height),
                text,
                Color::hex(*fg),
            );
            let mut line_at = |offset: f32| {
                let y = row as f32 * height + offset;
                p.line(
                    (*col as f32 * cell, y),
                    ((*col + *count) as f32 * cell, y),
                    1.,
                    Color::hex(*fg),
                );
            };
            if style & 4 != 0 {
                line_at(height - 2.);
            }
            if style & 8 != 0 {
                line_at(height / 2.);
            }
        }
    }
}

fn select_cells(
    ui: &mut Ui<'_>,
    tab: &mut Tab,
    response: &cpui::Response,
    pointer: (f32, f32),
    (cell, height, cols, rows): (f32, f32, u16, u16),
) {
    let (row, col, right) = selection_cell(response.rect(), pointer, cell, height, cols, rows);
    let mut changed = false;
    if response.clicks() >= 2 {
        if let Some(session) = &tab.session {
            changed |= session.start_selection(
                row,
                col,
                right,
                if response.clicks() >= 3 {
                    SelectionKind::Line
                } else {
                    SelectionKind::Word
                },
            );
        }
    } else if (response.pressed() || response.clicked()) && !tab.dragging {
        tab.dragging = true;
        if let Some(session) = &tab.session {
            if ui.input().shift {
                changed |= session.update_selection(row, col, right);
            } else {
                changed |= session.start_selection(row, col, right, SelectionKind::Simple);
            }
        }
    }
    if tab.dragging && response.clicks() < 2 {
        if let Some(session) = &tab.session {
            changed |= session.update_selection(row, col, right);
        }
        scroll_selection(ui, tab, response, pointer.1);
    }
    if changed {
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
}
fn scroll_selection(ui: &mut Ui<'_>, tab: &mut Tab, response: &cpui::Response, y: f32) {
    let rect = response.rect();
    let direction = if y < rect.y {
        1
    } else if y >= rect.y + rect.h {
        -1
    } else {
        0
    };
    if direction != 0 && ui.input().down && !tab.alt_screen {
        if tab
            .drag_scroll
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_millis(35))
        {
            tab.scroll = (tab.scroll + direction).clamp(-5000, 5000);
            tab.drag_scroll = Some(std::time::Instant::now());
        }
        ui.request_repaint_after(std::time::Duration::from_millis(35));
    }
}

fn terminal_menu(ui: &mut Ui<'_>, tab: &mut Tab, response: &cpui::Response) {
    let selected = tab.has_selection;
    ui.context_menu(response).children(|ui| {
        if crate::assets::context_action(
            ui,
            "copy",
            crate::assets::t("common.copy"),
            selected,
            false,
        ) && let Some(text) = tab.session.as_ref().and_then(Session::selection_text)
        {
            ui.copy_text(text);
        }
        if crate::assets::context_action(
            ui,
            "corner-down-left",
            crate::assets::t("common.paste"),
            tab.exited.is_none() && tab.session.is_some(),
            false,
        ) && let Some(text) = ui.clipboard_text()
        {
            tab.input(text, true);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        ui.menu_separator();
        if crate::assets::context_action(
            ui,
            "arrow-down",
            crate::assets::t("ssh.bottom"),
            true,
            false,
        ) {
            tab.scroll = -5000;
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    });
}

fn terminal_shortcuts(ui: &mut Ui<'_>, tab: &mut Tab, header: Option<&cpui::Response>, rows: u16) {
    for index in 0..ui.input().shortcuts.len() {
        let shortcut = ui.input().shortcuts[index];
        if copies_selection(shortcut, true) {
            let text = tab.session.as_ref().and_then(Session::selection_text);
            if copies_selection(shortcut, text.is_some()) {
                if let Some(text) = text {
                    ui.copy_text(text);
                }
                continue;
            }
        }
        if shortcut.key == KeyCode::Named(Key::Tab) && shortcut.mods.ctrl {
            if let Some(header) = header {
                ui.focus(header);
                return;
            }
            continue;
        }
        if shortcut.mods.shift
            && !shortcut.mods.ctrl
            && !shortcut.mods.alt
            && !tab.alt_screen
            && matches!(shortcut.key, KeyCode::Named(Key::PageUp | Key::PageDown))
        {
            tab.scroll = (tab.scroll
                + if shortcut.key == KeyCode::Named(Key::PageUp) {
                    rows as i32
                } else {
                    -(rows as i32)
                })
            .clamp(-5000, 5000);
            ui.request_repaint_after(std::time::Duration::ZERO);
            continue;
        }
        if let Some(bytes) = shortcut_bytes(shortcut, tab.app_cursor)
            && !tab.input(bytes, false)
        {
            break;
        }
    }
}
