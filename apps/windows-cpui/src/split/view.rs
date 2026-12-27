//! Draws the conversations of a split window, and what stands beside them, as cards on the chrome.
use super::grid::{GAP, Plan};
use super::*;
use crate::{assets, surface};
use cpui::{Shortcut, Ui};

/// The least width of what stands beside the conversations.
const PANEL: f32 = 340.;
/// How much of the height the conversations keep when the panel goes below them.
const STACKED: f32 = 0.55;

/// A divider without a line. The gap between two cards shows where they end.
pub(crate) fn unseen(theme: cpui::Theme) -> cpui::Theme {
    let clear = theme.border.alpha(0.);
    cpui::Theme {
        border: clear,
        muted_foreground: clear,
        ..theme
    }
}

impl Split {
    /// What the global widget keys of a pane carry, so that two panes never share one.
    fn scope(pane: u64) -> u64 {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        // Even pane zero can show the same request form as the window's child inspector.
        let view = crate::instance::view();
        BuildHasherDefault::<DefaultHasher>::default().hash_one((view, "pane", pane))
    }
}

impl Conversation {
    /// Whether the window shows its conversations as cards, each with an edge of its own.
    pub(crate) fn cards(&self) -> bool {
        #[cfg(windows)]
        if self.remote_active() || self.computer_pending() {
            return false;
        }
        self.split.many() && self.product.settings_page.is_none() && !self.workflows_open()
    }

    /// What the global widget keys of the conversation in the view carry.
    pub(crate) fn pane_scope(&self) -> u64 {
        Split::scope(self.split.current)
    }

    /// Whether the keyboard acts on the conversation in the view.
    pub(crate) fn has_focus(&self) -> bool {
        self.split.focused == self.split.current
    }

    /// Whether something stands beside the conversation, or below it in a narrow window.
    fn card_beside(&self, ui: &Ui<'_>) -> bool {
        #[cfg(windows)]
        if self.panel_picker || self.browser_open() {
            return true;
        }
        self.side_open()
            || self.child.visible() && ui.window_size().0 >= 768.
            || self.workspace.open && !self.child.visible() && !self.workspace_sheet_needed(ui)
    }

    /// Whether the conversation has so little height that its messages need what the composer can
    /// spare.
    pub(crate) fn low_pane(&self) -> bool {
        self.split.room.is_some_and(|room| room < 460.)
    }

    /// The height of all conversations of a split window.
    pub(crate) fn cards_height(&self, ui: &Ui<'_>) -> f32 {
        let gap = surface::whole(ui, GAP);
        let mut room = surface::tray_height(ui);
        #[cfg(windows)]
        {
            if self.ssh.footer == crate::ssh::Footer::Below {
                room -= crate::ssh::FOOTER;
            }
            if self.ssh.open {
                room -= self.ssh.shown_height + gap;
            }
        }
        if self.card_beside(ui) && !self.beside(ui) {
            room = surface::whole(ui, (room - gap) * STACKED);
        }
        room.max(0.)
    }

    /// The conversations and what stands beside one of them.
    pub(crate) fn card_content(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.panel_picker || self.browser_open() {
            if !self.panel_picker {
                self.prepare_browser_pane(ui);
            }
            return self.with_card(ui, 0.48, |view, ui| {
                if view.panel_picker {
                    view.panel_launcher(ui);
                } else {
                    view.browser_pane(ui);
                }
            });
        }
        if !self.card_beside(ui) {
            self.conversation(ui);
        } else if self.side_open() {
            let wide = self.beside(ui);
            self.with_card(ui, 0.36, |view, ui| view.side_ui(ui, wide));
        } else if self.child.visible() {
            self.with_card(ui, 0.4, Self::child_ui);
        } else {
            self.with_card(ui, 0.42, Self::workspace_ui);
        }
    }

    /// Lays the conversations out with a card beside them, or below in a narrow window. The card
    /// takes `share` of the width at first, and leaves every column its least width if it can.
    fn with_card(
        &mut self,
        ui: &mut Ui<'_>,
        share: f32,
        draw: impl FnOnce(&mut Self, &mut Ui<'_>),
    ) {
        let theme = ui.theme();
        let (gap, room) = (surface::whole(ui, GAP), ui.available_width());
        let beside = self.beside(ui);
        let holder = self.split.current;
        let card = |view: &mut Self, ui: &mut Ui<'_>| {
            let edge = surface::Edge {
                line: surface::line(ui),
                flush: surface::Sides::of(ui, beside, true, true),
                marked: false,
            };
            let place = surface::card(ui, edge, |ui| view.pane_part(ui, draw));
            view.split.panel = Some(place);
            if view.pressed(ui, place) {
                view.split.focus(holder);
                ui.request_repaint();
            }
        };
        if !beside {
            let height = self.conversation_height(ui);
            ui.column().fill().gap(gap).children(|ui| {
                let top = ui.column().w_fill().h(height).gap(0);
                top.children(|ui| self.conversation(ui));
                ui.column().fill().children(|ui| card(self, ui));
            });
            return;
        }
        let most = (room - gap - PANEL).max(320.);
        let least = self.split.grid.least_width(gap).min(most);
        let panel = self.split.beside.unwrap_or(room * share);
        let before = (room - gap - panel).clamp(least, most);
        let mut width = before;
        let (_, divider) = ui.with_theme(unseen(theme), |ui| {
            ui.resizable(&mut width)
                .aria_label(assets::t("panel.resize"))
                .keyboard_step(16.)
                .divider_width(gap)
                .resize_on_release()
                .min(least)
                .min_rest(PANEL)
                .first(|ui| ui.with_theme(theme, |ui| self.conversation_beside_panel(ui)))
                .second_with_response(|ui| ui.with_theme(theme, |ui| card(self, ui)))
        });
        if divider.double_clicked() {
            self.split.beside = None;
        } else if (width - before).abs() > 0.01 {
            self.split.beside = Some(room - gap - width);
        }
    }

    /// Whether the message box of an open conversation is about to take the keyboard.
    fn keys_wanted(&self) -> bool {
        self.product.composer.request_focus || self.split.asks_for_keys()
    }

    /// Shows a part of the conversation in the view: itself, its side panel or the page in that. A
    /// part that asks for something over the window takes the focus, by whatever means the user
    /// got there, because only the conversation with the focus shows that.
    pub(crate) fn pane_part(&mut self, ui: &mut Ui<'_>, show: impl FnOnce(&mut Self, &mut Ui<'_>)) {
        let before = self.overlays_asked(ui);
        show(self, ui);
        if self.overlays_asked(ui) > before && !self.has_focus() && !self.keys_wanted() {
            self.split.focus(self.split.current);
            ui.request_repaint();
        }
    }

    /// Whether the pointer was just pressed in this card, and not on something above it.
    fn pressed(&self, ui: &Ui<'_>, place: cpui::Rect) -> bool {
        let input = ui.input();
        (input.pressed || input.secondary || input.middle_pressed)
            && !ui.has_overlay()
            && input.pointer.is_some_and(|(x, y)| place.contains(x, y))
    }

    /// How round the page of the browser has to be at the bottom, left and right, to stay within its
    /// card. It is a window of its own above everything that Arco draws.
    #[cfg(windows)]
    pub(crate) fn page_corners(&self, ui: &Ui<'_>, page: cpui::Rect) -> [f32; 2] {
        let hair = surface::hairline(ui);
        let card = self.split.panel.filter(|_| self.cards());
        let Some(card) = card.filter(|card| card.y + card.h - page.y - page.h < hair + 1.) else {
            return [0.; 2];
        };
        let round = |gap: f32| if gap > 0. { surface::RADIUS - hair } else { 0. };
        let sides = [page.x - card.x, card.x + card.w - page.x - page.w];
        sides.map(round)
    }

    /// Whether files that are dropped on the window go to the conversation in the view: to the one
    /// they are dropped on, or else to the one with the focus.
    pub(crate) fn takes_drop(&self, ui: &Ui<'_>) -> bool {
        if !self.cards() {
            return true;
        }
        let shown = (self.split.places.iter()).filter(|(pane, _)| self.split.shown(*pane));
        let under = ui.input().pointer.and_then(|(x, y)| {
            let mut shown = shown;
            shown.find(|(_, place)| place.contains(x, y))
        });
        under.map_or(self.split.focused, |(pane, _)| *pane) == self.split.current
    }

    /// The conversations, each in a card. The one at the top right leaves `right` pixels free for
    /// the buttons of the window.
    pub(crate) fn panes(&mut self, ui: &mut Ui<'_>, right: f32) {
        let size = (ui.available_width(), self.conversation_height(ui));
        let gap = surface::whole(ui, GAP);
        let focused = self.split.focused;
        let plan = self.split.grid.plan(size, gap, ui.scale_factor(), focused);
        let cards = plan.columns.iter().map(|column| column.cells.len());
        self.split.marks = cards.sum::<usize>() > 1;
        if let Some(moved) = self.columns(ui, &plan, 0, right) {
            match moved {
                Moved::Column(at, width) => self.split.grid.widen(&plan, at, width),
                Moved::Row(at, height) => self.split.grid.heighten(&plan, at, height),
                Moved::Even => self.split.grid.even(),
            }
            ui.request_repaint();
        }
    }

    /// A conversation that comes back on the screen shows what the reader saw last. Its list has
    /// forgotten that, whether another page was shown or the window was too small.
    pub(crate) fn show_again(&mut self, ui: &mut Ui<'_>) {
        // This is forgotten together with the place in the list.
        let back = ui.local_mut("shown", || true, std::mem::take);
        if back && self.restore.is_none() {
            self.restore = self.bookmarks.get(&self.selected).copied();
        }
    }

    fn columns(&mut self, ui: &mut Ui<'_>, plan: &Plan, at: usize, right: f32) -> Option<Moved> {
        let last = at + 1 == plan.columns.len();
        if last {
            return self.column(ui, plan, at, right);
        }
        let (theme, gap) = (ui.theme(), surface::whole(ui, GAP));
        let before = plan.columns[at].width;
        let both = before + plan.columns[at + 1].width;
        let least = super::grid::LEAST.0.min(both * 0.5);
        let mut width = before;
        let (mut inner, mut later) = (None, None);
        let (_, divider) = ui.with_theme(unseen(theme), |ui| {
            ui.resizable(&mut width)
                .aria_label(assets::t("split.resize"))
                .divider_width(gap)
                .resize_on_release()
                .min(least)
                .max(both - least)
                .min_rest(0.)
                .first(|ui| {
                    ui.with_theme(theme, |ui| inner = self.column(ui, plan, at, 8.));
                })
                .second_with_response(|ui| {
                    ui.with_theme(theme, |ui| later = self.columns(ui, plan, at + 1, right));
                })
        });
        if divider.double_clicked() {
            Some(Moved::Even)
        } else if (width - before).abs() > 0.01 {
            Some(Moved::Column(at, width))
        } else {
            inner.or(later)
        }
    }

    fn column(&mut self, ui: &mut Ui<'_>, plan: &Plan, at: usize, right: f32) -> Option<Moved> {
        let cells = &plan.columns[at].cells;
        let end = at + 1 == plan.columns.len() && right > 8.;
        let [top, bottom] = &cells[..] else {
            self.pane_card(
                ui,
                (cells[0].pane, cells[0].height),
                right,
                (true, end, true),
            );
            return None;
        };
        let (theme, gap) = (ui.theme(), surface::whole(ui, GAP));
        let both = top.height + bottom.height;
        let least = super::grid::LEAST.1.min(both * 0.5);
        let mut height = top.height;
        let (_, divider) = ui.with_theme(unseen(theme), |ui| {
            ui.resizable(&mut height)
                .vertical()
                .aria_label(assets::t("split.resize"))
                .divider_width(gap)
                .resize_on_release()
                .min(least)
                .max(both - least)
                .min_rest(0.)
                .first(|ui| {
                    ui.with_theme(theme, |ui| {
                        self.pane_card(ui, (top.pane, top.height), right, (true, end, false));
                    });
                })
                .second_with_response(|ui| {
                    ui.with_theme(theme, |ui| {
                        self.pane_card(ui, (bottom.pane, bottom.height), 8., (false, end, true));
                    });
                })
        });
        if divider.double_clicked() {
            Some(Moved::Even)
        } else if (height - top.height).abs() > 0.01 {
            Some(Moved::Row(at, height))
        } else {
            None
        }
    }

    /// One conversation. `ends` says at which sides it reaches the edge of the window: the top, the
    /// right and the bottom.
    fn pane_card(
        &mut self,
        ui: &mut Ui<'_>,
        (pane, height): (u64, f32),
        right: f32,
        ends: (bool, bool, bool),
    ) {
        let theme = ui.theme();
        let marked = pane == self.split.focused && self.split.marks;
        let line = if marked {
            theme.background.mix(theme.accent, 0.62)
        } else {
            surface::line(ui)
        };
        let edge = surface::Edge {
            line,
            flush: surface::Sides::of(ui, ends.0, ends.1, ends.2),
            marked,
        };
        let inside = height - 2. * surface::hairline(ui);
        let room = self.split.room.replace(inside);
        let below = std::mem::replace(&mut self.split.below, !ends.0);
        // The Tab key leads from one conversation to the next as well.
        let mut writes = false;
        let place = surface::card(ui, edge, |ui| {
            writes = self.with_pane(pane, |view| {
                view.pane_part(ui, |view, ui| view.conversation_alone(ui, right));
                view.product.composer.focused && !view.keys_wanted()
            });
        });
        self.split.room = room;
        self.split.below = below;
        self.split.places.retain(|(id, _)| *id != pane);
        self.split.places.push((pane, place));
        if (writes || self.pressed(ui, place)) && self.split.focused != pane {
            self.split.focus(pane);
            ui.request_repaint();
        }
    }

    /// The keys that only a split window has.
    pub(crate) fn split_shortcuts(&mut self, ui: &mut Ui<'_>) {
        if !self.cards() || ui.has_overlay() {
            return;
        }
        #[cfg(windows)]
        let browser = self.with_panel(|view| view.browser_open());
        #[cfg(not(windows))]
        let browser = false;
        // With a page beside the conversations the key closes its tab.
        if !browser && ui.shortcut_pressed(Shortcut::command('w')) {
            self.close_pane(self.split.focused);
            self.product.composer.request_focus = true;
            ui.request_repaint();
            return;
        }
        for (at, key) in ('1'..='4').enumerate() {
            if ui.shortcut_pressed(Shortcut::command(key)) {
                let pane = self.split.grid.panes().nth(at);
                if let Some(pane) = pane {
                    self.focus_pane(pane);
                    self.product.composer.request_focus = true;
                    ui.request_repaint();
                }
            }
        }
    }

    /// Closes the split around the conversation in the view.
    pub(crate) fn close_split_button(&mut self, ui: &mut Ui<'_>) {
        if !self.split.many() {
            return;
        }
        let label = assets::t("split.close");
        if crate::header_button_of(ui, "x", label, self.told_apart()) {
            self.choose(Choice::Close);
        }
    }

    /// The terminal below the conversations, as a card like them.
    #[cfg(windows)]
    pub(crate) fn terminal_card(&mut self, ui: &mut Ui<'_>) {
        let edge = surface::Edge {
            line: surface::line(ui),
            flush: surface::Sides::of(ui, false, true, true),
            marked: false,
        };
        surface::card(ui, edge, |ui| self.ssh_ui(ui));
    }
}

/// An edge between two panes that the user moved.
enum Moved {
    Column(usize, f32),
    Row(usize, f32),
    Even,
}
