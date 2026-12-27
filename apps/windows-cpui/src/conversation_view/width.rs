//! Shared geometry for the conversation and the composer. A custom width
//! belongs to the window's preferences, never to an individual conversation.
use crate::{Conversation, assets};
use cpui::{CursorIcon, Key, Rect, Sizing, Ui, accesskit::Role};
use serde_json::json;

const MIN: f32 = 480.;
// The main rows include 44 px of horizontal padding. Leave another
// 20 px on either side for the scroll rail and selection gestures.
const GUTTER: f32 = 42.;
const HANDLE: f32 = 14.;
const STEP: f32 = 48.;

impl Conversation {
    pub(crate) fn column_target(&self) -> f32 {
        let prefs = &self.product.prefs;
        if let Some(px) = prefs["chatColumnWidth"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= f64::from(MIN))
        {
            return px.round() as f32;
        }
        // The base measure is one pixel larger than the thread prose.
        let units = match prefs["chatWidth"].as_str() {
            Some("wide" | "full") => 72.,
            _ => 48.,
        };
        ((assets::chat_size(prefs) + 1.) * units + 8.).round()
    }

    pub(crate) fn column_margin(&self, width: f32) -> f32 {
        // Leave smaller split panes enough room for the composer controls.
        let side = ((width - MIN) * 0.5).clamp(16., GUTTER);
        ((width - self.column_target()) * 0.5).max(side)
    }

    pub(super) fn column_grips(&mut self, ui: &mut Ui<'_>, width: f32) {
        let available = width - 2. * GUTTER;
        if available <= MIN {
            return;
        }
        let side = self.column_margin(width);
        let shown = width - 2. * side;
        let label = assets::t("settings.chatWidth");
        for right in [false, true] {
            let sign = if right { 1. } else { -1. };
            let center = width * 0.5 + sign * (shown * 0.5 + 16.);
            let grip = ui.key(("chat-edge", right), |ui| {
                // The right-side reading rail owns the timeline edge when
                // maximized. Keep the width handle beside the input there.
                let area = ui
                    .column()
                    .absolute()
                    .left(center - HANDLE * 0.5)
                    .w(HANDLE)
                    .bottom(12);
                let area = if right && side < 56. {
                    area.h(100)
                } else {
                    area.top(56)
                };
                area.children(|ui| {
                    ui.canvas(HANDLE, Sizing::FILL)
                        .keys(&[Key::Left, Key::Right, Key::Home])
                        .aria_role(Role::Slider)
                        .aria_label(label)
                        .aria_range(shown as f64, MIN as f64, available as f64)
                        .paint(|p| {
                            let hit = p.response();
                            if hit.hovered() || hit.pressed() || hit.focus_ring() > 0. {
                                let (w, h) = p.size();
                                let height = h.min(40.);
                                let ink = p.theme().muted_foreground.alpha(if hit.pressed() {
                                    0.9
                                } else {
                                    0.5
                                });
                                p.rounded(
                                    Rect::new((w - 3.) * 0.5, (h - height) * 0.5, 3., height),
                                    1.5,
                                    ink,
                                );
                            }
                        })
                })
            });
            if grip.hovered() || grip.pressed() {
                ui.set_cursor(CursorIcon::ResizeHorizontal);
            }
            let key = ("resize-chat", right);
            let cursor = ui.pointer().map(|pos| pos.0);
            let pressed = grip.pressed() && ui.input().pressed;
            let resize = |wanted: f32| {
                let wanted = wanted.clamp(MIN, available).round();
                ((wanted - shown).abs() > 0.5).then(|| json!(wanted))
            };
            let drag = ui.local_mut(
                key,
                || None::<(f32, f32, Option<f64>)>,
                |start| {
                    if pressed {
                        let saved = self.product.prefs["chatColumnWidth"].as_f64();
                        *start = cursor.map(|x| (x, shown, saved));
                    }
                    let next = start.zip(cursor).and_then(|((x, initial, saved), now)| {
                        if (now - x).abs() < 1. {
                            // The original width can be automatic or wider than this pane.
                            let current = self.product.prefs["chatColumnWidth"].as_f64();
                            (current != saved).then(|| json!(saved))
                        } else {
                            resize(initial + 2. * sign * (now - x))
                        }
                    });
                    if !grip.pressed() {
                        *start = None;
                    }
                    next
                },
            );
            if grip.double_clicked() || ui.key_pressed_on(&grip, Key::Home) {
                self.pane_pref("chatColumnWidth", serde_json::Value::Null);
                ui.request_repaint();
                continue;
            }
            let step = if ui.input().shift { STEP * 4. } else { STEP };
            let next = if ui.key_pressed_on(&grip, Key::Right) {
                resize(shown + sign * step)
            } else if ui.key_pressed_on(&grip, Key::Left) {
                resize(shown - sign * step)
            } else if !ui.input().cancel && (grip.pressed() || grip.released()) {
                drag
            } else {
                None
            };
            if let Some(wanted) = next {
                self.pane_pref("chatColumnWidth", wanted);
                ui.request_repaint();
            }
        }
    }
}
