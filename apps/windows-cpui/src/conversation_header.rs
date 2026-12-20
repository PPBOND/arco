use super::*;

impl Conversation {
    /// The open thread's agent, project label and folder for the header breadcrumb: the
    /// project's own name when the folder is one, else the folder's last segment.
    pub(super) fn header_place(&self) -> Option<(String, Option<String>)> {
        let thread = self.product.thread.as_ref()?;
        let cwd = thread
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty());
        let project = cwd.map(|cwd| {
            let key = sidebar::path_key(cwd);
            self.project_by_key(&key)
                .map(|project| project.name.clone())
                .unwrap_or_else(|| {
                    let trimmed = cwd.trim_end_matches(['\\', '/']);
                    trimmed
                        .rsplit(['\\', '/'])
                        .next()
                        .unwrap_or(trimmed)
                        .to_owned()
                })
        });
        Some((thread.agent_id.clone(), project))
    }

    /// When the running turn started, while nothing in it shows progress yet: the original's
    /// working row then fills the gap between the sent message and the first thought or tool.
    pub(super) fn working_since(&mut self) -> Option<Instant> {
        let running = self
            .product
            .thread
            .as_ref()
            .is_some_and(|thread| thread.status == arco_proto::ThreadStatus::Running);
        if !running || self.opening || self.timeline.live_tail() {
            return None;
        }
        let end = self.timeline.last_end;
        if let Some((thread, last_end, since)) = &self.working_since
            && *thread == self.selected
            && *last_end == end
        {
            return Some(*since);
        }
        // The sent message's time keeps the clock across reopening; a clock far off is ignored.
        let now = Instant::now();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        let since = self
            .timeline
            .turn_sent()
            .map(|sent| wall - sent)
            .filter(|ago| (0..3_600_000).contains(ago))
            .and_then(|ago| now.checked_sub(std::time::Duration::from_millis(ago as u64)))
            .unwrap_or(now);
        self.working_since = Some((self.selected.clone(), end, since));
        Some(since)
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
                        ui.spinner()
                            .size(20)
                            .aria_label(assets::t("common.loading"));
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
        if self.timeline.oldest.is_some() {
            return false;
        }
        if self.opening {
            self.opening_indicator(ui, inset);
            self.composer(ui, inset);
        } else if let Some(error) = self.open_error.clone() {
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
        self.viewer.show(ui);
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
