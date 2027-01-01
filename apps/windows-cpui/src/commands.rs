use super::*;
use crate::instance::ScopedKey;

impl Conversation {
    /// Whether the window is wide enough for the conversation and what opens with it to stand
    /// side by side. Otherwise the other pane goes below the conversation.
    pub(crate) fn beside(&self, ui: &Ui<'_>) -> bool {
        let sidebar = if self.sidebar_collapsed(ui) {
            48.
        } else {
            self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
        };
        ui.window_size().0 - sidebar >= side_questions::SPLIT_MIN
    }

    pub(crate) fn workspace_panel_open(&self, ui: &Ui<'_>) -> bool {
        self.workspace.open
            && !self.child_panel_open()
            && !self.workspace_sheet_needed(ui)
            && (ui.window_size().0 >= 768. || !self.previewing_task())
    }

    pub(crate) fn conversation_height(&self, ui: &Ui<'_>) -> f32 {
        if let Some(room) = self.split.room {
            return room;
        }
        if self.cards() {
            return self.cards_height(ui);
        }
        let mut room = surface::height(ui);
        #[cfg(windows)]
        {
            if self.ssh.footer == ssh::Footer::Below {
                room -= ssh::FOOTER;
            }
            if self.ssh.open {
                room -= self.ssh.shown_height;
            }
        }
        if self.panel_picker {
            return room.max(0.);
        }
        if self.side_open() {
            if !self.beside(ui) {
                room *= side_questions::STACK_CHAT_SHARE;
            }
        } else if self.workspace_panel_open(ui) && !self.beside(ui) {
            room *= 0.58;
        }
        room.max(0.)
    }

    pub(super) fn desktop_content(&mut self, ui: &mut Ui<'_>) {
        self.split.drawing = true;
        self.content(ui);
        self.split.drawing = false;
    }

    fn content(&mut self, ui: &mut Ui<'_>) {
        if self.cards() {
            return self.card_content(ui);
        }
        #[cfg(windows)]
        if self.product.settings_page.is_none() && (self.panel_picker || self.browser_open()) {
            self.split_side_panel(ui);
            return;
        }
        if self.product.settings_page.is_some() {
            self.settings_ui(ui);
        } else if self.workflows_open() {
            self.workflow_ui(ui);
        } else if self.side_open() {
            if self.beside(ui) {
                let width = ui.available_width();
                self.side_split(ui, width);
            } else {
                let height = self.conversation_height(ui);
                ui.column().fill().gap(0).children(|ui| {
                    ui.column()
                        .w_fill()
                        .h(height)
                        .gap(0)
                        .children(|ui| self.conversation(ui));
                    ui.separator();
                    self.side_ui(ui, false);
                });
            }
        } else {
            let width = ui.available_width();
            if self.child_panel_open() && ui.window_size().0 >= 768. {
                self.split_child(ui, width);
            } else if !self.workspace_panel_open(ui) {
                self.conversation(ui);
            } else if self.beside(ui) {
                self.split_workspace(ui, width);
            } else {
                let chat_height = self.conversation_height(ui);
                ui.column().fill().gap(0).children(|ui| {
                    ui.column()
                        .w_fill()
                        .h(chat_height)
                        .gap(0)
                        .children(|ui| self.conversation(ui));
                    ui.separator();
                    self.workspace_ui(ui);
                });
            }
        }
    }

    fn split_child(&mut self, ui: &mut Ui<'_>, width: f32) {
        let before = child::drawer_width(
            ui.window_size().0,
            width,
            self.product.prefs["drawerWidth"].as_f64().map(|v| v as f32),
        );
        let mut chat = width - before - 1.;
        let minimum = (width - (ui.window_size().0 * 0.72).floor()).max(0.);
        let (_, divider) = ui
            .resizable(&mut chat)
            .divider_width(1.)
            .resize_on_release()
            .min(minimum)
            .min_rest(340.)
            .first(|ui| self.conversation_beside_panel(ui))
            .second_with_response(|ui| self.child_ui(ui));
        if divider.double_clicked() {
            self.pref("drawerWidth", serde_json::json!(480));
        } else if (width - chat - 1. - before).abs() > 0.01 {
            self.pane_pref(
                "drawerWidth",
                serde_json::json!((width - chat - 1.).round()),
            );
        }
    }

    fn split_workspace(&mut self, ui: &mut Ui<'_>, width: f32) {
        // Only the right pane needs space for the collapsed terminal button.
        #[cfg(windows)]
        if !self.ssh.open {
            self.ssh.footer = ssh::Footer::Workspace;
        }
        let max = self.column_target();
        let git = matches!(self.workspace.tab.as_str(), "changes" | "history" | "graph");
        let key = if git {
            "gitChatWidth"
        } else {
            "workspaceChatWidth"
        };
        let saved = self.product.prefs[key].as_f64().map(|w| w as f32);
        let ordinary = if git {
            workspace::git_chat_width(width, max, saved)
        } else {
            workspace::chat_width(width, max, saved)
        };
        let markdown = self.workspace.markdown_open();
        let before = if markdown {
            workspace::markdown_split(width, ordinary, self.workspace.markdown_chat_width)
        } else {
            ordinary
        };
        let mut chat = before;
        let (_, divider) = ui
            .resizable(&mut chat)
            .divider_width(1.)
            .resize_on_release()
            .min(320.)
            .min_rest(if git { workspace::GIT_MIN_WIDTH } else { 340. })
            .first(|ui| self.conversation_beside_panel(ui))
            .second_with_response(|ui| self.workspace_pane(ui));
        if markdown {
            if divider.double_clicked() {
                self.workspace.markdown_chat_width = None;
            } else if (chat - before).abs() > 0.01 {
                self.workspace.markdown_chat_width = Some(chat);
            }
        } else if divider.double_clicked() {
            self.pref(key, serde_json::Value::Null);
        } else if (chat - before).abs() > 0.01 {
            self.pane_pref(key, serde_json::json!(chat));
        }
    }

    fn workspace_pane(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.ssh.footer == ssh::Footer::Workspace {
            ui.column().fill().gap(0).pb(ssh::FOOTER).children(|ui| {
                self.workspace_ui(ui);
            });
            return;
        }
        self.workspace_ui(ui);
    }

    fn desktop_panels(&mut self, ui: &mut Ui<'_>, width: f32) {
        if self.product.usage_board.open && self.product.settings_page.is_none() {
            self.usage_dashboard(ui, width);
            return;
        }
        #[cfg(windows)]
        if self.product.settings_page.is_none() && self.computer_pending() {
            self.ssh.focused = false;
            self.computer_status(ui);
            return;
        }
        #[cfg(windows)]
        if self.product.settings_page.is_none() && self.remote_active() {
            self.ssh.focused = false;
            self.relay.computers.as_mut().unwrap().content(ui);
            return;
        }
        #[cfg(windows)]
        {
            // A horizontal workspace split takes over the footer in desktop_content.
            let max = self.column_target();
            self.ssh.footer = if !self.ssh.open
                && !self.panel_picker
                && !self.browser_open()
                && !self.side_open()
                && !self.workspace.open
                && !self.child_panel_open()
                && self.product.settings_page.is_none()
                && !self.workflows_open()
                && !self.selected.is_empty()
                && !self.cards()
                && ui.available_width() >= max + 96.
            {
                ssh::Footer::Gutter
            } else if self.product.settings_page.is_some() {
                ssh::Footer::Workspace
            } else {
                ssh::Footer::Below
            };
        }
        // Keep the pane at the split width. A fill column can inherit
        // the composer's minimum and push the header under the caption.
        ui.column()
            .w(width)
            .h_fill()
            .gap(0)
            .overflow_hidden()
            .children(|ui| {
                ui.column().fill().gap(0).children(|ui| {
                    #[cfg(windows)]
                    if self.ssh.open {
                        self.split_terminal(ui);
                    } else {
                        self.ssh.focused = false;
                        ui.scoped_key("desktop-content", |ui| self.desktop_content(ui));
                    }
                    #[cfg(not(windows))]
                    ui.scoped_key("desktop-content", |ui| self.desktop_content(ui));
                });
                #[cfg(windows)]
                self.ssh_footer(ui);
            });
    }

    #[cfg(windows)]
    fn split_terminal(&mut self, ui: &mut Ui<'_>) {
        let mut height = self.ssh.height;
        let (cards, theme) = (self.cards(), ui.theme());
        let (room, gap) = if cards {
            (surface::tray_height(ui), surface::whole(ui, split::GAP))
        } else {
            (surface::height(ui), 0.)
        };
        let max = ssh::max_height(room);
        let minimum = ssh::MIN_HEIGHT.min(max);
        let min_rest = (room - ssh::FOOTER - minimum).clamp(0., ssh::CHAT_ROOM);
        let line = if cards { split::unseen(theme) } else { theme };
        let (_, divider) = ui.with_theme(line, |ui| {
            ui.resizable(&mut height)
                .vertical()
                .size_second()
                .divider_width(gap)
                .resize_on_release()
                .aria_label(assets::t("ssh.resize"))
                .keyboard_step(24.)
                .min(minimum)
                .max(max)
                .min_rest(min_rest)
                .first_with_size(|ui, shown| {
                    self.ssh.shown_height = shown;
                    ui.with_theme(theme, |ui| {
                        ui.scoped_key("desktop-content", |ui| self.desktop_content(ui))
                    })
                })
                .second_with_response(|ui| {
                    ui.with_theme(theme, |ui| {
                        if cards {
                            self.terminal_card(ui);
                        } else {
                            self.ssh_ui(ui);
                        }
                    })
                })
        });
        let next = if divider.double_clicked() {
            ssh::DEFAULT_HEIGHT
        } else {
            height
        };
        if next != self.ssh.height {
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        self.ssh.height = next;
    }

    pub(super) fn render(&mut self, ui: &mut Ui<'_>) {
        self.settle_panel();
        let before = self.product.next;
        self.expire_sessions();
        if let Some(expiry) = self.recent.next_expiry() {
            ui.request_repaint_after(expiry.saturating_duration_since(Instant::now()));
        }
        #[cfg(windows)]
        self.each_pane(|view| {
            if view.workflows_open() && view.voice.in_use() {
                view.cancel_voice();
            }
            view.voice_tick(ui);
        });
        self.inline_images.begin(
            self.product.connected,
            self.remote_files(),
            ui.scale_factor(),
        );
        self.each_pane(Self::expect_pictures);
        self.configure_frame(ui);
        self.release_mcp();
        let collapsed = self.with_panel(|view| view.sidebar_collapsed(ui));
        self.composer_bounds = None;
        self.navigation_panels(ui, collapsed);
        // Whichever conversation just got the focus shows its dialogs in this frame. Some of them
        // are dropped when another one is in the view.
        self.settle_focus();
        self.desktop_overlays(ui);
        crate::document::finish_history_frame();
        #[cfg(windows)]
        let terminal_focused = self.ssh.open && self.ssh.focused;
        #[cfg(not(windows))]
        let terminal_focused = false;
        #[cfg(windows)]
        let voice_enabled = !self.remote_active()
            && !terminal_focused
            && !ui.has_overlay()
            && !self.child.sheet_opened
            && !self.workspace.sheet_opened
            && self.product.settings_page.is_none()
            && !self.workflows_open()
            && self.composer_enabled();
        #[cfg(windows)]
        {
            self.voice_keys(ui, voice_enabled);
            // A held recording still needs its release after focus moves. Keep Escape in focus.
            if !ui.input().keys.contains(&cpui::Key::Escape)
                && self.split.others().any(|pane| pane.voice.in_use())
            {
                self.each_other_pane(|view| {
                    if view.voice.in_use() {
                        view.voice_keys(ui, false);
                    }
                });
            }
        }
        if !terminal_focused && ui.input().preedit.is_empty() {
            self.desktop_shortcuts(ui, collapsed);
            self.split_shortcuts(ui);
        }
        if !ui.input().down && !self.product.resize_prefs.is_empty() {
            self.flush_pane_prefs();
        }
        #[cfg(windows)]
        if self.browser.is_some() {
            self.with_panel(|view| view.pane_part(ui, Self::sync_browser));
        }
        self.end_split_frame(ui);
        // A control can start a request after its row was painted. Show the
        // pending state on the next frame, without waiting for a reply.
        if self.product.next != before {
            ui.request_repaint();
        }
        appearance::paint_grain(
            ui,
            self.product
                .theme
                .preview
                .as_ref()
                .unwrap_or(&self.product.prefs),
        );
    }

    pub(super) fn configure_frame(&mut self, ui: &mut Ui<'_>) {
        // The local view owns the window's badge, which counts every opened computer.
        #[cfg(windows)]
        let badge = self.guest.is_none();
        #[cfg(not(windows))]
        let badge = true;
        if badge {
            if let Some(text) = assets::badge_text(self.product.host.badge) {
                ui.set_badge(text);
            } else {
                ui.clear_badge();
            }
        }
        let prefs = self
            .product
            .theme
            .preview
            .as_ref()
            .unwrap_or(&self.product.prefs);
        ui.set_themes(assets::theme(prefs, false), assets::theme(prefs, true));
        // The original's WebView glided each wheel notch. Of the other transitions only those
        // that answer the pointer run: popovers, menus and tooltips fade in from what opened
        // them, and hover highlights ease. Keyboard-driven changes, dialogs, lists and pages
        // stay instant.
        ui.set_wheel_glide(true);
        ui.set_overlay_motion(OVERLAY_SECONDS);
        ui.set_hover_motion(HOVER_SECONDS);
        ui.set_appearance(assets::appearance(prefs));
        ui.set_locale(assets::locale(prefs));
        assets::set_current(prefs, ui.theme().is_dark());
        crate::user_message::set_callees(&self.product.agents);
        let zoom = assets::ui_zoom(&self.product.prefs) as f32;
        if (ui.zoom() - zoom).abs() > 0.001 {
            ui.set_zoom(zoom);
        }
    }

    pub(crate) fn sidebar_collapsed(&self, _ui: &Ui<'_>) -> bool {
        #[cfg(windows)]
        // At high zoom even the smallest expanded sidebar (200) can
        // crowd out More and the panel toggle beside the caption buttons.
        if _ui.window_size().0 < 200. + chrome::CAPTION_WIDTH + 80.
            || self.side_panel_needs_room(_ui.window_size().0)
        {
            return true;
        }
        self.product.prefs["sidebarCollapsed"] == true
    }

    pub(crate) fn toggle_sidebar(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        #[cfg(windows)]
        self.with_panel(|view| {
            if collapsed && view.side_panel_needs_room(ui.window_size().0) {
                if view.panel_picker {
                    view.panel_picker = false;
                }
                if view.browser_open() {
                    view.show_browser(ui, None);
                }
            }
        });
        self.pref("sidebarCollapsed", serde_json::json!(!collapsed));
        ui.request_repaint();
    }

    fn navigation_panels(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        // Settings owns the navigation column until Back. Leave the project
        // sidebar's width, collapsed state and active conversation intact.
        if self.product.settings_page.is_some() {
            self.with_panel(|view| view.panel_picker = false);
            self.desktop_panels(ui, ui.window_size().0);
        } else {
            let before = if collapsed {
                48.
            } else {
                self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32
            };
            let mut sidebar = before;
            let mut content_width = ui.window_size().0;
            let theme = ui.theme();
            // The panel has an edge of its own. The divider only shows under the pointer.
            let clear = theme.border.alpha(0.);
            let unseen = cpui::Theme {
                border: clear,
                muted_foreground: clear,
                ..theme
            };
            let divider = ui.with_theme(unseen, |ui| {
                let (_, divider) = ui
                    .resizable(&mut sidebar)
                    .divider_width(0.)
                    .resize_on_release()
                    .min(if collapsed { 48. } else { 200. })
                    .max(if collapsed { 48. } else { 420. })
                    .min_rest(480.)
                    .first_with_size(|ui, shown| {
                        content_width -= shown;
                        ui.with_theme(theme, |ui| self.sidebar(ui, collapsed));
                    })
                    .second_with_response(|ui| {
                        ui.with_theme(theme, |ui| {
                            let width = content_width.max(0.);
                            if self.cards() {
                                surface::tray(ui, width, |ui, width| {
                                    self.with_panel(|view| view.desktop_panels(ui, width));
                                });
                                return;
                            }
                            surface::panel(ui, width, theme.background, |ui, width| {
                                self.desktop_panels(ui, width);
                            });
                        });
                    });
                divider
            });
            if divider.double_clicked() {
                self.pref("sidebarWidth", serde_json::json!(256));
            } else if !collapsed && (sidebar - before).abs() > 0.01 {
                self.pane_pref("sidebarWidth", serde_json::json!(sidebar));
            }
        }
    }

    /// Has the pictures of pages that were just loaded measured, before the reader gets there.
    fn expect_pictures(&mut self) {
        let mut expect = |cwd: Option<&str>, pictures: &mut Vec<String>| {
            let mut seen = std::collections::HashSet::new();
            for path in pictures.iter() {
                if pictures.len() == 1 || seen.insert(path) {
                    self.inline_images.expect(cwd.unwrap_or_default(), path);
                }
            }
            pictures.clear();
        };
        let thread = self.product.thread.as_ref();
        let cwd = thread.and_then(|thread| thread.cwd.as_deref());
        let cwd = cwd.or(Some(&self.product.cwd));
        expect(cwd, &mut self.timeline.new_pictures);
        let child = self.product.catalogue.ids.get(&self.child.id);
        let child = child.and_then(|at| self.catalog.get(*at));
        let cwd = child.and_then(|thread| thread.cwd.as_deref());
        expect(cwd, self.child.new_pictures());
    }

    /// How much of what [`Self::desktop_overlays`] shows for the conversation with the focus is
    /// asked for. Whatever is added there and belongs to one conversation counts here too.
    pub(crate) fn overlays_asked(&self, ui: &Ui<'_>) -> usize {
        #[cfg(windows)]
        let comment = self.web_comment.is_some();
        #[cfg(not(windows))]
        let comment = false;
        let asked = [
            comment,
            self.product.tools.raw_open,
            self.product.composer.reply_open,
            self.product.history_edit.target.is_some(),
            self.product.dialogs.changes.is_some(),
            self.product.dialogs.confirm.is_some(),
            // An open dialog covers every place.
            ui.overlay_covers(cpui::Rect::default()),
        ];
        asked.into_iter().filter(|asked| *asked).count()
    }

    fn desktop_overlays(&mut self, ui: &mut Ui<'_>) {
        if let Some(panel) = &mut self.product.worktrees.project_picker.branch_panel {
            panel.end_frame();
        }
        #[cfg(windows)]
        if self.web_comment.is_some() {
            self.web_comment_card(ui);
        }
        // A task card belongs to the conversation that opened it. Another pane can
        // keep its side panel, including when the window shrinks down to a sheet.
        if !self.draw_task_preview(ui) {
            self.with_panel(|view| {
                view.child_sheet(ui);
                view.workspace_sheet(ui);
            });
        }
        self.raw_dialog(ui);
        self.image_dialog(ui);
        // File actions can originate inside either inspector sheet.
        self.file_link_menu(ui);
        self.download_ui(ui);
        let requests = self.inline_images.requests();
        if self.product.connected {
            for key in requests {
                let (method, params) = self.inline_images.request(&key);
                self.rpc(method, params, application::Pending::InlineImage(key));
            }
            while let Some((params, keys)) = self.inline_images.measure() {
                let pending = application::Pending::ImageSizes(keys);
                self.rpc("workspace.imageSizes", params, pending);
            }
            if let Some(delay) = self.inline_images.retry_after() {
                ui.request_repaint_after(delay);
            }
        }
        self.theme_dialog(ui);
        self.dialogs(ui);
        chrome::controls(ui);
    }

    fn desktop_shortcuts(&mut self, ui: &mut Ui<'_>, collapsed: bool) {
        let overlay = ui.has_overlay();
        #[cfg(windows)]
        if self.remote_active() && self.product.settings_page.is_none() {
            if !overlay && ui.shortcut_pressed(cpui::Shortcut::command('b')) {
                self.toggle_sidebar(ui, collapsed);
            }
            return;
        }
        if !overlay
            && ui.input().keys.contains(&cpui::Key::Escape)
            && self.with_panel(|view| std::mem::take(&mut view.panel_picker))
        {
            ui.take_key(cpui::Key::Escape);
            ui.request_repaint();
            return;
        }
        #[cfg(windows)]
        if !overlay && ui.shortcut_pressed(cpui::Shortcut::command('l').shift()) {
            self.show_browser(ui, None);
        }
        if (!overlay || ui.is_dialog_open("search"))
            && (ui.shortcut_pressed(cpui::Shortcut::command('k'))
                || ui.shortcut_pressed(cpui::Shortcut::command('k').shift()))
        {
            if ui.is_dialog_open("search") {
                ui.close_dialog("search");
            } else {
                ui.open_dialog("search");
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if !overlay && ui.shortcut_pressed(cpui::Shortcut::command('n')) {
            self.product.settings_page = None;
            self.new_thread(None);
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        let conversation = self.product.settings_page.is_none() && !self.workflows_open();
        if !overlay && conversation && ui.shortcut_pressed(cpui::Shortcut::command('p')) {
            self.show_workspace("files");
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if !overlay
            && !self.selected.is_empty()
            && conversation
            && ui.shortcut_pressed(cpui::Shortcut::command('f'))
        {
            self.product.finder.open = true;
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if !overlay
            && conversation
            && ui.shortcut_pressed(cpui::Shortcut::command('b').shift())
            && (self.side_open() || self.side_supported())
        {
            if self.side_open() {
                self.close_side_chat();
            } else {
                self.open_side_chat();
            }
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
        if !overlay
            && self.product.settings_page.is_none()
            && ui.shortcut_pressed(cpui::Shortcut::command('b'))
        {
            self.toggle_sidebar(ui, collapsed);
        }
        if !overlay
            && self.product.settings_page.is_some()
            && ui.shortcut_pressed(cpui::Shortcut::new(cpui::Key::Escape))
        {
            self.settings_back();
            ui.request_repaint_after(std::time::Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_pictures_are_measured_once_per_history_batch() {
        let mut app = Conversation::default();
        app.product.cwd = "C:/work".into();
        app.inline_images.begin(true, false, 1.);
        app.timeline.new_pictures = vec!["a.png".into(); 65];
        app.timeline.new_pictures[1] = "b.png".into();
        app.expect_pictures();
        let (params, _) = app.inline_images.measure().unwrap();
        assert_eq!(params["paths"], serde_json::json!(["a.png", "b.png"]));
        assert!(app.inline_images.measure().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn escape_closes_the_other_panes_picker_without_taking_focus() {
        struct Keys(Conversation);
        impl App for Keys {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.settle_panel();
                self.0.with_panel(|view| {
                    if view.panel_picker {
                        assert!(view.sidebar_collapsed(ui) && view.beside(ui));
                    }
                });
                self.0.desktop_shortcuts(ui, true);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        let first = app.selected.clone();
        app.open_beside("codex:other".into());
        app.panel_picker = true;
        assert!(app.go_to_open(&first));
        let mut d = crate::test_driver::Driver::with_size(Keys(app), 900., 700.);
        d.key(cpui::Key::Escape);
        assert!(!d.app.0.with_panel(|view| view.panel_picker));
        assert_eq!(d.app.0.selected, first);
    }

    #[cfg(windows)]
    #[test]
    fn workflow_page_does_not_start_voice_or_open_hidden_conversation_tools() {
        struct Window(Conversation);
        impl App for Window {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        app.product.workflows.page = Some(workflows::Page::List);
        let mut d = crate::test_driver::Driver::with_size(Window(app), 1152., 720.);
        d.ctx.input.shortcuts.push(cpui::Shortcut::command('p'));
        d.ctx.input.shortcuts.push(cpui::Shortcut::command('f'));
        d.ctx.input.key_events.push(cpui::KeyEvent {
            shortcut: cpui::Shortcut::command('m').shift(),
            pressed: true,
            repeat: false,
        });
        d.frame();
        let app = &d.app.0;
        assert!(app.workflows_open());
        assert!(!app.workspace.open && !app.product.finder.open);
    }
}
