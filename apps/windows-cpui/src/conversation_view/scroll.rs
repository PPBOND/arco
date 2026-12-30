use super::*;
use crate::reading::{Leads, Place, Spot, row_of};

/// What the rows ask to load.
#[derive(Default)]
pub(super) struct Asked {
    /// The reader asks for more of the earlier sessions, or of the open one.
    pub(super) past: bool,
    pub(super) older: bool,
    /// A press on the load or retry line precedes its click by a frame.
    pub(super) pressing: bool,
    /// The start of what is loaded of the open session shows.
    pub(super) gap: bool,
}

impl Conversation {
    /// The row that shows a spot by now, and what else that is.
    pub(super) fn row_of(&self, viewport: &Viewport, spot: Spot) -> Option<(usize, Spot)> {
        let earlier = viewport.past;
        match spot {
            Spot::Past(segment, number, part) => {
                let past = &self.product.continuity.past;
                let (line, spot) = past.find((segment, number), part)?;
                Some((earlier.checked_sub(line + 1)?, spot))
            }
            Spot::Item(ordinal, _) => {
                let projection = &self.timeline.projection;
                let known = projection.contains(ordinal);
                // Nothing closer than its neighbours will come.
                let known = known || !viewport.native_more && !self.opening;
                let (row, spot) = known.then(|| row_of(projection, viewport.trim, spot))??;
                Some((earlier + row, spot))
            }
        }
    }

    fn place(&self, viewport: &Viewport, leads: &mut Leads, at: (usize, f32)) -> Option<Place> {
        let spot = match viewport.past.checked_sub(at.0 + 1) {
            Some(index) => self.product.continuity.past.spot(index)?,
            None => {
                let at = at.0 - viewport.past + viewport.trim;
                let (ordinal, part) = self.timeline.projection.at(at)?.anchor();
                Spot::Item(ordinal, part)
            }
        };
        Some(leads.place(spot, at.1))
    }

    pub(super) fn update_scroll(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        viewport: &Viewport,
        mut leads: Leads,
        asked: Asked,
    ) {
        let native_more = viewport.native_more;
        let at = ui.top_row(list);
        let place = self.place(viewport, &mut leads, at);
        let input = history_load::ScrollInput::for_list(ui, list, at.0 <= 1);
        let mapped = self.timeline.code_restore.take();
        if self.restore.is_none() {
            self.restore = mapped;
        }
        let wheeling = input.wheel != 0.;
        if wheeling {
            self.cancel_find_reveal();
        }
        // Who scrolls reads there, and is not taken to where they were before.
        if wheeling
            || ui.input().pressed && list.hovered() && !asked.pressing && self.find_reveal.is_none()
        {
            self.restore = None;
        }
        let ordinal = place.and_then(Place::ordinal);
        let jump = self.jump_controls(ui, list, ordinal, viewport.inset, wheeling)
            || self.follow_sent == Some(self.generation);
        self.follow_sent = None;
        let upward = self
            .upward
            .observe(ui, list, self.view, at.0, &input, "main");
        if self.restore.is_some() || self.product.finder.open || jump || wheeling {
            self.upward.stop_filling();
        }
        if wheeling || jump {
            self.timeline.rail.follow_reading();
        }
        self.keep_place(ui, list, viewport, &mut leads, jump, (at, place));
        leads.end(ui, list);
        if jump || !self.product.connected {
            return;
        }
        let near = upward || input.at_top;
        // The two do not touch while something in between is not loaded.
        let apart = native_more && viewport.past > 0;
        let mut older = native_more
            && !viewport.busy
            && self.history.failed.is_none()
            && if apart {
                asked.gap
            } else {
                near || (self.snapshot_ready
                    && self.restore.is_none()
                    && self
                        .upward
                        .fill_short_page(self.history_before, || ui.request_repaint()))
            };
        let mut past = near && (apart || !native_more) && self.product.continuity.past.can_load();
        if let Some(sought) = self.restore {
            let earlier = &self.product.continuity.past;
            // After a failure the reader tries again.
            older |= !sought.is_past() && self.history.failed.is_none();
            past |= sought.is_past() && earlier.can_load();
            if sought.is_past() && earlier.whole() {
                self.restore = None;
            }
        }
        if past || asked.past {
            self.more_past();
        }
        if older || asked.older {
            self.earlier()
        }
    }

    fn jump_controls(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        reading: Option<u64>,
        inset: f32,
        wheeling: bool,
    ) -> bool {
        let at_end = ui.is_scrolled_to_end(list);
        let revision = self.timeline.live_revision;
        if at_end || self.seen_latest.0 != self.view {
            self.seen_latest = (self.view, revision);
        }
        let unseen = revision > self.seen_latest.1;
        // The original hides the rail while find is open.
        let rail_jump = if self.product.finder.open {
            None
        } else {
            self.timeline.rail.show(ui, reading, wheeling)
        };
        let jump = !at_end && jump_latest_button(ui, inset + super::ROW_PAD, unseen);
        if let Some(ordinal) = rail_jump {
            self.cancel_find_reveal();
            self.restore = Some(Place::item(ordinal, 0, 0.));
        }
        jump
    }

    /// Takes the reader where they want to be, or keeps them where they are.
    fn keep_place(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        viewport: &Viewport,
        leads: &mut Leads,
        jump: bool,
        (at, place): ((usize, f32), Option<Place>),
    ) {
        if jump {
            self.timeline.reading = None;
            self.cancel_find_reveal();
            self.restore = None;
            self.bookmarks.remove(&self.selected);
            ui.scroll_to_end(list);
            return;
        }
        let scale = ui.theme().text_scale;
        let find = |spot| {
            let (row, spot) = self.row_of(viewport, spot)?;
            let (lead, _) = viewport.lead(&self.product.continuity.past, row, scale);
            Some((row, spot, lead))
        };
        let place = if let Some(sought) = self.restore {
            let Some((row, spot, lead)) = find(sought.spot) else {
                return;
            };
            let place = sought.remap(spot);
            leads.show(ui, list, row, place, lead);
            self.restore = None;
            self.find_reveal.take_if(|at| Some(*at) == sought.ordinal());
            place
        } else if ui.is_scrolled_to_end(list) {
            self.timeline.reading = None;
            self.bookmarks.remove(&self.selected);
            return;
        } else if let Some(place) = place {
            let last = self.bookmarks.get(&self.selected).copied();
            leads.hold(ui, list, (at, place), last, find)
        } else {
            return;
        };
        self.timeline.reading = Some(place);
        if let Some(kept) = self.bookmarks.get_mut(&self.selected) {
            *kept = place;
        } else {
            self.bookmarks.insert(self.selected.clone(), place);
        }
    }
}
