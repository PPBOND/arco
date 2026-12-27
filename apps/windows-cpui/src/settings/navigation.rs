use super::*;

impl Conversation {
    pub(super) fn settings_category(&self) -> &'static str {
        let page = self.product.settings_page.as_deref().unwrap_or_default();
        let category = page.split('/').next().unwrap_or_default();
        CATEGORIES
            .iter()
            .find(|item| item.0 == category)
            .unwrap_or(&CATEGORIES[0])
            .0
    }

    /// The agent or harness whose page is open within its category.
    pub(super) fn settings_item(&self) -> Option<String> {
        let (_, item) = self.product.settings_page.as_deref()?.split_once('/')?;
        Some(item.to_owned())
    }

    /// Leaves an item's page for its list, and a category for the conversation.
    pub(crate) fn settings_back(&mut self) {
        self.product.settings_page = self
            .settings_item()
            .map(|_| self.settings_category().to_owned());
    }

    /// Reads what the page that was just opened shows.
    pub(super) fn settings_opened(&mut self) {
        match self.settings_category() {
            "harnesses" => self.load_harnesses(),
            "remote" => self.fetch("remote.status", json!({}), "remote"),
            "voice" if !self.awaits(&["voice"]) => self.fetch("voice.status", json!({}), "voice"),
            _ => {}
        }
    }

    pub(crate) fn settings_ui(&mut self, ui: &mut Ui<'_>) {
        let current = self.settings_category();
        Self::prepare_settings_icons(ui);

        let theme = ui.theme();
        let width = ui.available_width();
        let compact = width < 720.;
        let gutter = if width < 500. { 14. } else { 26. };
        let nav_width = (width * 0.21).clamp(192., 228.);
        let base = if theme.is_dark() {
            theme.background
        } else {
            theme.background.mix(theme.foreground, 0.03)
        };
        let chrome = crate::surface::chrome();
        self.status_toast(ui);
        if compact {
            ui.column().fill().gap(0).bg(base).children(|ui| {
                ui.column()
                    .w_fill()
                    .gap(0)
                    .bg(chrome)
                    .children(|ui| self.settings_rail(ui, current, compact, width));
                self.settings_content(ui, compact, gutter);
            });
            return;
        }
        ui.row().fill().gap(0).children(|ui| {
            ui.column()
                .w(nav_width)
                .h_fill()
                .gap(0)
                .bg(chrome)
                .children(|ui| self.settings_rail(ui, current, compact, width));
            crate::surface::panel(ui, width - nav_width, base, |ui, _| {
                self.settings_content(ui, compact, gutter);
            });
        });
    }

    fn prepare_settings_icons(ui: &mut Ui<'_>) {
        assets::warm_settings_icons(
            ui,
            CATEGORIES
                .iter()
                .skip(1)
                .map(|&(_, _, icon, tint)| (icon, tint)),
            &[
                "arrow-up",
                "sliders-horizontal",
                "brain",
                "panel-left-open",
                "archive",
                "lock",
                "palette",
                "file-text",
                "square-terminal",
                "zoom-in",
                "align-left",
                "code",
                "paintbrush",
            ],
        );
    }

    fn settings_rail(&mut self, ui: &mut Ui<'_>, current: &'static str, compact: bool, width: f32) {
        ui.row()
            .w_fill()
            .h(50)
            .pl(12)
            .pr(if compact {
                crate::chrome::CAPTION_WIDTH
            } else {
                8.
            })
            .gap(6)
            .items_center()
            .drag_window()
            .children(|ui| {
                if assets::button(ui, "arrow-left", assets::t("git.back")) {
                    self.product.settings_page = None;
                }
                #[cfg(windows)]
                let computer = self.computer_name();
                #[cfg(not(windows))]
                let computer: Option<&str> = None;
                let title = ui.text(assets::t("settings.title"));
                let title = title.font_semibold().text_size(16.).truncate();
                let Some(name) = computer else {
                    title.w_fill();
                    return;
                };
                drop(title);
                // These are the settings of the computer that is shown.
                let name = ui.text(name).text_size(12.).muted().tooltip(name);
                name.w_fill().truncate();
            });
        if compact {
            let columns = if width < 432. { 2 } else { 4 };
            ui.grid_cols(columns)
                .w_fill()
                .px(10)
                .pb(8)
                .gap(3)
                .children(|ui| {
                    self.settings_navigation(ui, current, true);
                });
        } else {
            ui.scroll()
                .fill()
                .px(12)
                .pt(8)
                .pb(16)
                .gap(3)
                .children(|ui| {
                    self.settings_navigation(ui, current, false);
                });
        }
    }

    fn settings_content(&mut self, ui: &mut Ui<'_>, compact: bool, gutter: f32) {
        ui.column().fill().gap(0).children(|ui| {
            if !compact {
                ui.row().w_fill().h(32).drag_window().children(|_| {});
            }
            let room = ui.available_width().min(756.) - gutter * 2.;
            let previous = FORM_WIDTH.replace(Some(room));
            // Navigation can change during this pass. Build the destination
            // immediately, so the input settle pass also settles its layout.
            let current = self.settings_category();
            // Every page keeps its own place while another one is open.
            ui.key(self.product.settings_page.clone(), |ui| {
                let top = if compact { 16. } else { 10. };
                // These lists scroll below a head of their own.
                if current == "mcp" && self.settings_item().is_none() {
                    self.mcp_home(ui, top, gutter);
                    return;
                }
                ui.scroll().fill().children(|ui| {
                    ui.column()
                        .w_fill()
                        .max_w(756)
                        .self_center()
                        .px(gutter)
                        .pt(top)
                        .pb(48)
                        .gap(0)
                        .children(|ui| self.settings_detail(ui, current));
                });
            });
            FORM_WIDTH.set(previous);
        });
    }

    pub(super) fn settings_navigation(
        &mut self,
        ui: &mut Ui<'_>,
        current: &'static str,
        compact: bool,
    ) {
        let mut theme = ui.theme();
        theme.row_height = if compact { 32. } else { 36. };
        theme.radius_sm = 9.;
        theme.spacing = if compact { 6. } else { 10. };
        if compact {
            theme.font_size = 13.;
        }
        let accent = theme.accent;
        let hover =
            assets::color(&assets::current_palette()["sidebar"]).mix(theme.foreground, 0.12);
        // Category changes should not leave the previous link fading under the pointer.
        ui.set_hover_motion(0.);
        let changed_page = ui.local_mut(
            "visible-page",
            || "",
            |last| std::mem::replace(last, current) != current,
        );
        for &(page, key, icon, tint) in &CATEGORIES {
            if !compact && matches!(page, "agents" | "about") {
                ui.column().w_fill().px(10).py(8).children(|ui| {
                    ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
                });
            }
            let active = current == page;
            let item = Self::navigation_theme(theme, active, accent, hover);
            let label = assets::t(key);
            let icon = assets::settings_icon(ui, icon, tint, item.font_size + 2.);
            let mut selected = current;
            let response = ui.column().w_fill().children(|ui| {
                ui.with_theme(item, |ui| {
                    ui.sidebar_item(&mut selected, page, label)
                        .icon(&icon)
                        .response()
                })
            });
            if !compact && ((active && changed_page) || response.changed()) {
                ui.scroll_into_view(&response);
            }
            if compact {
                let font = cpui::Font::ui(item.font_size * item.text_scale);
                let room = response.rect().w - item.spacing * 4. - item.font_size - 2.;
                assets::tooltip_if_clipped(ui, &response, label, font, room);
            }
            // The category itself leads from an item's page back to the list.
            let back = active && response.clicked() && self.settings_item().is_some();
            if response.changed() || back {
                self.open_settings(page.into());
            }
        }
        ui.set_hover_motion(crate::HOVER_SECONDS);
    }

    fn navigation_theme(
        theme: cpui::Theme,
        active: bool,
        accent: cpui::Color,
        hover: cpui::Color,
    ) -> cpui::Theme {
        let mut item = theme;
        item.muted = if active {
            theme
                .background
                .mix(accent, if theme.is_dark() { 0.33 } else { 0.14 })
        } else {
            hover
        };
        if active && !theme.is_dark() {
            item.foreground = accent.mix(theme.foreground, 0.26);
        }
        item
    }

    pub(super) fn settings_detail(&mut self, ui: &mut Ui<'_>, current: &str) {
        let &(_, key, icon, tint) = CATEGORIES
            .iter()
            .find(|item| item.0 == current)
            .unwrap_or(&CATEGORIES[0]);
        if let Some(item) = self.settings_item() {
            match current {
                "agents" => return self.agent_page(ui, &item),
                "harnesses" => return self.harness_page(ui, &item),
                "mcp" => return self.mcp_page(ui, &item),
                _ => {}
            }
        }
        let title = assets::t(key);
        let mut test = false;
        let mut refresh = false;
        let mut add = false;
        let read_only = self.settings_read_only();
        section_title(ui, title, icon, tint, |ui| match current {
            "notifications" => {
                test = Self::settings_action(ui, "bell", "settings.notificationsTest", true)
            }
            "agents" => {
                refresh = !read_only
                    && assets::button(ui, "refresh-cw", assets::t("settings.refreshAgents"));
                add = Self::settings_action(
                    ui,
                    "plus",
                    "agents.add",
                    self.addable_harness(None).is_some(),
                );
            }
            "harnesses" if !read_only => self.harness_check_button(ui),
            _ => {}
        });
        if test {
            self.test_alert(ui);
        }
        if refresh {
            self.codex_manager.rescan();
            self.fetch("agents.refresh", json!({}), "agents");
        }
        if add {
            self.begin_adding_agent(ui, None);
        }
        match current {
            "general" => self.general_settings(ui),
            "threads" => {
                ui.set_hover_motion(0.);
                self.thread_settings(ui);
                ui.set_hover_motion(crate::HOVER_SECONDS);
            }
            "appearance" => self.appearance_settings(ui),
            "notifications" => self.notification_settings(ui),
            "agents" => self.agents_page(ui),
            "harnesses" => self.harnesses_page(ui),
            "voice" => self.voice_settings(ui),
            "remote" => self.remote_settings(ui),
            "about" => self.about_settings(ui),
            _ => {}
        }
    }

    pub(super) fn settings_action(
        ui: &mut Ui<'_>,
        glyph: &str,
        key: &'static str,
        enabled: bool,
    ) -> bool {
        let icon = assets::icon_color_at(ui, glyph, false, ui.theme().foreground, 14.);
        ui.button(assets::t(key))
            .icon(&icon)
            .icon_size(14.)
            .outline()
            .small()
            .disabled(!enabled)
            .clicked()
    }
}
