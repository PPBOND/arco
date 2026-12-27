//! Where the reader of a conversation is, and what keeps that in place.
//!
//! A list with keys stays on the row at the top of the view by itself, whatever comes in above or
//! below it. So that row has to be one that is read. The loading line and the name of a model have
//! no rows of their own: they stand above the first message that they belong to, in its lead. That
//! leaves two things to do here. A lead that goes keeps its room until its row has left the view,
//! and a row that is gone, as one that was folded into a group, is found again by what it showed.
use crate::work_projection::{Projection, Visible};
use cpui::{Rect, Response, Ui};
use serde::{Deserialize, Serialize};

/// What a row shows. It stays the same when more is loaded above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Spot {
    /// A part of an item of the open session. The line of a group has the part `usize::MAX`.
    Item(u64, usize),
    /// A message of an earlier session: its segment, its number there from the end, and the part of
    /// it. A place that was kept before messages had parts is at the first one.
    Past(i64, usize, #[serde(default)] usize),
}

impl Spot {
    pub(crate) fn key(self) -> (u8, u64, usize, usize) {
        match self {
            Self::Item(ordinal, usize::MAX) => (1, ordinal, 0, 0),
            Self::Item(ordinal, part) => (2, ordinal, 0, part),
            Self::Past(segment, number, part) => (5, segment as u64, number, part),
        }
    }

    pub(crate) fn ordinal(self) -> Option<u64> {
        match self {
            Self::Item(ordinal, _) => Some(ordinal),
            Self::Past(..) => None,
        }
    }
}

/// The row at the top of the view.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub(crate) spot: Spot,
    /// How far its message is scrolled out of view. Negative while something above it shows.
    pub(crate) above: f32,
}

impl Place {
    pub(crate) fn item(ordinal: u64, part: usize, above: f32) -> Self {
        let spot = Spot::Item(ordinal, part);
        Self { spot, above }
    }

    pub(crate) fn ordinal(self) -> Option<u64> {
        self.spot.ordinal()
    }

    /// Whether it is in an earlier session of the conversation.
    pub(crate) fn is_past(&self) -> bool {
        matches!(self.spot, Spot::Past(..))
    }

    /// Only a different top row can mean that the list lost the old key.
    fn replacement(
        self,
        top: Spot,
        find: impl FnOnce(Spot) -> Option<(usize, Spot, f32)>,
    ) -> Option<(usize, Self, f32)> {
        if self.spot == top {
            return None;
        }
        let (row, spot, lead) = find(self.spot)?;
        if spot == self.spot {
            return None;
        }
        Some((row, self.remap(spot), lead))
    }

    pub(crate) fn remap(self, spot: Spot) -> Self {
        // An offset into a tall step can scroll its entire folded header out of view.
        let above = match (self.spot, spot) {
            (Spot::Item(_, part), Spot::Item(_, usize::MAX)) if part != usize::MAX => {
                self.above.min(0.)
            }
            _ => self.above,
        };
        Self { spot, above }
    }
}

/// The row of a list that shows an item from `trim` on, or what is closest to it, and what that is.
pub(crate) fn row_of(projection: &Projection, trim: usize, spot: Spot) -> Option<(usize, Spot)> {
    let Spot::Item(ordinal, part) = spot else {
        return None;
    };
    let last = projection.len().checked_sub(1)?;
    let first = trim.min(last);
    let row = |part| {
        let at = projection.position(ordinal, part).clamp(first, last);
        Some((at - first, projection.at(at)?))
    };
    let (mut at, mut visible) = row(part)?;
    // A group that fell apart begins with its first step.
    if part == usize::MAX && !matches!(visible, Visible::Group { .. }) {
        (at, visible) = row(0)?;
    }
    let (ordinal, part) = visible.anchor();
    Some((at, Spot::Item(ordinal, part)))
}

/// The room above the message of a row that has a lead, or had one while it stayed in view. The
/// message begins with some space too, which depends on the row before it. More above it changes
/// that, so what stays the same is the two together, `whole`.
struct Room {
    spot: Spot,
    row: usize,
    /// As the list stands: above the message, and with its own space.
    stood: (f32, f32),
    /// As this pass draws it.
    space: f32,
    whole: f32,
    /// How much the next pass draws at least.
    keep: f32,
    /// Its top edge, once that is known.
    y: Option<f32>,
    drawn: bool,
}

/// What stands above the messages in view.
#[derive(Default)]
pub(crate) struct Leads {
    rooms: Vec<Room>,
    top: Option<Spot>,
    /// The row that the list was just sent to, which it draws in the next pass.
    sought: Option<Room>,
}

impl Leads {
    /// Takes them up to draw the list. `now` names the row that shows a spot by now: a group of
    /// steps begins earlier once more of it is loaded.
    pub(crate) fn begin(ui: &mut Ui<'_>, now: impl Fn(Spot) -> Option<Spot>) -> Self {
        let mut leads = ui.local_mut("leads", Self::default, std::mem::take);
        leads.rooms.retain_mut(|room| {
            (room.stood, room.drawn) = ((room.space, room.whole), false);
            now(room.spot).map(|spot| room.spot = spot).is_some()
        });
        leads
    }

    /// Whether a row had a lead just now.
    pub(crate) fn holds(&self, spot: Spot) -> bool {
        self.rooms.iter().any(|room| room.spot == spot)
    }

    /// Draws row `row` of the list, with a lead of the height `lead` above its message, whose own
    /// space at the top is `own`.
    pub(crate) fn row<R>(
        &mut self,
        ui: &mut Ui<'_>,
        row: usize,
        (spot, lead, own): (Spot, f32, f32),
        above: impl FnOnce(&mut Ui<'_>),
        draw: impl FnOnce(&mut Ui<'_>) -> R,
    ) -> R {
        let known = self.rooms.iter().position(|room| room.spot == spot);
        let space = lead.max(known.map_or(0., |at| match &self.rooms[at] {
            // Nothing was known of its own space yet.
            room if room.whole == 0. => room.keep,
            room => room.keep - own,
        }));
        let column = ui.column().w(cpui::Sizing::Percent(1.)).gap(0);
        column.children(|ui| {
            if space > 0. {
                let part = ui.column().w_fill().h(space).justify_end().gap(0);
                let ((), part) = part.children_with_response(|ui| {
                    if lead > 0. {
                        above(ui);
                    }
                });
                let rect: Rect = part.rect();
                let y = (rect.h > 0.).then_some(rect.y);
                // Only a surviving key needs growth compensation. A lost key is restored in hold.
                let whole = space + own;
                let without = self.top == Some(spot) && known.is_none();
                let stood = if without { (0., own) } else { (space, whole) };
                let known_stood = known.map(|at| self.rooms[at].stood);
                let room = Room {
                    spot,
                    row,
                    stood: known_stood.filter(|stood| stood.1 > 0.).unwrap_or(stood),
                    space,
                    whole,
                    keep: 0.,
                    y,
                    drawn: true,
                };
                match known {
                    Some(at) => self.rooms[at] = room,
                    None => self.rooms.push(room),
                }
            }
            // The message keeps its identity when the lead comes or goes.
            ui.key("message", draw)
        })
    }

    /// The place of the row at the top of the view, which is `offset` out of it.
    pub(crate) fn place(&mut self, spot: Spot, offset: f32) -> Place {
        self.top = Some(spot);
        let mut rooms = self.rooms.iter();
        let room = rooms.find(|room| room.spot == spot);
        let above = offset - room.map_or(0., |room| room.stood.0);
        Place { spot, above }
    }

    /// Shows a place at `row` of the list, whose lead is `lead` high.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        list: &Response,
        row: usize,
        place: Place,
        lead: f32,
    ) {
        let mut rooms = self.rooms.iter();
        let keep = rooms.find(|room| room.spot == place.spot && room.drawn);
        let keep = keep.map_or(0., |room| room.space);
        // The reader had this much above the message.
        let height = lead.max(keep).max(-place.above);
        self.top = Some(place.spot);
        self.sought = (height > 0.).then_some(Room {
            spot: place.spot,
            row,
            stood: (height, 0.),
            space: height,
            whole: 0.,
            keep: height,
            y: None,
            drawn: true,
        });
        ui.set_top_row(list, row, place.above + height);
    }

    /// Keeps the reader in place, who is at `place` by what [`Ui::top_row`] says, and says where
    /// that is. The list holds a row by itself, also while they scroll. It cannot find one that
    /// is gone since they were at `last`. `find` gives the row that shows a spot by now, what else
    /// that is, and the height of its lead.
    pub(crate) fn hold(
        &mut self,
        ui: &mut Ui<'_>,
        list: &Response,
        (at, place): ((usize, f32), Place),
        last: Option<Place>,
        find: impl Fn(Spot) -> Option<(usize, Spot, f32)>,
    ) -> Place {
        let gone = last.and_then(|last| last.replacement(place.spot, find));
        if let Some((row, place, lead)) = gone {
            self.show(ui, list, row, place, lead);
            return place;
        }
        // A lead that comes to this row grows out of the view.
        let mut rooms = self.rooms.iter();
        let room = rooms.find(|room| room.drawn && room.spot == place.spot);
        if let Some(grown) = room.map(|room| room.whole - room.stood.1)
            && grown.abs() > 0.01
        {
            ui.set_top_row(list, at.0, (at.1 + grown).max(0.));
        }
        place
    }

    /// Puts them away until the next pass.
    pub(crate) fn end(mut self, ui: &mut Ui<'_>, list: &Response) {
        let (top, view) = (ui.top_row(list).0, list.rect());
        let at_end = ui.is_scrolled_to_end(list);
        self.rooms.retain_mut(|room| {
            // What is out of view can go without moving anything. At its end the list holds that.
            let below = room.y.is_some_and(|y| y >= view.y + view.h);
            let seen = room.row >= top && !below && !at_end;
            room.keep = if seen { room.whole } else { 0. };
            room.drawn
        });
        if let Some(sought) = self.sought.take() {
            self.rooms.retain(|room| room.spot != sought.spot);
            self.rooms.push(sought);
        }
        ui.local_mut("leads", Self::default, |kept| *kept = self);
    }
}

#[test]
fn folding_a_tall_step_keeps_the_group_header_in_view() {
    use crate::work_projection::Metadata;
    use arco_proto::{Item, ItemKind};

    let mut projection = Projection::default();
    for ordinal in 1..=3 {
        let item = Item {
            ordinal,
            id: ordinal.to_string(),
            ts: None,
            turn_id: None,
            kind: ItemKind::Reasoning {
                text: "Checking".into(),
                streaming: false,
            },
        };
        projection.set(ordinal, Metadata::new(&item), 1);
    }
    let header = Spot::Item(1, usize::MAX);
    let find = |spot| row_of(&projection, 0, spot).map(|(row, spot)| (row, spot, 32.));
    for (old, above) in [
        (Place::item(2, 0, 240.), 0.),
        (Place::item(2, 0, -12.), -12.),
        (Place::item(2, usize::MAX, 8.), 8.),
    ] {
        let expected = Place::item(1, usize::MAX, above);
        assert_eq!(old.replacement(header, find), Some((0, expected, 32.)));
        assert_eq!(old.remap(header), expected);
        assert_eq!(old.remap(old.spot), old);
    }
}

#[test]
fn a_surviving_top_row_needs_no_lookup_or_scroll_correction() {
    let last = Place::item(3, 0, 12.);
    assert_eq!(last.replacement(last.spot, |_| unreachable!()), None);
    let scrolled = Spot::Item(4, 0);
    assert_eq!(last.replacement(scrolled, |spot| Some((2, spot, 0.))), None);
}
