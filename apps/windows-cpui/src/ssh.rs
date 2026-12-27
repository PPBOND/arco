use crate::ssh_hosts::{Book, Login, Picker, Row};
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
    frame_background: Option<u32>,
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
    /// Restore this session if the new tab fails to start or is cancelled.
    return_to: Option<u64>,
    ordinal: usize,
    error: String,
    /// Why the console refused its last size, until it takes one.
    resize_error: Option<String>,
    focus_on_show: bool,
    #[cfg(test)]
    inputs: Vec<(String, bool)>,
    #[cfg(test)]
    reject_input: Option<std::io::Error>,
}
enum Event {
    Connected(u64, Result<(Session, Login), String>),
    Hosts(u64, Vec<arco_ssh_terminal::Host>),
    Identity(u64, Option<String>),
    Config(u64, Result<(), String>),
    Forgotten(u64, String, Result<(), String>),
}
impl Tab {
    fn input(&mut self, text: String, paste: bool) -> bool {
        if self.exited.is_some() {
            return false;
        }
        #[cfg(test)]
        self.inputs.push((text.clone(), paste));
        let result = self
            .session
            .as_ref()
            .map_or(Ok(()), |session| session.input(text, paste));
        #[cfg(test)]
        let result = self.reject_input.take().map_or(result, Err);
        if let Err(error) = result {
            self.error = error.to_string();
            return false;
        }
        self.error.clear();
        true
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Footer {
    Below,
    Gutter,
    Workspace,
}

pub struct Terminals {
    pub open: bool,
    pub(crate) footer: Footer,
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
    host_rows: Option<Vec<Row>>,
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
            footer: Footer::Below,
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
            host_rows: None,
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
        let footer = match self.ssh.footer {
            Footer::Below => footer.w_fill(),
            Footer::Gutter => footer.absolute().right(0).bottom(10).w(44),
            Footer::Workspace => footer.absolute().right(0).bottom(0).w(44),
        };
        footer.h(FOOTER).px(8).items_center().children(|ui| {
            ui.spacer();
            let response = self.ssh_button(ui);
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

    fn ssh_button(&self, ui: &mut Ui<'_>) -> cpui::Response {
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
        ui.with_theme(theme, |ui| {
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
        })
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
        if !self.ssh.preferences.is_empty() {
            let patch = self
                .ssh
                .preferences
                .drain(..)
                .map(|(key, value)| (key.to_owned(), value))
                .collect();
            self.apply_pref_patch(patch);
        }
    }
    pub(crate) fn poll_ssh(&mut self) {
        self.ssh.poll();
        self.ssh_preferences();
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
#[path = "ssh/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "ssh/grid_view.rs"]
mod grid_view;
#[path = "ssh/tabs.rs"]
mod tabs;
use grid_view::*;
