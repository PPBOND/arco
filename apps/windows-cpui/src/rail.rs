//! The conversation rail on the timeline's right edge, as the original's `TimelineRail`: a tick
//! per user turn and approval request among the loaded items, evenly spaced; hovering previews
//! its label, and a click, a drag or the arrow keys jump there.
//!
//! Markers change only with their items, so the ordered ticks are rebuilt only then; a frame
//! paints at most one tick per pixel row, however long the thread is.

use crate::assets;
use crate::document::{Block, PreparedBlock};
use arco_proto::{Item, ItemKind, MessageSource, RequestBody};
use cpui::{CursorIcon, Key, Sizing, Ui, accesskit::Role};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::rc::Rc;

mod layer;

/// The original's label length.
const LABEL: usize = 110;
/// Where the rail sits in the timeline: 20 pixels from its top and bottom, 12 from its end.
pub(crate) const INSET_Y: f32 = 20.;
pub(crate) const END: f32 = 12.;
pub(crate) const WIDTH: f32 = 20.;
/// The first and last tick are 3% in from the rail's ends.
const MARGIN: f32 = 0.03;
const RAIL_KEYS: &[Key] = &[
    Key::Up,
    Key::Down,
    Key::PageUp,
    Key::PageDown,
    Key::Home,
    Key::End,
];

#[derive(Clone, PartialEq)]
struct Marker {
    approval: bool,
    turn: Option<Rc<str>>,
    label: String,
}

#[derive(Default)]
pub(crate) struct Rail {
    markers: BTreeMap<u64, Marker>,
    /// The ticks in order, a turn's first user message once.
    ticks: VecDeque<(u64, bool)>,
    turns: HashSet<Rc<str>>,
    /// Approvals before each tick, so a pixel row holding many ticks is colored in O(1).
    approvals: VecDeque<i32>,
    dirty: bool,
    /// The tick last jumped to; the latest one otherwise.
    selected: Option<u64>,
    layer: layer::Layer,
}

impl Rail {
    pub(crate) fn retain_from(&mut self, first: u64) {
        *self = Self {
            markers: self.markers.split_off(&first),
            dirty: true,
            ..Self::default()
        };
    }

    pub(crate) fn set(&mut self, item: &Item, parts: &[PreparedBlock]) {
        let marker = match &item.kind {
            // News is no place that the user wrote at.
            ItemKind::UserMessage {
                from: Some(MessageSource::Arco { .. }),
                ..
            } => None,
            ItemKind::UserMessage { .. } => Some(Marker {
                approval: false,
                turn: item.turn_id.as_deref().map(Rc::from),
                // Preparation already separated quoted history from the user's own text.
                label: label(
                    parts
                        .iter()
                        .find_map(|block| match block {
                            Block::User(text) => Some(text.as_str()),
                            Block::Answered(rows) => rows.first().map(|row| row.answer.as_str()),
                            _ => None,
                        })
                        .unwrap_or(""),
                ),
            }),
            ItemKind::Request(request)
                if matches!(request.body, RequestBody::Permission { .. }) =>
            {
                Some(Marker {
                    approval: true,
                    turn: None,
                    label: label(&request.title),
                })
            }
            _ => None,
        };
        match marker {
            Some(marker) => {
                if self.markers.get(&item.ordinal) != Some(&marker) {
                    if !self.dirty && !self.extend_edge(item.ordinal, &marker) {
                        self.dirty = true;
                    }
                    self.markers.insert(item.ordinal, marker);
                }
            }
            None => self.dirty |= self.markers.remove(&item.ordinal).is_some(),
        }
    }

    // Offsets can be negative. Only the difference between two prefix
    // counts matters, so prepending never rewrites existing counts.
    fn extend_edge(&mut self, ordinal: u64, marker: &Marker) -> bool {
        let front = self
            .markers
            .first_key_value()
            .is_some_and(|(&key, _)| ordinal < key);
        if !front
            && self
                .markers
                .last_key_value()
                .is_some_and(|(&key, _)| ordinal <= key)
        {
            return false;
        }
        if let Some(turn) = &marker.turn
            && !self.turns.insert(turn.clone())
        {
            // An older opener can replace a tick in the middle of the list.
            return !front;
        }
        self.layer = layer::Layer::default();
        if self.approvals.is_empty() {
            self.approvals.push_back(0);
        }
        let tick = (ordinal, marker.approval);
        let count = i32::from(marker.approval);
        if front {
            self.ticks.push_front(tick);
            self.approvals.push_front(self.approvals[0] - count);
        } else {
            self.ticks.push_back(tick);
            self.approvals
                .push_back(self.approvals.back().unwrap() + count);
        }
        true
    }

    pub(crate) fn cache_bytes(&self) -> usize {
        let marker = std::mem::size_of::<(u64, Marker)>() + 32;
        self.markers.values().fold(
            self.markers.len() * marker
                + self.ticks.capacity() * std::mem::size_of::<(u64, bool)>()
                + self.approvals.capacity() * 4
                + self.turns.capacity() * (std::mem::size_of::<Rc<str>>() + 16)
                + self.layer.bytes(),
            |bytes, marker| {
                bytes + marker.label.capacity() + marker.turn.as_ref().map_or(0, |s| s.len() + 16)
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn ticks(&mut self) -> &[(u64, bool)] {
        self.refresh();
        self.ticks.make_contiguous()
    }

    fn refresh(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        self.ticks.clear();
        self.layer = layer::Layer::default();
        self.approvals.clear();
        self.turns.clear();
        let mut approvals = 0;
        for (&ordinal, marker) in &self.markers {
            if let Some(turn) = &marker.turn
                && !self.turns.insert(turn.clone())
            {
                continue;
            }
            self.approvals.push_back(approvals);
            approvals += i32::from(marker.approval);
            self.ticks.push_back((ordinal, marker.approval));
        }
        self.approvals.push_back(approvals);
    }

    /// Lets the rail follow the reading position again, once the user scrolls the timeline.
    pub(crate) fn follow_reading(&mut self) {
        self.selected = None;
    }

    /// The index of the current tick: the one the rail last jumped to, else the last one at or
    /// before `reading`, the item at the top of the timeline.
    fn current(&self, reading: Option<u64>) -> Option<usize> {
        self.selected
            .and_then(|ordinal| {
                self.ticks
                    .binary_search_by_key(&ordinal, |tick| tick.0)
                    .ok()
            })
            .or_else(|| {
                reading.map(|reading| {
                    self.ticks
                        .partition_point(|tick| tick.0 <= reading)
                        .saturating_sub(1)
                })
            })
    }

    /// Shows the rail over the timeline's right edge and returns the ordinal to reveal.
    /// `reading` is the item at the top of the timeline: the current tick is the last one at or
    /// before it, unless the rail itself just jumped.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        reading: Option<u64>,
        wheeling: bool,
    ) -> Option<u64> {
        self.refresh();
        let last = self.ticks.len().checked_sub(1).filter(|last| *last > 0)?;
        let selected = self.current(reading).unwrap_or(last);
        let mut preview = None;
        let mut rail_height = 0.;
        let response = self.slider(ui, selected, last, wheeling, &mut rail_height, &mut preview);
        if response.hovered() || response.pressed() {
            ui.set_cursor(CursorIcon::ResizeVertical);
        }
        let mut pick = preview.filter(|_| response.released() && !ui.input().cancel);
        let keyed = [
            (Key::Up, selected.saturating_sub(1)),
            (Key::Down, selected + 1),
            (Key::PageUp, selected.saturating_sub(10)),
            (Key::PageDown, selected + 10),
            (Key::Home, 0),
            (Key::End, last),
        ]
        .into_iter()
        .find(|(key, _)| ui.key_pressed_on(&response, *key));
        if let Some((_, next)) = keyed {
            pick = Some(next.min(last));
        }
        if let Some(index) = preview.filter(|_| pick.is_none()) {
            self.preview_label(ui, index, last, rail_height);
        }
        let (ordinal, _) = self.ticks[pick?];
        self.selected = Some(ordinal);
        Some(ordinal)
    }

    fn slider(
        &mut self,
        ui: &mut Ui<'_>,
        selected: usize,
        last: usize,
        wheel: bool,
        rail_height: &mut f32,
        preview: &mut Option<usize>,
    ) -> cpui::Response {
        let mut layer = std::mem::take(&mut self.layer);
        let palette = layer::Palette::new(ui);
        let scale = ui.scale_factor();
        let now = ui.elapsed();
        let pointer = ui.pointer();
        let result = ui
            .column()
            .absolute()
            .top(INSET_Y)
            .bottom(INSET_Y)
            .right(END)
            .w(WIDTH)
            .children(|ui| {
                let cached = layer.place(ui, scale, palette);
                ui.canvas(WIDTH, Sizing::FILL)
                    .keys(RAIL_KEYS)
                    .rounded(6)
                    .aria_role(Role::Slider)
                    .aria_label(assets::t("thread.rail"))
                    .aria_range((selected + 1) as f64, 1., (last + 1) as f64)
                    .paint(|p| {
                        let response = p.response();
                        let rect = response.rect();
                        let (_, h) = p.size();
                        *rail_height = h;
                        if (response.hovered() || response.pressed() || response.released())
                            && let Some((_, y)) = pointer
                        {
                            *preview = Some(index_at(y - rect.y, h, last));
                        }
                        let active = preview.is_some() || response.focus_ring() > 0.;
                        let key = layer::Key::new(rect, scale, palette);
                        if cached && layer.matches(key) && !active {
                            return;
                        }
                        if cached {
                            p.rect(cpui::Rect::new(0., 0., WIDTH, h), palette.background);
                        }
                        self.draw_ticks(p, last, selected, *preview, active, palette);
                        if wheel && !active {
                            layer.prepare(key, self, now);
                        }
                    })
            });
        self.layer = layer;
        result
    }
    fn draw_ticks(
        &self,
        p: &mut cpui::Painter<'_>,
        last: usize,
        selected: usize,
        preview: Option<usize>,
        active: bool,
        palette: layer::Palette,
    ) {
        let (w, h) = p.size();
        let theme = *p.theme();
        if active {
            p.rounded(cpui::Rect::new(0., 0., w, h), 6., theme.muted.alpha(0.8));
        }
        // The original's 8-pixel drawing, centered: a track at its right and
        // ticks reaching left from it, approvals further.
        let x = |u: f32| (w - 8.) * 0.5 + u * 0.8;
        let (top, span) = (MARGIN * h, (1. - 2. * MARGIN) * h);
        p.line((x(9.), top), (x(9.), top + span), 1., theme.border);
        self.each_tick(h, |y, approval| {
            let (start, color) = palette.tick(approval);
            p.line((x(start), y), (x(9.), y), 1., color);
        });
        if active {
            let y = top + span / last as f32 * preview.unwrap_or(selected) as f32;
            p.line((x(0.), y), (x(10.), y), 2., theme.ring);
        }
    }

    fn each_tick(&self, h: f32, mut tick: impl FnMut(f32, bool)) {
        let ticks = &self.ticks;
        let approvals = &self.approvals;
        let last = ticks.len() - 1;
        let (top, span) = (MARGIN * h, (1. - 2. * MARGIN) * h);
        let step = span / last as f32;
        if step >= 1. {
            for (index, (_, approval)) in ticks.iter().enumerate() {
                tick(top + step * index as f32, *approval);
            }
        } else {
            // Many ticks share a pixel row: draw each row once, as an approval
            // when it holds one.
            for row in 0..=span.floor() as usize {
                let first = (row as f32 / step).ceil() as usize;
                let end = (((row + 1) as f32 / step).ceil() as usize).min(last + 1);
                if first < end {
                    tick(top + row as f32, approvals[end] > approvals[first]);
                }
            }
        }
    }

    /// The label beside the tick under the pointer, as the original's popover.
    fn preview_label(&self, ui: &mut Ui<'_>, index: usize, last: usize, height: f32) {
        let (ordinal, approval) = self.ticks[index];
        let text = self
            .markers
            .get(&ordinal)
            .map(|marker| marker.label.as_str())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| {
                assets::t(if approval {
                    "thread.railApproval"
                } else {
                    "thread.railTurn"
                })
            });
        let theme = ui.theme();
        let y = INSET_Y + height * (MARGIN + (1. - 2. * MARGIN) * index as f32 / last as f32);
        ui.row()
            .absolute()
            .top(y - 12.)
            .right(END + WIDTH + 4.)
            .max_w(224)
            .h(24)
            .px(8)
            .items_center()
            .rounded_md()
            .bg(theme.tooltip)
            .border(1, theme.tooltip_border)
            .shadow_sm()
            .children(|ui| {
                ui.text(text)
                    .text_size(12.)
                    .text_color(theme.tooltip_foreground)
                    .truncate();
            });
    }
}

/// The tick under a pointer `y` pixels from the rail's top.
fn index_at(y: f32, height: f32, last: usize) -> usize {
    let ratio = (y / height.max(1.) - MARGIN) / (1. - 2. * MARGIN);
    (ratio * last as f32).round().clamp(0., last as f32) as usize
}

/// The first text with whitespace runs as single spaces, cut to the original's 110 characters
/// without reading the rest of a long paste.
fn label(text: &str) -> String {
    let mut line = String::new();
    let mut count = 0;
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = count > 0;
            continue;
        }
        if space {
            line.push(' ');
            count += 1;
            space = false;
        }
        if count < LABEL {
            line.push(c);
            count += 1;
        }
        if count == LABEL {
            break;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::Timeline;
    use arco_proto::ContentBlock;

    fn user(ordinal: u64, turn: &str, text: &str) -> Item {
        Item {
            id: format!("user-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: Some(turn.into()),
            kind: ItemKind::user(vec![ContentBlock::Text { text: text.into() }]),
        }
    }

    #[test]
    fn rail_previews_the_new_prompt_after_a_model_switch() {
        let mut timeline = Timeline::default();
        let header = arco_proto::conversation::HANDOFF_HEADER;
        let quoted = format!("{header}[\"codex\",\"user\",\"old\"]\n\n");
        timeline.set(user(1, "a", &format!("{quoted}new prompt")));
        let mut item = user(2, "b", &quoted);
        let ItemKind::UserMessage { content, .. } = &mut item.kind else {
            unreachable!()
        };
        content.push(ContentBlock::Text {
            text: "next".into(),
        });
        let prepared = crate::timeline::prepare_history(&item);
        timeline.set_history(item, prepared);
        timeline.set(user(3, "c", &format!("{header}invalid\n\nkeep")));
        assert_eq!(timeline.rail.markers[&1].label, "new prompt");
        assert_eq!(timeline.rail.markers[&2].label, "next");
        assert!(timeline.rail.markers[&3].label.starts_with("Arco handoff"));
    }

    #[test]
    fn the_current_tick_follows_the_reading_position_until_the_rail_jumps() {
        let mut timeline = Timeline::default();
        for (ordinal, turn) in [(10, "a"), (20, "b"), (30, "c")] {
            timeline.set(user(ordinal, turn, turn));
        }
        let mut rail = timeline.rail;
        rail.refresh();
        assert_eq!(rail.current(Some(25)), Some(1));
        assert_eq!(rail.current(Some(5)), Some(0));
        assert_eq!(rail.current(None), None);
        rail.selected = Some(30);
        assert_eq!(rail.current(Some(12)), Some(2));
        rail.follow_reading();
        assert_eq!(rail.current(Some(12)), Some(0));
    }

    #[test]
    fn markers_keep_one_tick_per_turn_and_approvals_in_order_across_older_pages() {
        let mut timeline = Timeline::default();
        timeline.set(user(10, "b", "Second turn"));
        timeline.set(user(11, "b", "Steering in the same turn"));
        timeline.set(Item {
            id: "approval".into(),
            ordinal: 12,
            ts: None,
            turn_id: Some("b".into()),
            kind: ItemKind::Request(arco_proto::InteractionRequest {
                request_id: "r".into(),
                call_id: None,
                title: "Run   cargo\ntest".into(),
                detail: None,
                body: RequestBody::Permission {
                    options: Vec::new(),
                },
                resolution: None,
            }),
        });
        assert_eq!(timeline.rail.ticks(), &[(10, false), (12, true)]);
        // An older page arrives after the newer items.
        timeline.set(user(2, "a", "  First \n turn  "));
        let rail = &mut timeline.rail;
        assert_eq!(rail.ticks(), &[(2, false), (10, false), (12, true)]);
        assert_eq!(rail.markers[&2].label, "First turn");
        assert_eq!(rail.markers[&12].label, "Run cargo test");
        assert_eq!(rail.approvals, vec![0, 0, 0, 1]);
        // An item replaced by another kind drops its marker.
        timeline.set(Item {
            kind: ItemKind::AgentMessage {
                text: String::new(),
                streaming: false,
            },
            ..user(10, "b", "")
        });
        assert_eq!(
            timeline.rail.ticks(),
            &[(2, false), (11, false), (12, true)]
        );
    }

    #[test]
    fn labels_stop_at_the_original_length_and_pointer_positions_clamp_to_ticks() {
        let long = "word ".repeat(10_000);
        assert_eq!(label(&long).chars().count(), LABEL);
        assert_eq!(label(&"界".repeat(10_000)), "界".repeat(LABEL));
        assert_eq!(label(" \t初稿\n\u{3000}v2  "), "初稿 v2");
        assert_eq!(index_at(0., 100., 4), 0);
        assert_eq!(index_at(50., 100., 4), 2);
        assert_eq!(index_at(100., 100., 4), 4);
        assert_eq!(index_at(-30., 100., 4), 0);
    }
}
