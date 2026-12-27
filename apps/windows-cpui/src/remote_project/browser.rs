//! The folder browser that a server over SSH and a paired computer share: one field that filters
//! or takes a path, the way from the host to the folder shown, and the folders in it.
use super::{ID, Ui};
use crate::{assets, settings::divider, work_header::token};
use cpui::{Color, Font, FontWeight, Key, Response};

const WIDTH: f32 = 468.;
/// Where the title, the icons of the rows and the way to the folder start.
const INSET: f32 = 20.;
const ROW: f32 = 36.;
/// The way to the folder: its text, the room beside each name and the arrow between two names.
const TEXT: f32 = 13.;
const PAD: f32 = 6.;
const ARROW: f32 = 14.;

fn paint(ui: &mut Ui<'_>, name: &str, ink: Color, size: f32) {
    let icon = assets::icon_color_at(ui, name, false, ink, size);
    ui.image(&icon).size(size, size);
}

fn highlight(on: bool) -> Color {
    let hover = assets::color(&assets::current_palette()["accent"]);
    if on { hover } else { hover.alpha(0.) }
}

pub(super) enum Leave {
    Back,
    Close,
}

/// The dialog around the browser. `content` also gets its width.
pub(super) fn frame(
    ui: &mut Ui<'_>,
    title: &str,
    back: bool,
    zh: bool,
    content: impl FnOnce(&mut Ui<'_>, f32),
) -> Option<Leave> {
    let width = (ui.window_size().0 - 32.).clamp(252., WIDTH);
    let mut leave = None;
    ui.dialog(ID)
        .title(title)
        .w(width)
        .compact()
        .children(|ui| {
            ui.column().w_fill().gap(0).children(|ui| {
                ui.row()
                    .w_fill()
                    .h(54)
                    .pl(if back { 10. } else { INSET })
                    .pr(12)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        if back
                            && assets::button(ui, "arrow-left", if zh { "返回" } else { "Back" })
                        {
                            leave = Some(Leave::Back);
                        }
                        ui.text(title)
                            .text_size(16.)
                            .font_semibold()
                            .truncate()
                            .w_fill();
                        if assets::button(ui, "x", if zh { "关闭" } else { "Close" }) {
                            leave = Some(Leave::Close);
                        }
                    });
                content(ui, width);
            });
        });
    leave
}

/// What the user opens in the list.
pub(super) enum Opened {
    /// A row, by its place in the full list.
    Row(usize),
    /// The path in the field.
    Path(String),
}

/// What the rows are, and what stands in for them when there are none.
pub(super) struct Kind<'t> {
    pub(super) icon: &'t str,
    /// Tells two lists apart, so each starts at its top.
    pub(super) scope: &'t str,
    pub(super) empty: (&'t str, &'t str),
    /// The field also takes a path.
    pub(super) paths: bool,
}

/// The field and the rows below it. The field keeps the focus while the arrows move through the
/// rows.
#[derive(Default)]
pub(super) struct Finder {
    pub(super) text: String,
    /// Takes the focus in the next frame.
    focus: bool,
    /// The field of the last frame, which takes the arrows before the text does.
    input: Option<Response>,
    hits: Vec<usize>,
    active: Option<usize>,
    reveal: bool,
    pointer: Option<(f32, f32)>,
}

impl Finder {
    pub(super) fn reset<'n>(&mut self, names: impl Iterator<Item = &'n str>) {
        self.text.clear();
        self.focus = true;
        self.filter(names);
    }

    pub(super) fn filter<'n>(&mut self, names: impl Iterator<Item = &'n str>) {
        let query = self.text.trim().to_lowercase();
        self.hits = names
            .enumerate()
            .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
            .map(|(at, _)| at)
            .collect();
        // Enter opens the first match of a query, and nothing before the user chose a row.
        self.active = (!query.is_empty() && !self.hits.is_empty()).then_some(0);
        self.reveal = true;
    }

    fn step(&mut self, forward: bool) {
        let Some(last) = self.hits.len().checked_sub(1) else {
            return;
        };
        self.active = Some(match (self.active, forward) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        });
        self.reveal = true;
    }

    /// The path in the field, if it holds one. Explorer copies paths in quotes.
    fn path(&self) -> Option<String> {
        let text = self.text.trim().trim_matches('"');
        let drive = matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        (drive || text.starts_with(['/', '\\'])).then(|| {
            // A drive alone names its current folder, not its root.
            let root = if drive && text.len() == 2 { "\\" } else { "" };
            format!("{text}{root}")
        })
    }

    /// Returns whether the text changed and whether Enter was pressed.
    pub(super) fn field(&mut self, ui: &mut Ui<'_>, hint: &str) -> (bool, bool) {
        let composing = !ui.input().preedit.is_empty();
        if !composing
            && self
                .input
                .as_ref()
                .is_some_and(|input| ui.is_focused(input))
        {
            for (key, forward) in [(Key::Down, true), (Key::Up, false)] {
                if ui.take_key(key) {
                    self.step(forward);
                }
            }
        }
        let ink = ui.theme().muted_foreground;
        let mut result = (false, false);
        ui.row().w_fill().px(16).children(|ui| {
            ui.row()
                .w_fill()
                .h(36)
                .px(11)
                .gap(8)
                .items_center()
                .rounded(9)
                .bg(highlight(true).alpha(0.7))
                .children(|ui| {
                    paint(ui, "search", ink, 15.);
                    let input = ui
                        .text_input(&mut self.text)
                        .unframed()
                        .w_fill()
                        .max_length(4096)
                        .placeholder(hint)
                        .aria_label(hint)
                        .response();
                    if std::mem::take(&mut self.focus) {
                        ui.focus(&input);
                    }
                    self.input = Some(input);
                    result = (input.changed(), input.submitted() && !composing);
                });
        });
        result
    }

    /// The rows, or what stands in for them. `row` gives a name and whether it can be opened, as
    /// a folder and a server can. `entered` opens the marked one.
    pub(super) fn rows<'n>(
        &mut self,
        ui: &mut Ui<'_>,
        kind: &Kind<'_>,
        zh: bool,
        entered: bool,
        row: impl Fn(usize) -> (&'n str, bool),
    ) -> Option<Opened> {
        if kind.paths
            && let Some(path) = self.path()
        {
            let label = if zh {
                format!("前往 {path}")
            } else {
                format!("Go to {path}")
            };
            let mut go = entered;
            ui.column().fill().px(8).py(6).children(|ui| {
                go |= entry(ui, "corner-down-left", &label, true, true).clicked();
            });
            return go.then_some(Opened::Path(path));
        }
        if self.hits.is_empty() {
            let (title, hint) = if self.text.trim().is_empty() {
                kind.empty
            } else if zh {
                ("没有匹配项", "换个关键词试试")
            } else {
                ("No matches", "Try another word")
            };
            blank(ui, kind.icon, title, hint);
            return None;
        }
        let pointer = ui.pointer();
        let moved = pointer != self.pointer;
        self.pointer = pointer;
        let mut chosen = self.active.filter(|_| entered);
        let mut hovered = None;
        ui.column().fill().px(8).py(6).children(|ui| {
            let list = ui.key((kind.scope, self.text.as_str()), |ui| {
                ui.list(self.hits.len())
                    .row_height(ROW)
                    .fill()
                    .show(|ui, at| {
                        let (label, opens) = row(self.hits[at]);
                        let icon = if opens { kind.icon } else { "file" };
                        let row = entry(ui, icon, label, self.active == Some(at), opens);
                        // The insets, the icon, the arrow and the gaps around them.
                        let room = row.rect().w - 24. - 17. - 14. - 20.;
                        let font = Font::ui(ui.theme().text_size(14.));
                        if ui.font_system().measure(font, label) > room {
                            ui.tooltip(&row, label);
                        }
                        if moved && row.hovered() {
                            hovered = Some(at);
                        }
                        if row.clicked() {
                            chosen = Some(at);
                        }
                    })
            });
            if std::mem::take(&mut self.reveal)
                && let Some(at) = self.active
            {
                ui.scroll_to_row(&list, at);
            }
        });
        if hovered.is_some() {
            self.active = hovered;
        }
        chosen.map(|at| Opened::Row(self.hits[at]))
    }
}

fn entry(ui: &mut Ui<'_>, icon: &str, label: &str, active: bool, opens: bool) -> Response {
    ui.action_row(label, None, |ui, _| {
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(ROW - 2.)
            .px(12)
            .gap(10)
            .items_center()
            .rounded(8)
            .bg(highlight(active))
            .children(|ui| {
                let ink = theme.muted_foreground.mix(theme.foreground, 0.22);
                paint(ui, icon, ink, 17.);
                ui.text(label).text_size(14.).truncate().w_fill();
                let faint = theme
                    .muted_foreground
                    .alpha(if active { 0.9 } else { 0.45 });
                if opens {
                    paint(ui, "chevron-right", faint, 14.);
                }
            });
    })
}

/// Stands where the rows would be.
fn blank(ui: &mut Ui<'_>, icon: &str, title: &str, hint: &str) {
    let ink = ui.theme().muted_foreground;
    ui.column().fill().center().px(28).gap(4).children(|ui| {
        tile(ui, icon, ink, 44.);
        ui.row().h(6).children(|_| {});
        ui.text(title).text_size(14.).font_medium();
        ui.text(hint)
            .text_size(12.5)
            .muted()
            .w_fill()
            .text_align(cpui::Align::Center);
    });
}

pub(super) fn tile(ui: &mut Ui<'_>, icon: &str, ink: Color, size: f32) {
    ui.row()
        .w(size)
        .h(size)
        .rounded(size * 0.3)
        .bg(ink.alpha(0.09))
        .justify_center()
        .items_center()
        .children(|ui| paint(ui, icon, ink, size * 0.46));
}

pub(super) fn loading(ui: &mut Ui<'_>) {
    ui.column().fill().center().children(|ui| {
        crate::activity::loading(ui, 18.);
    });
}

/// What went wrong, below the rows.
pub(super) fn notice(ui: &mut Ui<'_>, text: &str) {
    let ink = token("warningForeground");
    ui.row().w_fill().px(16).pb(12).children(|ui| {
        ui.row()
            .w_fill()
            .px(12)
            .py(9)
            .gap(9)
            .rounded(10)
            .bg(ink.alpha(0.09))
            .children(|ui| {
                paint(ui, "triangle-alert", ink, 16.);
                ui.text(text).text_size(13.).line_height(19).w_fill();
            });
    });
}

/// The folders from the root of a host down to `path`, each with its own path.
fn segments(path: &str) -> impl Iterator<Item = (&str, &str)> {
    let separator = if path.starts_with('/') { '/' } else { '\\' };
    let share = path.strip_prefix(r"\\").map(|rest| {
        // A share is the root of a network path.
        let end = rest
            .match_indices(separator)
            .nth(1)
            .map_or(path.len(), |(share, _)| share + 2);
        &path[..end]
    });
    let mut at = share.map_or(0, str::len);
    let parts = path[at..].split(separator).filter_map(move |part| {
        let end = at + part.len();
        at = end + 1;
        // Keep the separator of a drive root. POSIX folder names can also end in a colon.
        let end = if end == 2 && path.get(1..3) == Some(":\\") {
            at
        } else {
            end
        };
        (!part.is_empty()).then_some((part, &path[..end]))
    });
    share.into_iter().map(|root| (root, root)).chain(parts)
}

/// The name of the folder at `path`.
pub(super) fn name(path: &str) -> &str {
    segments(path).last().map_or(path, |(name, _)| name)
}

/// `text` cut to `room`, or nothing where only a few letters would fit.
pub(super) fn fitting(ui: &Ui<'_>, text: &str, room: f32) -> String {
    let font = Font::ui(ui.theme().font_size).weight(FontWeight::MEDIUM);
    let fits = |text: &str| ui.font_system().measure(font, text) <= room;
    if fits(text) {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(64).collect();
    while cut.chars().count() > 3 {
        cut.pop();
        let shown = format!("{}…", cut.trim_end());
        if fits(&shown) {
            return shown;
        }
    }
    String::new()
}

/// The way from the host to the folder shown. Returns the path of the place that the user opens.
/// A host with drives lists them at the empty path.
pub(super) fn trail(
    ui: &mut Ui<'_>,
    (icon, host): (&str, &str),
    path: &str,
    busy: bool,
    width: f32,
) -> Option<String> {
    let size = ui.theme().text_size(TEXT);
    let ink = ui.theme().muted_foreground;
    let measure =
        |text: &str, font: Font| ui.font_system().measure(font, text).ceil() + 1. + PAD * 2.;
    let parts: Vec<_> = segments(path).collect();
    let room = width - (INSET - PAD) * 2.;
    let first_width = (measure(host, Font::ui(size)) + 21.).min(room * 0.4);
    let widths: Vec<_> = parts
        .iter()
        .map(|(label, _)| measure(label, Font::ui(size).weight(FontWeight::MEDIUM)))
        .collect();
    let more = measure("…", Font::ui(size));
    // Keeps the folder shown and as many of those around it as fit.
    let mut hidden = 0;
    let mut shown: f32 = widths.iter().map(|width| width + ARROW).sum();
    while hidden + 1 < parts.len() {
        let dots = if hidden > 0 { more + ARROW } else { 0. };
        if first_width + dots + shown <= room {
            break;
        }
        shown -= widths[hidden] + ARROW;
        hidden += 1;
    }
    let mut opened = None;
    ui.row()
        .w_fill()
        .h(42)
        .px(INSET - PAD)
        .gap(0)
        .items_center()
        .children(|ui| {
            ui.row().w(first_width).children(|ui| {
                let row = ui.action_row(host, None, |ui, row| {
                    let lit = row.hovered() || row.focused();
                    label_box(ui, lit, |ui| {
                        if busy {
                            crate::activity::loading(ui, 15.);
                        } else {
                            paint(ui, icon, ink, 15.);
                        }
                        ui.text(host).text_size(TEXT).truncate().w_fill();
                    });
                });
                if row.clicked() {
                    opened = Some(if path.starts_with('/') { "/" } else { "" }.to_owned());
                }
            });
            if hidden > 0 {
                arrow(ui, ink);
                let (_, own) = parts[hidden - 1];
                let row = link(ui, "…", more);
                ui.tooltip(&row, own);
                if row.clicked() {
                    opened = Some(own.to_owned());
                }
            }
            for (at, &(label, own)) in parts.iter().enumerate().skip(hidden) {
                arrow(ui, ink);
                if at + 1 < parts.len() {
                    if link(ui, label, widths[at]).clicked() {
                        opened = Some(own.to_owned());
                    }
                } else {
                    ui.row().w_fill().px(PAD).children(|ui| {
                        ui.text(label)
                            .text_size(TEXT)
                            .font_medium()
                            .truncate()
                            .w_fill();
                    });
                }
            }
        });
    opened
}

fn arrow(ui: &mut Ui<'_>, ink: Color) {
    ui.row()
        .w(ARROW)
        .justify_center()
        .items_center()
        .children(|ui| paint(ui, "chevron-right", ink.alpha(0.6), 12.));
}

fn label_box(ui: &mut Ui<'_>, lit: bool, content: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .h(26)
        .px(PAD)
        .gap(PAD)
        .items_center()
        .rounded(7)
        .bg(highlight(lit))
        .children(content);
}

fn link(ui: &mut Ui<'_>, label: &str, width: f32) -> Response {
    ui.row().w(width).children(|ui| {
        ui.action_row(label, None, |ui, row| {
            let lit = row.hovered() || row.focused();
            label_box(ui, lit, |ui| {
                let text = ui.text(label).text_size(TEXT).truncate();
                let text = if lit { text } else { text.muted() };
                text.w_fill();
            });
        })
    })
}

/// A button's label and whether it can be used.
pub(super) type Button<'t> = Option<(&'t str, bool)>;

#[derive(Default)]
pub(super) struct Pressed {
    pub(super) create: bool,
    pub(super) cancel: bool,
    pub(super) confirm: bool,
}

pub(super) fn footer(
    ui: &mut Ui<'_>,
    zh: bool,
    create: Button<'_>,
    confirm: Button<'_>,
) -> Pressed {
    let mut pressed = Pressed::default();
    divider(ui);
    ui.row()
        .w_fill()
        .pl(8)
        .pr(16)
        .py(12)
        .gap(8)
        .items_center()
        .children(|ui| {
            if let Some((label, enabled)) = create {
                let ink = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "folder-plus", false, ink, 17.);
                pressed.create = ui
                    .button(label)
                    .icon(&icon)
                    .icon_size(17.)
                    .ghost()
                    .disabled(!enabled)
                    .clicked();
            }
            ui.spacer();
            pressed.cancel = ui
                .button(if zh { "取消" } else { "Cancel" })
                .ghost()
                .clicked();
            if let Some((label, enabled)) = confirm {
                pressed.confirm = ui.button(label).primary().disabled(!enabled).clicked();
            }
        });
    pressed
}

#[cfg(test)]
#[test]
fn every_folder_on_the_way_has_its_own_path() {
    let way = |path: &'static str| {
        segments(path)
            .map(|(name, own)| format!("{name}={own}"))
            .collect::<Vec<_>>()
    };
    assert!(way("").is_empty() && way("/").is_empty());
    assert_eq!(way(r"D:\"), [r"D:=D:\"]);
    assert_eq!(way(r"C:\a\中文"), [r"C:=C:\", r"a=C:\a", r"中文=C:\a\中文"]);
    assert_eq!(way("/srv/a b"), ["srv=/srv", "a b=/srv/a b"]);
    assert_eq!(way("/a:/b"), ["a:=/a:", "b=/a:/b"]);
    assert_eq!(way(r"\\nas\share"), [r"\\nas\share=\\nas\share"]);
    assert_eq!(
        way(r"\\nas\share\x"),
        [r"\\nas\share=\\nas\share", r"x=\\nas\share\x"]
    );
    assert_eq!((name(r"C:\a\code"), name("")), ("code", ""));
    let typed = |text: &str| {
        let finder = Finder {
            text: text.into(),
            ..Finder::default()
        };
        finder.path()
    };
    assert_eq!(typed(r#" "D:\a b" "#).as_deref(), Some(r"D:\a b"));
    assert_eq!(typed("d:").as_deref(), Some(r"d:\"));
    assert_eq!(typed("/srv").as_deref(), Some("/srv"));
    assert_eq!(typed("/srv:").as_deref(), Some("/srv:"));
    assert_eq!(typed("arco"), None);
}
