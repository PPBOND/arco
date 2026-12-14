use crate::ssh_hosts::{Book, Login, Picker};
use crate::{Conversation, assets};
use arco_ssh_terminal::{SelectionKind, Session, Size, Span};
use cpui::{Color, Font, Key, KeyCode, Rect, Sizing, Ui};
use std::sync::{Arc, mpsc};
#[path = "ssh_picker.rs"]
mod picker;
#[path = "ssh_sessions.rs"]
mod sessions;

pub(crate) const DEFAULT_HEIGHT: f32 = 280.;
pub(crate) const MIN_HEIGHT: f32 = 160.;
const HEADER: f32 = 32.;
const INSET: f32 = 8.;
pub(crate) const FOOTER: f32 = 30.;
// The header and a composer with two lines, its toolbar and the place row under it.
pub(crate) const CHAT_ROOM: f32 = 256. - FOOTER;
pub(crate) fn max_height(height: f32) -> f32 {
    (height * 0.7)
        .min(height - CHAT_ROOM - FOOTER)
        .floor()
        .max(HEADER + INSET * 2. + 18.)
}

#[derive(Default)]
struct Tab {
    id: u64,
    title: String,
    session: Option<Session>,
    revision: Option<u32>,
    lines: Vec<Vec<Span>>,
    cursor: Option<(usize, usize, &'static str)>,
    app_cursor: bool,
    alt_screen: bool,
    viewport: Option<Rect>,
    wheel: f32,
    scroll: i32,
    selection: Vec<(usize, usize, usize)>,
    has_selection: bool,
    dragging: bool,
    drag_scroll: Option<std::time::Instant>,
    exited: Option<u32>,
    login: Option<Login>,
    ordinal: usize,
    error: String,
    focus_on_show: bool,
    #[cfg(test)]
    inputs: Vec<(String, bool)>,
}
enum Event {
    Connected(u64, Result<Session, String>),
    Hosts(u64, Vec<arco_ssh_terminal::Host>),
    Identity(u64, Option<String>),
    Config(u64, Result<(), String>),
    Forgotten(u64, Result<(), String>),
}
impl Tab {
    fn input(&mut self, text: String, paste: bool) -> std::io::Result<()> {
        if self.exited.is_some() {
            return Ok(());
        }
        #[cfg(test)]
        self.inputs.push((text.clone(), paste));
        if let Some(session) = &self.session {
            session.input(text, paste)
        } else {
            Ok(())
        }
    }
}
pub struct Terminals {
    pub open: bool,
    pub(crate) in_gutter: bool,
    pub focused: bool,
    pub(crate) height: f32,
    pub(crate) shown_height: f32,
    tabs: Vec<Tab>,
    selected: usize,
    next: u64,
    identity: String,
    password: String,
    password_auth: bool,
    remember: bool,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    picker: Picker,
    pending: Option<u64>,
    preferences: Vec<(&'static str, serde_json::Value)>,
    background: u32,
    menu_open: bool,
    host_menu_open: bool,
    confirm_close: Option<u64>,
    focus_footer: bool,
}
impl Default for Terminals {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            open: false,
            in_gutter: false,
            focused: false,
            height: DEFAULT_HEIGHT,
            shown_height: DEFAULT_HEIGHT,
            tabs: Vec::new(),
            selected: 0,
            next: 0,
            identity: String::new(),
            password: String::new(),
            password_auth: false,
            remember: false,
            tx,
            rx,
            picker: Picker::default(),
            pending: None,
            preferences: Vec::new(),
            background: 0,
            menu_open: false,
            host_menu_open: false,
            confirm_close: None,
            focus_footer: false,
        }
    }
}
impl Conversation {
    pub(crate) fn ssh_footer(&mut self, ui: &mut Ui<'_>) {
        self.ssh.background = picker::terminal_background(&self.product.prefs);
        let mut trigger = None;
        let main_width = ui.available_width();
        let footer = ui.row();
        let footer = if self.ssh.in_gutter {
            footer.absolute().right(0).bottom(10).w(44)
        } else {
            footer.w_fill()
        };
        footer.h(FOOTER).px(8).items_center().children(|ui| {
            ui.spacer();
            let label = assets::t("ssh.title");
            let icon = assets::icon(ui, "square-terminal", false);
            let badge = !self.ssh.open
                && self
                    .ssh
                    .tabs
                    .iter()
                    .any(|tab| tab.session.is_some() && tab.exited.is_none());
            let mut theme = ui.theme();
            theme.secondary = assets::color(&assets::current_palette()["accent"]);
            // The SVG carries its color; the opened ghost fill stays flat on hover.
            theme.secondary_foreground = theme.secondary;
            theme.muted = theme.secondary;
            let response = ui.with_theme(theme, |ui| {
                ui.row().size(28, 28).gap(0).children(|ui| {
                    let response = ui
                        .button(label)
                        .icon(&icon)
                        .icon_size(16.)
                        .icon_only()
                        .small()
                        .expanded(self.ssh.open)
                        .variant(if self.ssh.open {
                            cpui::ButtonVariant::Secondary
                        } else {
                            cpui::ButtonVariant::Ghost
                        })
                        .tooltip(label)
                        .response();
                    if badge {
                        ui.column()
                            .absolute()
                            .right(4)
                            .top(4)
                            .size(6, 6)
                            .rounded(3)
                            .bg(Color::hex(0x00bc7d))
                            .children(|_| {});
                    }
                    response
                })
            });
            if response.clicked() {
                self.ssh.menu_open = false;
                self.ssh.host_menu_open = false;
                self.ssh.open = !self.ssh.open;
                if self.ssh.open && self.ssh.tabs.is_empty() {
                    self.ssh.open_picker(ui, &self.product.prefs);
                } else {
                    self.ssh.picker.open = false;
                    self.ssh.password.clear();
                    if self.ssh.open
                        && let Some(tab) = self.ssh.tabs.get_mut(self.ssh.selected)
                    {
                        tab.focus_on_show = true;
                    }
                }
                ui.request_repaint_after(std::time::Duration::ZERO);
            }
            trigger = Some(response);
            if std::mem::take(&mut self.ssh.focus_footer) {
                ui.focus(&response);
            }
        });
        if let Some(trigger) = trigger {
            ui.global_key("ssh-host-picker", |ui| {
                self.ssh.show_picker(ui, &trigger, main_width)
            });
        }
        self.ssh_preferences();
    }
    pub(crate) fn ssh_ui(&mut self, ui: &mut Ui<'_>) {
        self.ssh.focused = false;
        self.poll_ssh();
        if !self.ssh.open {
            return;
        }
        ui.global_key("ssh-pane", |ui| {
            self.ssh.show(ui, &self.product.prefs);
            self.ssh.close_dialog(ui);
        });
    }
    pub(crate) fn ssh_preferences(&mut self) {
        for (key, value) in std::mem::take(&mut self.ssh.preferences) {
            self.pref(key, value);
        }
    }
    pub(crate) fn poll_ssh(&mut self) {
        self.ssh.poll();
        self.ssh_preferences();
    }
}
impl Terminals {
    pub(crate) fn poll(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            let (id, result) = match event {
                Event::Connected(id, result) => (id, result),
                other => {
                    self.picker_event(other);
                    continue;
                }
            };
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
                match result {
                    Ok(session) => {
                        tab.session = Some(session);
                        tab.focus_on_show = true;
                        if let Some(login) = tab.login.take() {
                            self.picker.book.remember(&tab.title, login);
                            self.preferences.extend(self.picker.book.patch());
                        }
                        if self.pending == Some(id) {
                            self.picker.open = false;
                        }
                    }
                    Err(error) => {
                        tab.exited = Some(1);
                        self.picker.error = error;
                        if self.pending == Some(id) {
                            self.picker.form = Some(tab.title.clone());
                            self.picker.open = self.open;
                            self.picker.focus = true;
                            let at = self.tabs.iter().position(|tab| tab.id == id).unwrap();
                            self.close_tab(at);
                        }
                    }
                }
            }
            if self.pending == Some(id) {
                self.pending = None;
            }
            // An unowned late Session drops here and terminates its own Job.
        }
        for tab in &mut self.tabs {
            if let Some(session) = &tab.session {
                tab.exited = session.exit_code();
            }
        }
    }
    fn request_close(&mut self, ui: &mut Ui<'_>, id: u64) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        if tab
            .session
            .as_ref()
            .is_some_and(|session| session.exit_code().is_none())
        {
            self.confirm_close = Some(id);
            self.menu_open = false;
            self.host_menu_open = false;
            ui.open_dialog("ssh-disconnect");
        } else {
            self.finish_close(id);
        }
    }
    fn close_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(id) = self.confirm_close else { return };
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == id) else {
            self.confirm_close = None;
            ui.close_dialog("ssh-disconnect");
            return;
        };
        if !ui.is_dialog_open("ssh-disconnect") {
            self.confirm_close = None;
            return;
        }
        let title = format!("{} · {}", assets::t("ssh.close"), tab.label());
        ui.dialog("ssh-disconnect")
            .title(title)
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let (cancel, disconnect) = crate::settings::dialog_footer(ui, |ui| {
                    let cancel = ui.button(assets::t("common.cancel")).ghost().clicked();
                    let disconnect = ui.button(assets::t("ssh.disconnect")).danger().clicked();
                    (cancel, disconnect)
                });
                if cancel || disconnect {
                    self.confirm_close = None;
                    ui.close_dialog("ssh-disconnect");
                    if disconnect {
                        self.finish_close(id);
                    }
                }
            });
    }
    fn finish_close(&mut self, id: u64) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if self.pending == Some(id) {
            self.pending = None;
        }
        self.close_tab(at);
        if self.tabs.is_empty() {
            self.focus_footer = true;
            self.menu_open = false;
            self.host_menu_open = false;
            self.open = false;
            self.picker.open = false;
        }
    }
    fn close_tab(&mut self, at: usize) {
        let selected = self.tabs.get(self.selected).map(|tab| tab.id);
        let replaced = selected == self.tabs.get(at).map(|tab| tab.id);
        self.tabs.remove(at);
        self.selected = selected
            .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
            .unwrap_or_else(|| at.min(self.tabs.len().saturating_sub(1)));
        if replaced && let Some(tab) = self.tabs.get_mut(self.selected) {
            tab.focus_on_show = true;
        }
    }
    pub fn live_titles(&self) -> impl Iterator<Item = &str> {
        self.tabs
            .iter()
            .filter(|tab| {
                tab.exited.is_none()
                    && (self.pending == Some(tab.id)
                        || tab
                            .session
                            .as_ref()
                            .is_some_and(|session| session.exit_code().is_none()))
            })
            .map(|tab| tab.title.as_str())
    }
    pub fn has_sessions(&self) -> bool {
        self.live_titles().next().is_some()
    }
    fn show(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
        let bg = picker::terminal_background(prefs);
        self.background = bg;
        let show_list =
            self.tabs.len() > 1 && prefs["sshSessionList"] != false && ui.available_width() >= 544.;
        ui.column()
            .w_fill()
            .h(self.shown_height)
            .bg(Color::hex(bg))
            .gap(0)
            .children(|ui| {
                // The original's top border and header rule, inside the header's 32 px.
                let border = ui.theme().border;
                ui.column().w_fill().h(1).bg(border).children(|_| {});
                let header = self.header(ui, prefs);
                ui.column()
                    .w_fill()
                    .h(1)
                    .bg(border.alpha(0.6))
                    .children(|_| {});
                ui.row().fill().gap(0).children(|ui| {
                    if let Some(tab) = self.tabs.get_mut(self.selected) {
                        let mut error = std::mem::take(&mut tab.error);
                        let terminal_height = (self.shown_height - HEADER - INSET * 2.).max(18.);
                        ui.column().fill().gap(0).children(|ui| {
                            let width = ui.available_width();
                            ui.column().fill().p(INSET).gap(0).children(|ui| {
                                ui.key(("ssh-terminal", tab.id), |ui| {
                                    grid(
                                        ui,
                                        tab,
                                        bg,
                                        &mut error,
                                        &mut self.focused,
                                        header.as_ref(),
                                        terminal_height,
                                    )
                                });
                            });
                            if !error.is_empty() {
                                error_pill(ui, &error, width);
                            }
                        });
                        tab.error = error;
                    } else {
                        ui.column().fill().center().px(16).children(|ui| {
                            let mut theme = ui.theme();
                            theme.control_height_sm = 28.;
                            theme.font_size_sm = 14.;
                            let clicked = ui.with_theme(theme, |ui| {
                                let ink = ui.theme().foreground;
                                let icon = assets::icon_color_at(ui, "plus", false, ink, 14.);
                                ui.button(assets::t("ssh.newConnection"))
                                    .icon(&icon)
                                    .icon_size(14.)
                                    .outline()
                                    .small()
                                    .clicked()
                            });
                            if clicked {
                                self.open_picker(ui, prefs);
                            }
                        });
                    }
                    if show_list {
                        let border = ui.theme().border.alpha(0.6);
                        ui.column().w(1).h_fill().bg(border).children(|_| {});
                        self.session_list(ui);
                    }
                });
            });
    }
}
/// The session's last error, floating at the bottom left of the terminal as in the original, so
/// the screen keeps its size.
fn error_pill(ui: &mut Ui<'_>, error: &str, width: f32) {
    let theme = ui.theme();
    let color = assets::color(&assets::current_palette()["error"]);
    ui.row()
        .absolute()
        .bottom(8)
        .left(12)
        .max_w(width * 0.7)
        .h(26)
        .px(8)
        .items_center()
        .rounded(6)
        .bg(theme.background.alpha(0.95))
        .border(1, theme.border.alpha(0.8))
        .shadow(1, 1, Color::hex(0).alpha(0.05))
        .children(|ui| {
            ui.text(error)
                .text_sm()
                .text_color(color)
                .truncate()
                .tooltip(error);
        });
}
fn header_button(ui: &mut Ui<'_>, name: &str, label: &str) -> bool {
    let icon = assets::icon_color_at(ui, name, false, ui.theme().muted_foreground, 14.);
    ui.button(label)
        .icon(&icon)
        .icon_size(14.)
        .icon_only()
        .ghost()
        .small()
        .tooltip(label)
        .clicked()
}
/// The default foreground arco-ssh-terminal picks for this background.
fn ink(background: u32) -> u32 {
    let [_, r, g, b] = background.to_be_bytes();
    let light = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 >= 138_000;
    if light { 0x202630 } else { 0xe2e8f0 }
}
fn grid(
    ui: &mut Ui<'_>,
    tab: &mut Tab,
    background: u32,
    error: &mut String,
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
            if let Some(bytes) = wheel_keys(lines, tab.app_cursor)
                && let Err(e) = tab.input(bytes, false)
            {
                *error = e.to_string();
            }
        } else {
            scroll = scroll.saturating_sub(lines).clamp(-5000, 5000);
        }
    }
    if let Some(session) = &tab.session {
        match session.frame(tab.revision, Size::new(cols, rows), scroll, background) {
            Ok(Some(frame)) => {
                if frame.full || tab.lines.len() != frame.rows {
                    tab.lines.clear();
                    tab.lines.resize_with(frame.rows, Vec::new);
                }
                for (row, line) in frame.lines {
                    if let Some(target) = tab.lines.get_mut(row) {
                        *target = line;
                    }
                }
                tab.cursor = frame.cursor;
                tab.app_cursor = frame.app_cursor;
                tab.alt_screen = frame.alt_screen;
                tab.exited = frame.exit_code;
                tab.selection = frame.selection;
                tab.has_selection = frame.has_selection;
                tab.revision = Some(frame.revision);
            }
            Ok(None) => {}
            Err(e) => *error = e.to_string(),
        }
    }
    let response = ui
        .canvas(Sizing::FILL, Sizing::FILL)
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
            p.rect(
                Rect::new(0., 0., width, rows as f32 * height),
                Color::hex(background),
            );
            for (row, line) in tab.lines.iter().enumerate() {
                for Span(col, count, _, bg, _, _) in line {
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
                    if style & 4 != 0 {
                        p.line(
                            (*col as f32 * cell, row as f32 * height + height - 2.),
                            (
                                (*col + *count) as f32 * cell,
                                row as f32 * height + height - 2.,
                            ),
                            1.,
                            Color::hex(*fg),
                        );
                    }
                }
            }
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
        });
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
            let rect = response.rect();
            let direction = if pointer.1 < rect.y {
                1
            } else if pointer.1 >= rect.y + rect.h {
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
        if changed {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    }
    if !ui.input().down {
        tab.dragging = false;
        tab.drag_scroll = None;
    }
    *focused = ui.is_focused(&response) || response.clicked() || response.pressed();
    let selected = tab.has_selection;
    ui.context_menu(&response).children(|ui| {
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
            if let Err(e) = tab.input(text, true) {
                *error = e.to_string();
            }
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
    let input_blocked = blocked || ui.has_overlay();
    if !input_blocked
        && let Some(ime) = ui.ime_on(&response)
        && !ime.text().is_empty()
        && tab.exited.is_none()
    {
        if let Err(e) = tab.input(ime.text().into(), ime.pasted()) {
            *error = e.to_string();
        }
        ui.request_repaint_after(std::time::Duration::ZERO);
    }
    if ui.is_focused(&response) && ui.input().preedit.is_empty() && !input_blocked {
        for shortcut in ui.input().shortcuts.clone() {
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
            let bytes = shortcut_bytes(shortcut, tab.app_cursor);
            if let Some(bytes) = bytes
                && let Err(e) = tab.input(bytes, false)
            {
                *error = e.to_string();
            }
        }
    }
}
fn selection_cell(
    rect: Rect,
    (x, y): (f32, f32),
    cell: f32,
    height: f32,
    cols: u16,
    rows: u16,
) -> (usize, usize, bool) {
    let x = ((x - rect.x) / cell).clamp(0., cols as f32 - 0.001);
    let y = ((y - rect.y) / height).floor().clamp(0., (rows - 1) as f32);
    (
        y as usize,
        (x.floor() as usize).min(cols as usize - 1),
        x.fract() >= 0.5,
    )
}
fn copies_selection(shortcut: cpui::Shortcut, selected: bool) -> bool {
    shortcut.mods.ctrl
        && !shortcut.mods.alt
        && matches!(shortcut.key, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&'c'))
        && (shortcut.mods.shift || selected)
}
fn wheel_lines(remainder: &mut f32, pixels: f32, height: f32) -> i32 {
    if !pixels.is_finite() {
        return 0;
    }
    *remainder = (*remainder + pixels / height).clamp(-5000., 5000.);
    let lines = remainder.trunc() as i32;
    *remainder -= lines as f32;
    lines
}
fn wheel_keys(lines: i32, app: bool) -> Option<String> {
    (lines != 0).then(|| {
        format!(
            "\x1b{}{}",
            if app { 'O' } else { '[' },
            if lines < 0 { 'A' } else { 'B' }
        )
        .repeat(lines.unsigned_abs().min(12) as usize)
    })
}
fn shortcut_bytes(shortcut: cpui::Shortcut, app: bool) -> Option<String> {
    if matches!(shortcut.key,KeyCode::Char(ch)if ch.eq_ignore_ascii_case(&'v') && shortcut.mods.ctrl)
        || shortcut.key == KeyCode::Named(Key::Insert) && shortcut.mods.shift && !shortcut.mods.ctrl
    {
        return None;
    }
    match shortcut.key {
        KeyCode::Named(key) => key_bytes(
            key,
            app,
            shortcut.mods.ctrl,
            shortcut.mods.shift,
            shortcut.mods.alt,
        ),
        KeyCode::Char(ch) if shortcut.mods.ctrl => {
            char::from_u32((ch.to_ascii_uppercase() as u32) & 31).map(|c| c.to_string())
        }
        KeyCode::Char(ch) if shortcut.mods.alt => Some(format!("\x1b{ch}")),
        _ => None,
    }
}
fn key_bytes(key: Key, app: bool, ctrl: bool, shift: bool, alt: bool) -> Option<String> {
    let modifier = 1 + u8::from(shift) + u8::from(alt) * 2 + u8::from(ctrl) * 4;
    let arrow = match key {
        Key::Up => Some('A'),
        Key::Down => Some('B'),
        Key::Right => Some('C'),
        Key::Left => Some('D'),
        Key::Home => Some('H'),
        Key::End => Some('F'),
        _ => None,
    };
    if let Some(end) = arrow {
        return Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{end}")
        } else {
            format!("\x1b{}{end}", if app { 'O' } else { '[' })
        });
    }
    Some(match key {
        Key::Enter => "\r".into(),
        Key::Backspace => "\x7f".into(),
        Key::Tab => {
            if shift {
                "\x1b[Z".into()
            } else {
                "\t".into()
            }
        }
        Key::Escape => "\x1b".into(),
        Key::Delete => "\x1b[3~".into(),
        Key::Insert => "\x1b[2~".into(),
        Key::PageUp => "\x1b[5~".into(),
        Key::PageDown => "\x1b[6~".into(),
        Key::F1 => "\x1bOP".into(),
        Key::F2 => "\x1bOQ".into(),
        Key::F3 => "\x1bOR".into(),
        Key::F4 => "\x1bOS".into(),
        Key::F5 => "\x1b[15~".into(),
        Key::F6 => "\x1b[17~".into(),
        Key::F7 => "\x1b[18~".into(),
        Key::F8 => "\x1b[19~".into(),
        Key::F9 => "\x1b[20~".into(),
        Key::F10 => "\x1b[21~".into(),
        Key::F11 => "\x1b[23~".into(),
        Key::F12 => "\x1b[24~".into(),
        _ => return None,
    })
}
#[cfg(test)]
mod tests {
    #[test]
    fn open_terminal_footer_uses_the_original_accent_fill_in_every_palette_and_mode() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        for palette in assets::product()["themes"].as_array().unwrap() {
            for mode in ["light", "dark"] {
                let mut app = crate::Conversation::default();
                app.product.prefs =
                    serde_json::json!({"themeId":palette["id"],"theme":mode,"language":"zh"});
                app.ssh.open = true;
                app.ssh.tabs.push(tab(1));
                let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
                d.frame();
                let button = d.node(Role::Button, "SSH 终端");
                assert_eq!(button.is_expanded(), Some(true));
                let bounds = button.bounds().unwrap();
                let sample = d.r.snapshot();
                let pixel = sample.pixels
                    [(bounds.y0 as usize + 14) * sample.width as usize + bounds.x0 as usize + 4]
                    & 0xffffff;
                let accent = &palette[mode]["accent"];
                let expected = (accent[0].as_u64().unwrap() as u32) << 16
                    | (accent[1].as_u64().unwrap() as u32) << 8
                    | accent[2].as_u64().unwrap() as u32;
                assert_eq!(pixel, expected, "{} {mode}", palette["id"]);
                d.ctx.input.pointer = Some((
                    (bounds.x0 + bounds.x1) as f32 / 2.,
                    (bounds.y0 + bounds.y1) as f32 / 2.,
                ));
                d.frame();
                let hovered = d.r.snapshot();
                let pixel = hovered.pixels
                    [(bounds.y0 as usize + 14) * hovered.width as usize + bounds.x0 as usize + 4]
                    & 0xffffff;
                assert_eq!(pixel, expected, "{} {mode} hovered", palette["id"]);
            }
        }
    }
    #[test]
    fn terminal_footer_keeps_the_original_right_hand_entry_and_first_connection_flow() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let app = crate::Conversation::default();
        let label = assets::text(&app.product.prefs, "ssh.title");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        let bounds = d.node(Role::Button, &label).bounds().unwrap();
        assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(false));
        assert_eq!(
            (bounds.x0, bounds.y0, bounds.width(), bounds.height()),
            (1116., 720. - (f64::from(FOOTER) + 28.) / 2., 28., 28.)
        );
        d.click(Role::Button, &label);
        d.frame();
        assert!(d.app.0.ssh.open);
        assert!(d.app.0.ssh.picker.open);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.role() == Role::Dialog && !n.is_modal())
        );
        d.key(Key::Escape);
        d.frame();
        assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(true));
        d.click(Role::Button, &label);
        d.frame();
        assert!(!d.app.0.ssh.open);
        assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(false));
    }
    #[test]
    fn a_long_draft_stays_visible_and_its_real_send_button_sends_every_line() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.ssh.open = true;
        app.ssh.height = 364.;
        app.ssh.tabs.push(tab(1));
        let draft = (1..=10)
            .map(|i| format!("line {i} 中文"))
            .collect::<Vec<_>>()
            .join("\n");
        app.drafts.insert(app.selected.clone(), draft.clone());
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        for _ in 0..4 {
            d.frame();
        }
        let input = d
            .node(
                Role::MultilineTextInput,
                crate::assets::t("native.messageLabel"),
            )
            .bounds()
            .unwrap();
        let send = d
            .node(Role::Button, crate::assets::t("composer.send"))
            .bounds()
            .unwrap();
        assert!(
            input.y0 >= 48. && input.y1 <= CHAT_ROOM as f64,
            "input={input:?}"
        );
        assert!(
            input.height() > 30.,
            "The compact composer keeps its two-line default: {input:?}"
        );
        assert!(
            send.y0 >= input.y0 && send.y1 <= CHAT_ROOM as f64,
            "send={send:?}"
        );
        d.click(Role::Button, crate::assets::t("composer.send"));
        let mut sent = None;
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::Rpc(_, "threads.send", params) = command {
                sent = Some(params);
            }
        }
        let params = sent.expect("The visible send button reaches the real RPC boundary");
        assert_eq!(params["content"][0]["text"], draft);
    }
    #[test]
    fn search_keeps_its_own_toggle_shortcut_while_other_overlays_block_application_keys() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut d =
            crate::test_driver::Driver::with_size(Page(crate::Conversation::default()), 900., 600.);
        d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
        d.frame();
        d.frame();
        assert_eq!(
            d.nodes()
                .iter()
                .filter(|(_, n)| n.role() == Role::Dialog)
                .count(),
            1
        );
        d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
        d.frame();
        d.frame();
        assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    }
    #[test]
    fn a_loaded_conversation_keeps_its_composer_beside_ssh_and_a_narrow_workspace() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.product.prefs["chatFontSize"] = serde_json::json!(15.5);
        app.ssh.open = true;
        app.ssh.height = 364.;
        app.ssh.tabs.push(tab(1));
        app.drafts
            .insert(app.selected.clone(), "keep draft 中文".into());
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        d.frame();
        let editor = d.id(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel"),
        );
        let input = d
            .node(
                Role::MultilineTextInput,
                crate::assets::t("native.messageLabel"),
            )
            .bounds()
            .unwrap();
        let send = d
            .node(Role::Button, crate::assets::t("composer.send"))
            .bounds()
            .unwrap();
        assert!(
            input.y0 >= 48. && input.y1 <= CHAT_ROOM as f64,
            "input={input:?}"
        );
        assert!(
            send.y0 >= input.y0 && send.y1 <= CHAT_ROOM as f64,
            "send={send:?}"
        );
        d.app.0.workspace.open = true;
        d.app.0.workspace.tab = "changes".into();
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.0.workspace.sheet_opened);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.role() == Role::Dialog && n.is_modal())
        );
        let collapsed = d.app.0.product.prefs["sidebarCollapsed"].clone();
        for key in ['b', 'k'] {
            d.ctx.input.shortcuts.push(cpui::Shortcut::command(key));
            d.frame();
            d.frame();
            assert!(d.app.0.workspace.sheet_opened);
            assert_eq!(d.app.0.product.prefs["sidebarCollapsed"], collapsed);
            assert_eq!(
                d.nodes()
                    .iter()
                    .filter(|(_, n)| n.role() == Role::Dialog)
                    .count(),
                1
            );
        }
        d.key(Key::Escape);
        for _ in 0..3 {
            d.frame();
        }
        assert!(!d.app.0.workspace.open);
        assert_eq!(
            d.id(
                Role::MultilineTextInput,
                crate::assets::t("native.messageLabel")
            ),
            editor
        );
        assert_eq!(d.app.0.drafts[&d.app.0.selected], "keep draft 中文");
        let send = d
            .node(Role::Button, crate::assets::t("composer.send"))
            .bounds()
            .unwrap();
        assert!(send.y1 <= CHAT_ROOM as f64, "send={send:?}");
        d.app.0.ssh.height = 160.;
        d.app.0.workspace.open = true;
        for _ in 0..3 {
            d.frame();
        }
        assert!(!d.app.0.workspace.sheet_opened);
        assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
        let send = d
            .node(Role::Button, crate::assets::t("composer.send"))
            .bounds()
            .unwrap();
        assert!(
            send.y1 <= (600. - FOOTER - 160.) as f64 * 0.58,
            "send={send:?}"
        );
    }
    #[test]
    fn cancelled_terminal_resizing_preserves_the_previous_height() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let label = assets::text(&app.product.prefs, "ssh.resize");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        let (x, y) = crate::test_driver::center(&d.node(Role::Splitter, &label));
        d.ctx.input.pointer = Some((x, y));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some((x, y - 60.));
        d.frame();
        d.ctx.input.cancel = true;
        d.ctx.input.down = false;
        d.frame();
        assert_eq!(d.app.0.ssh.height, 280.);
        assert_eq!(d.app.0.ssh.shown_height, 280.);
    }
    #[test]
    fn a_short_terminal_window_keeps_the_minimum_pane_inside_the_viewport() {
        use cpui::App;
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 350.);
        d.frame();
        assert_eq!(d.app.0.ssh.height, DEFAULT_HEIGHT);
        assert_eq!(d.app.0.ssh.shown_height, 94.);
        let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
        assert!(
            (rect.y + rect.h + INSET + FOOTER - 350.).abs() < 0.1,
            "{rect:?}"
        );
    }
    #[test]
    fn terminal_height_keys_match_original_steps_bounds_and_accessible_values() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let label = assets::text(&app.product.prefs, "ssh.resize");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        assert_eq!(d.node(Role::Splitter, &label).numeric_value(), Some(280.));
        d.click(Role::Splitter, &label);
        for (key, expected) in [
            (Key::Up, 304.),
            (Key::Down, 280.),
            (Key::Home, 160.),
            (Key::End, 464.),
        ] {
            d.key(key);
            assert_eq!(d.app.0.ssh.height, expected);
            assert_eq!(d.app.0.ssh.shown_height, expected);
            assert_eq!(
                d.node(Role::Splitter, &label).numeric_value(),
                Some(expected as f64)
            );
            let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
            assert!(
                (rect.h - (expected - HEADER - INSET * 2.)).abs() < 0.1,
                "{rect:?}"
            );
        }
        d.app.0.ssh.open = false;
        d.frame();
        d.app.0.ssh.open = true;
        d.frame();
        assert_eq!(d.app.0.ssh.height, 464.);
    }
    #[test]
    fn terminal_drag_commits_on_release_and_double_click_resets_the_height() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let label = assets::text(&app.product.prefs, "ssh.resize");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        let (x, y) = crate::test_driver::center(&d.node(Role::Splitter, &label));
        d.ctx.input.pointer = Some((x, y));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some((x, y - 60.));
        d.frame();
        assert_eq!(d.app.0.ssh.height, 280.);
        d.ctx.input.down = false;
        d.ctx.input.released = true;
        d.frame();
        d.frame();
        assert_eq!(d.app.0.ssh.height, 340.);
        d.click(Role::Splitter, &label);
        d.click(Role::Splitter, &label);
        d.frame();
        assert_eq!(d.app.0.ssh.height, DEFAULT_HEIGHT);
    }
    #[test]
    fn terminal_geometry_keeps_original_header_actions_and_screen_insets() {
        use cpui::{App, accesskit::Role};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
        assert!((rect.x - 264.).abs() < 0.1, "{rect:?}");
        assert!((rect.y - (480. - FOOTER)).abs() < 0.1, "{rect:?}");
        assert!((rect.h - 232.).abs() < 0.1, "{rect:?}");
        let label = assets::t("ssh.newSessionTo").replace("{target}", "Host 1");
        let button = d.node(Role::Button, &label).bounds().unwrap();
        assert_eq!((button.width(), button.height()), (24., 24.));
        d.app.0.ssh.tabs[0].error = "bounded error ".repeat(200);
        d.frame();
        d.frame();
        // The error floats over the terminal, so the screen keeps its height.
        assert!((d.app.0.ssh.tabs[0].viewport.unwrap().h - 232.).abs() < 0.1);
    }
    #[test]
    fn a_terminal_context_menu_blocks_text_wheel_and_the_escape_that_dismisses_it() {
        use cpui::{App, accesskit::Role};
        struct Page(Terminals);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.show(ui, &serde_json::json!({}));
            }
        }
        let mut terminals = Terminals::default();
        terminals.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page(terminals), 700., 500.);
        let terminal = d
            .nodes()
            .into_iter()
            .find(|(_, n)| n.label() == Some(assets::t("ssh.title")))
            .expect("The localized SSH terminal canvas is accessible")
            .1;
        d.click_node(&terminal);
        d.type_text("before");
        assert_eq!(d.app.0.tabs[0].inputs, [("before".into(), false)]);
        let rect = d.app.0.tabs[0].viewport.unwrap();
        d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
        d.ctx.input.secondary = true;
        d.frame();
        d.frame();
        assert!(d.nodes().iter().any(|(_, n)| n.role() == Role::Menu));
        d.ctx.input.text = "blocked".into();
        d.ctx.input.scroll = 18.;
        d.ctx.input.shortcuts.push(cpui::Shortcut::new('v').ctrl());
        d.frame();
        d.ctx.input.keys.push(Key::Escape);
        d.ctx.input.shortcuts.push(cpui::Shortcut::new(Key::Escape));
        d.frame();
        d.frame();
        assert_eq!(d.app.0.tabs[0].inputs, [("before".into(), false)]);
        assert_eq!(d.app.0.tabs[0].wheel, 0.);
        d.click_node(&terminal);
        d.type_text("after");
        assert_eq!(
            d.app.0.tabs[0].inputs.last(),
            Some(&("after".into(), false))
        );
    }
    #[test]
    fn text_and_interrupt_in_the_same_frame_ignore_an_old_selection_flag() {
        use cpui::App;
        struct Page(Terminals);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.show(ui, &serde_json::json!({}));
            }
        }
        let mut terminals = Terminals::default();
        terminals.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page(terminals), 700., 500.);
        let terminal = d
            .nodes()
            .into_iter()
            .find(|(_, n)| n.label() == Some(assets::t("ssh.title")))
            .expect("The localized SSH terminal canvas is accessible")
            .1;
        d.click_node(&terminal);
        d.app.0.tabs[0].has_selection = true;
        d.ctx.input.text = "x".into();
        d.ctx.input.shortcuts.push(cpui::Shortcut::new('c').ctrl());
        d.frame();
        assert_eq!(
            d.app.0.tabs[0].inputs,
            [("x".into(), false), ("\x03".into(), false)]
        );
    }
    #[test]
    fn selection_drag_stops_on_release_and_overlay_without_moving_other_surfaces() {
        use cpui::App;
        struct Page {
            terminals: Terminals,
            modal: bool,
        }
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.modal {
                    ui.open_dialog("selection-blocker");
                }
                self.terminals.show(ui, &serde_json::json!({}));
                ui.dialog("selection-blocker").children(|ui| {
                    ui.button("OK");
                });
            }
        }
        let mut terminals = Terminals::default();
        terminals.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(
            Page {
                terminals,
                modal: false,
            },
            700.,
            500.,
        );
        let rect = d.app.terminals.tabs[0].viewport.unwrap();
        d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        assert!(d.app.terminals.tabs[0].dragging);
        d.ctx.input.pointer = Some((rect.x + 20., rect.y - 20.));
        d.frame();
        assert!(d.app.terminals.tabs[0].drag_scroll.is_some());
        d.app.modal = true;
        d.frame();
        d.frame();
        assert!(!d.app.terminals.tabs[0].dragging);
        d.ctx.input.down = false;
        d.ctx.input.released = true;
        d.frame();
        assert!(d.app.terminals.tabs[0].drag_scroll.is_none());
    }
    #[test]
    fn selection_pointer_positions_clamp_to_cells_and_keep_half_cell_sides() {
        let rect = Rect::new(10., 20., 640., 216.);
        assert_eq!(
            selection_cell(rect, (27., 57.), 8., 18., 80, 12),
            (2, 2, false)
        );
        assert_eq!(
            selection_cell(rect, (30., 57.), 8., 18., 80, 12),
            (2, 2, true)
        );
        assert_eq!(
            selection_cell(rect, (-50., -100.), 8., 18., 80, 12),
            (0, 0, false)
        );
        assert_eq!(
            selection_cell(rect, (900., 800.), 8., 18., 80, 12),
            (11, 79, true)
        );
    }
    #[test]
    fn copy_shortcuts_preserve_interrupt_without_a_selection() {
        let interrupt = cpui::Shortcut::new('c').ctrl();
        assert!(!copies_selection(interrupt, false));
        assert_eq!(shortcut_bytes(interrupt, false).as_deref(), Some("\x03"));
        assert!(copies_selection(interrupt, true));
        assert!(copies_selection(interrupt.shift(), false));
        assert!(!copies_selection(interrupt.alt(), true));
    }
    #[test]
    fn paste_shortcuts_never_add_a_control_character_to_the_clipboard_text() {
        for shortcut in [
            cpui::Shortcut::new('v').ctrl(),
            cpui::Shortcut::new('v').ctrl().shift(),
            cpui::Shortcut::new(Key::Insert).shift(),
            cpui::Shortcut::new('v').ctrl().alt(),
            cpui::Shortcut::new(Key::Insert).shift().alt(),
        ] {
            assert_eq!(shortcut_bytes(shortcut, false), None);
        }
        assert_eq!(
            shortcut_bytes(cpui::Shortcut::new('c').ctrl(), false).as_deref(),
            Some("\x03")
        );
        assert_eq!(
            shortcut_bytes(cpui::Shortcut::new('v').alt(), false).as_deref(),
            Some("\x1bv")
        );
        assert_eq!(
            shortcut_bytes(cpui::Shortcut::new(Key::Insert).ctrl().shift(), false).as_deref(),
            Some("\x1b[2~")
        );
    }
    fn tab(id: u64) -> Tab {
        Tab {
            id,
            title: format!("Host {id}"),
            ..Default::default()
        }
    }
    #[test]
    fn closing_tabs_keeps_the_selected_session_identity() {
        for (selected, closed, expected) in [(1, 0, 2), (1, 2, 2), (1, 1, 3), (2, 2, 2), (0, 2, 1)]
        {
            let mut terminals = Terminals {
                tabs: vec![tab(1), tab(2), tab(3)],
                selected,
                ..Default::default()
            };
            terminals.close_tab(closed);
            assert_eq!(terminals.tabs[terminals.selected].id, expected);
        }
    }
    #[test]
    fn hidden_terminals_drain_late_connection_results_without_restoring_closed_tabs() {
        let mut terminals = Terminals {
            tabs: vec![tab(1), tab(2)],
            ..Default::default()
        };
        terminals.close_tab(0);
        terminals.open = false;
        terminals
            .tx
            .send(Event::Connected(1, Err("closed connection".into())))
            .unwrap();
        terminals
            .tx
            .send(Event::Connected(2, Err("active connection failed".into())))
            .unwrap();
        terminals.poll();
        assert!(terminals.rx.try_recv().is_err());
        assert_eq!(terminals.tabs.len(), 1);
        assert_eq!(terminals.tabs[0].exited, Some(1));
        assert_eq!(terminals.picker.error, "active connection failed");
    }
    #[test]
    fn precise_wheels_accumulate_and_fullscreen_wheels_use_the_original_arrow_protocol() {
        let mut fraction = 0.;
        assert_eq!(wheel_lines(&mut fraction, 4., 18.), 0);
        assert_eq!(wheel_lines(&mut fraction, 4., 18.), 0);
        assert_eq!(wheel_lines(&mut fraction, 10., 18.), 1);
        assert_eq!(fraction, 0.);
        assert_eq!(wheel_keys(-2, true).as_deref(), Some("\x1bOA\x1bOA"));
        assert_eq!(wheel_keys(2, false).as_deref(), Some("\x1b[B\x1b[B"));
        assert_eq!(wheel_keys(5000, false).unwrap().len(), 12 * 3);
    }
    #[test]
    fn terminal_wheel_input_is_scoped_to_its_canvas() {
        use cpui::{App, Ui};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
        d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
        d.ctx.input.scroll = 9.;
        d.frame();
        assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
        d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
        d.ctx.input.command = true;
        d.ctx.input.scroll = 9.;
        d.frame();
        assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
        d.ctx.input.pointer = Some((rect.x + 20., 20.));
        d.ctx.input.scroll = 9.;
        d.frame();
        assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
    }
    #[test]
    fn a_modal_dialog_blocks_terminal_scrollback() {
        use cpui::App;
        struct Page {
            app: crate::Conversation,
            modal: bool,
        }
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.modal {
                    ui.open_dialog("wheel-blocker");
                }
                self.app.ssh_ui(ui);
                ui.dialog("wheel-blocker").title("Blocker").children(|ui| {
                    ui.button("OK");
                });
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(tab(1));
        let mut d = crate::test_driver::Driver::with_size(Page { app, modal: false }, 600., 500.);
        let rect = d.app.app.ssh.tabs[0].viewport.unwrap();
        d.app.modal = true;
        d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
        d.ctx.input.scroll = 18.;
        d.frame();
        assert_eq!(d.app.app.ssh.tabs[0].wheel, 0.);
        assert_eq!(d.app.app.ssh.tabs[0].scroll, 0);
    }
    #[test]
    fn application_shortcuts_leave_a_focused_terminal_alone() {
        use cpui::{App, Ui};
        struct Page(crate::Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs.push(super::Tab {
            id: 1,
            title: "fixture".into(),
            session: None,
            revision: None,
            lines: vec![],
            cursor: None,
            app_cursor: false,
            exited: None,
            ..Default::default()
        });
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        let terminal = d
            .nodes()
            .into_iter()
            .find(|(_, n)| n.label() == Some("SSH 终端"))
            .expect("terminal canvas")
            .1;
        d.click_node(&terminal);
        assert!(d.app.0.ssh.focused);
        for key in ['k', 'b'] {
            d.ctx.input.shortcuts.push(cpui::Shortcut::command(key));
            d.frame();
            d.frame();
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
            );
            assert_ne!(d.app.0.product.prefs["sidebarCollapsed"], true);
        }
        d.ctx
            .input
            .shortcuts
            .push(cpui::Shortcut::new(Key::Tab).ctrl());
        d.frame();
        d.frame();
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(cpui::accesskit::Role::Button, assets::t("ssh.switchHost"))
        );
    }
    use super::*;
    #[test]
    fn terminal_keys_keep_application_cursor_and_modifiers() {
        assert_eq!(
            key_bytes(Key::Up, true, false, false, false).as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(
            key_bytes(Key::Left, false, true, true, false).as_deref(),
            Some("\x1b[1;6D")
        );
        assert_eq!(
            key_bytes(Key::Enter, false, false, false, false).as_deref(),
            Some("\r")
        );
    }
}
