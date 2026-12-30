use super::*;

pub(crate) struct TurnClock {
    since: Instant,
    earliest: Option<i64>,
    through: Option<u64>,
}

impl Default for TurnClock {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            earliest: None,
            through: None,
        }
    }
}

impl TurnClock {
    pub(crate) fn child_since(&mut self, timeline: &Timeline, led: bool) -> Instant {
        if !timeline.provisional {
            self.reconcile(timeline, led);
        }
        self.since
    }

    fn reconcile(&mut self, timeline: &Timeline, led: bool) {
        // A previous turn end can disappear from a short page and reappear on
        // paging back. Only an end beyond the observed tail starts a new clock.
        if let (Some(end), Some(through)) = (timeline.last_end, self.through)
            && end > through
        {
            *self = Self::default();
        }
        self.through = self
            .through
            .max(timeline.newest_ordinal())
            .max(timeline.last_end);
        // An unstamped prompt may be followed by a timestamped tool much later.
        // History can move the start earlier, never shorten an observed turn.
        if let Some(sent) = timeline.turn_began(led)
            && sent > 0
            && self.earliest.is_none_or(|old| sent < old)
        {
            self.earliest = Some(sent);
            let ago = crate::wall_time::now_ms() - sent;
            if ago > 0
                && let Some(start) =
                    Instant::now().checked_sub(std::time::Duration::from_millis(ago as u64))
            {
                self.since = self.since.min(start);
            }
        }
    }
}

impl Conversation {
    pub(crate) fn observe_turn(&mut self, thread: &ThreadSummary) {
        let clocks = &mut self.product.catalogue.turn_clocks;
        if !work_projection::running(Some(thread)) {
            clocks.remove(&thread.id);
        } else if !clocks.contains_key(&thread.id) {
            clocks.insert(thread.id.clone(), TurnClock::default());
        }
    }

    /// The open thread's agent, project label and folder for the header breadcrumb: the
    /// project's own name when the folder is one, else the folder's last segment.
    pub(super) fn header_place(&self) -> Option<(String, Option<String>)> {
        let thread = self.product.thread.as_ref()?;
        let project = thread
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
            .map(|cwd| self.folder_name(cwd))
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        Some((thread.agent_id.clone(), project))
    }

    /// The conversation that a child belongs to, which says more than the folder it works in.
    pub(super) fn header_parent(&self) -> Option<String> {
        let parent = crate::child::parent_session(self.product.thread.as_ref()?)?;
        let at = *self.product.catalogue.ids.get(parent)?;
        Some(single_line(&self.title_owner(self.catalog.get(at)?).title))
    }

    /// A streamed item can pause or scroll away while the agent keeps running.
    pub(super) fn working_since(&mut self) -> Option<Instant> {
        let at_work = work_projection::at_work(self.product.thread.as_ref());
        if !at_work
            || !self.product.connected
            || self.open_error.is_some()
            // A read-only footer has no working line to take the step out of the timeline.
            || self.read_only_thread().is_some()
            || !self.main_turn_running()
        {
            return None;
        }
        let led = self.product.thread.as_ref().is_some_and(|t| t.parent_led);
        let clocks = &mut self.product.catalogue.turn_clocks;
        let clock = match clocks.get_mut(&self.selected) {
            Some(clock) => clock,
            None => clocks.entry(self.selected.clone()).or_default(),
        };
        if !self.opening && !self.timeline.provisional {
            clock.reconcile(&self.timeline, led);
        }
        Some(clock.since)
    }

    /// Opens the step under way at the end of the conversation, with its output so far.
    pub(super) fn show_step(&mut self, ordinal: u64) {
        if let Some(tool) = self.timeline.open_step(ordinal) {
            self.product
                .tools
                .disclosures
                .entry(tool)
                .or_default()
                .expanded = true;
        }
        self.follow_sent = Some(self.generation);
    }

    pub(super) fn opening_preview(&self) -> Option<&str> {
        let thread = self
            .product
            .thread
            .as_ref()
            .filter(|t| t.id == self.selected)?;
        let preview = thread.preview.as_deref()?;
        // A catalog preview is untrusted plain text, not a new timeline item.
        // Bound both measurement and whitespace scanning on a large prompt.
        let preview = preview[..preview.floor_char_boundary(512)].trim();
        (!preview.is_empty() && preview != thread.title).then_some(preview)
    }

    fn opening_indicator(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.restoring_thread || (self.launch_began.is_some() && self.generation == 1) {
            self.launch_progress(ui, true);
        } else {
            ui.column()
                .fill()
                .pt(64)
                .px(inset)
                .gap(12)
                .items_center()
                .children(|ui| {
                    // Keep the preview in place without flashing a spinner on a fast open.
                    if let Some(wait) = self
                        .history
                        .show_loading_at
                        .and_then(|at| at.checked_duration_since(std::time::Instant::now()))
                    {
                        ui.request_repaint_after(wait);
                        ui.column().h(20).children(|_| {});
                    } else {
                        crate::activity::loading(ui, 20.);
                    }
                    if let Some(preview) = self.opening_preview() {
                        ui.text(preview)
                            .w_fill()
                            .line_clamp(2)
                            .muted()
                            .text_align(cpui::Align::Center);
                    }
                });
        }
    }

    pub(super) fn history_placeholder(&mut self, ui: &mut Ui<'_>, inset: f32) -> bool {
        // What earlier sessions said stays while the one that goes on from them opens.
        let earlier = self.open_error.is_none() && self.product.continuity.past.len() > 0;
        if self.timeline.oldest.is_some() || earlier {
            return false;
        }
        if self.opening {
            self.opening_indicator(ui, inset);
            self.composer(ui, inset);
        } else if let Some(error) = self.open_error.as_deref() {
            let mut retry = false;
            ui.column()
                .fill()
                .center()
                .gap(12)
                .px(inset)
                .children(|ui| {
                    ui.text(assets::t("thread.notFound")).text_sm().muted();
                    let width = ui.available_width().min(512.);
                    ui.text(error)
                        .w(width)
                        .text_align(cpui::Align::Center)
                        .text_size(12.)
                        .muted()
                        .selectable();
                    retry = ui
                        .button(assets::t("common.retry"))
                        .small()
                        .disabled(!self.product.connected)
                        .clicked();
                });
            if retry {
                self.reopen();
            }
        } else if !work_projection::running(self.product.thread.as_ref()) {
            // The first message of an empty conversation takes the place of its empty state.
            let zh = assets::language(&self.product.prefs).starts_with("zh");
            let sending = self.outgoing_shown();
            if let Some(sent) = self
                .product
                .composer
                .outgoing
                .get(&self.selected)
                .filter(|_| sending)
            {
                let shown = (
                    sent.preview.as_str(),
                    sent.attachments,
                    !self.product.pending_sends.contains(&self.selected),
                );
                // This area does not scroll, so a short one clips the bubble under the note.
                ui.column().fill().overflow_hidden().children(|ui| {
                    crate::user_message::outgoing(ui, inset, shown, true, false, zh);
                });
            } else {
                ui.column()
                    .fill()
                    .pt(64)
                    .px(inset)
                    .items_center()
                    .children(|ui| {
                        ui.text(assets::t("thread.empty")).text_sm().muted();
                    });
            }
            self.composer(ui, inset);
        } else {
            return false;
        }
        true
    }

    pub(super) fn image_dialog(&mut self, ui: &mut Ui<'_>) {
        self.viewer.show(ui, &mut self.inline_images);
    }

    /// Shows a new status as the original does: a toast at the window's edge, which leaves the
    /// layout alone, rather than an unpadded line between the header and the timeline.
    /// A failure of something the user just did, shown even when it repeats the last one.
    pub(crate) fn report(&mut self, message: String) {
        self.status = message;
        self.status_serial += 1;
    }

    pub(super) fn status_toast(&mut self, ui: &mut Ui<'_>) {
        if self.status == self.toasted_status.0 && self.status_serial == self.toasted_status.1 {
            return;
        }
        self.toasted_status = (self.status.clone(), self.status_serial);
        if self.status.is_empty() || self.open_error.as_ref() == Some(&self.status) {
            return;
        }
        let (icon, role, seconds) = status_kind(&self.status);
        let icon = assets::icon_color_at(ui, icon, false, work_header::token(role), 16.);
        ui.toast(&self.status)
            .icon(&icon)
            .duration(std::time::Duration::from_secs(seconds));
    }
}

#[test]
fn a_read_only_running_step_stays_in_the_timeline() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    thread.resumable = false;
    thread.can_accept_direct_input = Some(false);
    app.timeline = Default::default();
    app.timeline.set(arco_proto::Item {
        id: "thought".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::Reasoning {
            text: "Inspecting the file".into(),
            streaming: true,
        },
    });
    app.timeline.projection.set_running(true);
    for (led, rows) in [(false, 1), (true, 0), (false, 1)] {
        app.product.thread.as_mut().unwrap().parent_led = led;
        let working = app.working_since().is_some();
        app.timeline.projection.set_aside(working);
        assert_eq!(app.timeline.projection.len(), rows);
    }
}

#[test]
fn a_self_link_does_not_repeat_the_title_as_a_parent() {
    let mut app = crate::render_tests::conversation_fixture();
    let thread = app.product.thread.as_mut().unwrap();
    thread.parent = Some(arco_proto::ThreadParent {
        thread_id: thread.id.clone(),
        call_id: None,
        delegated: false,
        confidence: arco_proto::LinkConfidence::Exact,
    });
    assert!(app.header_parent().is_none());
}
