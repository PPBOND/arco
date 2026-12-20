use super::*;

impl Conversation {
    pub(super) fn update_scroll(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        viewport: &Viewport,
        mut previous: bool,
    ) {
        let Viewport {
            more,
            trim,
            native_more,
            history_busy,
            inset,
            ..
        } = *viewport;
        let generation = self.generation;
        let (top, offset) = ui.top_row(list);
        let input = history_load::ScrollInput::for_list(ui, list, top <= more + 1);
        if input.wheel != 0. {
            self.cancel_find_reveal();
        }
        let position = top.checked_sub(more).map(|at| at + trim);
        let reading = position.and_then(|at| self.timeline.projection.at(at));
        let anchor = reading.map(|row| row.anchor());
        let jump = self.jump_controls(
            ui,
            list,
            anchor.map(|(ordinal, _)| ordinal),
            inset,
            input.wheel != 0.,
        ) || self.follow_sent == Some(generation);
        self.follow_sent = None;
        let past = &self.product.continuity.past;
        let mut older = false;
        let upward = self
            .upward
            .observe(ui, list, generation, top, &input, "main");
        if self.restore.is_some() || self.product.finder.open || jump || input.wheel != 0. {
            self.upward.stop_filling();
        }
        older |= native_more
            && !history_busy
            && self.product.connected
            && (upward
                || input.at_top
                || (!jump
                    && self.snapshot_ready
                    && self.restore.is_none()
                    && self
                        .upward
                        .fill_short_page(self.history_before, || ui.request_repaint())));
        previous |= !native_more
            && past.next.is_some()
            && !past.failed
            && !past.pending
            && top == 0
            && input.reading_up;
        if input.wheel != 0. || ui.input().pressed {
            self.pinned = None;
        }
        if input.wheel != 0. || jump {
            self.timeline.rail.follow_reading();
        }
        older |= self.restore_scroll(ui, list, viewport, jump, anchor, offset);
        // Read the viewport against the rows just painted. Only then collapse
        // duplicate previews, preserving the reader's first visible message.
        if self
            .timeline
            .projection
            .reconcile_images(&mut self.inline_images.observed)
        {
            if !jump
                && !ui.is_scrolled_to_end(list)
                && self.restore.is_none()
                && self.pinned.is_none()
                && let Some((ordinal, part)) = anchor
            {
                self.restore = Some((ordinal, part, offset));
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if jump {
            return;
        }
        if previous {
            self.request_past();
        } else if older {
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
        let generation = self.generation;
        let at_end = ui.is_scrolled_to_end(list);
        let revision = self.timeline.live_revision;
        if at_end || self.seen_latest.0 != generation {
            self.seen_latest = (generation, revision);
        }
        let unseen = revision > self.seen_latest.1;
        // The original hides the rail while find is open.
        let rail_jump = if self.product.finder.open {
            None
        } else {
            self.timeline.rail.show(ui, reading, wheeling)
        };
        let jump = !at_end && jump_latest_button(ui, inset + 24., unseen);
        if let Some(ordinal) = rail_jump {
            self.find_reveal = None;
            self.pinned = None;
            self.restore = Some((ordinal, 0, 0.));
        }
        jump
    }

    fn restore_scroll(
        &mut self,
        ui: &mut Ui<'_>,
        list: &cpui::Response,
        viewport: &Viewport,
        jump: bool,
        anchor: Option<(u64, usize)>,
        offset: f32,
    ) -> bool {
        let Viewport { more, trim, .. } = *viewport;
        let projection = &self.timeline.projection;
        if jump {
            self.cancel_find_reveal();
            self.pinned = None;
            self.restore = None;
            self.bookmarks.remove(&self.selected);
            ui.scroll_to_end(list);
        } else if let Some(((ordinal, part, y), frames)) = self.pinned {
            let row = projection.position(ordinal, part);
            if projection.contains(ordinal) {
                ui.set_top_row(list, row.saturating_sub(trim) + more, y);
            }
            self.pinned = (frames > 1).then_some(((ordinal, part, y), frames.saturating_sub(1)));
        } else if let Some((ordinal, part, y)) = self.restore {
            let at = projection.position(ordinal, part);
            if projection.contains(ordinal) || (!self.has_more && !self.opening) {
                ui.set_top_row(list, at.saturating_sub(trim) + more, y);
                self.restore = None;
                if self.find_reveal == Some(ordinal) {
                    self.find_reveal = None;
                }
            } else {
                return true;
            }
        } else if ui.is_scrolled_to_end(list) {
            self.bookmarks.remove(&self.selected);
        } else if let Some((ordinal, part)) = anchor {
            let bookmark = (ordinal, part, offset);
            if let Some(current) = self.bookmarks.get_mut(&self.selected) {
                *current = bookmark;
            } else {
                self.bookmarks.insert(self.selected.clone(), bookmark);
            }
        }
        false
    }
}
