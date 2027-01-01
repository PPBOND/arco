use super::*;

#[cfg(windows)]
#[derive(Default)]
struct ShellActions {
    update: Option<(
        crate::native_updater::Installer,
        crate::native_updater::Step,
    )>,
    show: bool,
    quit: bool,
    end_session: bool,
    hide: bool,
    notification_clicks: Vec<String>,
}

impl Conversation {
    fn update_shutdown_window(&mut self, app: &mut cpui::AppControl<'_>) {
        self.pump_backend();
        self.poll_pages(app.waker());
        self.poll_drafts(app.waker());
        #[cfg(windows)]
        self.poll_closed_computers(app.waker());
        if self.poll_shutdown() {
            app.quit();
        } else if app.windows().is_empty() {
            app.open_window(
                cpui::Window::MAIN,
                cpui::Options::new("Arco").size(640, 480),
            );
        } else if !app.is_window_visible(cpui::Window::MAIN)
            || app.is_window_minimized(cpui::Window::MAIN)
        {
            // A minimized window gets no shutdown frames, including the draft retry button.
            app.focus_window(cpui::Window::MAIN);
        }
    }
    /// Takes what the backend sent and the pages that workers have prepared. Every frame that is
    /// drawn begins with this, of the local view and of another computer's.
    pub(crate) fn take_arrivals(&mut self, ui: &mut Ui<'_>) {
        self.pump_backend();
        if let Some(delay) = self.poll_pages(ui.waker()) {
            ui.request_repaint_after(delay);
        }
    }
    fn update_presence(&mut self, app: &mut cpui::AppControl<'_>) {
        let visible = app.is_window_visible(cpui::Window::MAIN)
            && !app.is_window_minimized(cpui::Window::MAIN);
        if self.product.host.visible != visible {
            self.foreground_launch = false;
            if !visible {
                self.product.focused = false;
                self.leave_screen();
            }
            self.product.host.visible = visible;
            self.product.host.autostart = None;
            self.product.tools.raw.dirty |= visible;
            if self.product.connected {
                self.fetch(
                    "app.presence",
                    serde_json::json!({"visible":visible}),
                    "ignore",
                );
            }
        }
        if self.backend.is_none() {
            self.backend = Some(Backend::start(app.waker(), visible));
        }
    }
    /// Nobody sees this view now, because the window is hidden or shows another computer. Its
    /// pictures can go, and no conversation goes on recording.
    pub(crate) fn leave_screen(&mut self) {
        self.inline_images.hidden();
        #[cfg(windows)]
        if let Some(browser) = &mut self.browser {
            browser.put_away();
        }
        #[cfg(windows)]
        self.each_pane(Self::cancel_voice);
    }
    fn update_window_settings(&mut self, app: &mut cpui::AppControl<'_>) {
        if self.product.host.applied_badge != Some(self.product.host.badge) {
            if let Some(text) = assets::badge_text(self.product.host.badge) {
                app.set_badge(text);
            } else {
                app.clear_badge();
            }
            self.product.host.applied_badge = Some(self.product.host.badge);
        }
        let prefs = &self.product.prefs;
        let sans = prefs["fontSans"].as_str().unwrap_or_default();
        let mono = prefs["fontMono"].as_str().unwrap_or_default();
        let language = prefs["language"].as_str().unwrap_or("system");
        if self
            .product
            .dialogs
            .fonts_key
            .as_ref()
            .is_some_and(|(a, b, c)| a == sans && b == mono && c == language)
        {
            return;
        }
        app.set_fonts(assets::fonts(prefs));
        self.product.dialogs.fonts_key =
            Some((sans.to_owned(), mono.to_owned(), language.to_owned()));
    }
}

#[cfg(windows)]
impl Conversation {
    fn update_shell(&mut self, app: &mut cpui::AppControl<'_>) {
        if self.shell.is_none() {
            match shell::Shell::new(
                app.waker(),
                self.product
                    .host
                    .language
                    .unwrap_or_else(|| assets::language(&self.product.prefs)),
            ) {
                Ok(shell) => self.shell = Some(shell),
                Err(error) => self.status = format!("Tray: {error:#}"),
            }
        }
        let windowless = app.windows().is_empty();
        if let Some(shell) = self.shell.as_mut()
            && let Err(error) = shell.sync_computer_bar()
        {
            self.status = format!("Computer Use: {error}");
        }
        if let Some(Err(error)) = self.shell.as_mut().map(|shell| shell.add_tray(windowless)) {
            self.shell = None;
            self.status = format!("Tray: {error:#}");
        }
        if let (Some(shell), Some(core), Some(info)) = (
            &mut self.shell,
            self.core.upgrade(),
            &self.product.host.app_info,
        ) {
            shell.attach(&core, &info.version);
        }
        self.startup_updates(app.waker());
        let actions = self.take_shell_actions();
        self.process_update(app, actions.update);
        let show = actions.show || !actions.notification_clicks.is_empty();
        if show {
            shell::Shell::show(app);
        }
        for thread in actions.notification_clicks {
            if thread != "arco" && !self.open_computer_alert(&thread) {
                self.return_local();
                self.product.settings_page = None;
                self.open(thread.clone());
                self.locate_session(&thread);
            }
        }
        if actions.hide {
            self.park_browsers_for_tray();
            app.hide_window(cpui::Window::MAIN);
        }
        if actions.end_session {
            self.request_shutdown();
        } else if actions.quit {
            shell::Shell::show(app);
            self.check_quit();
        }
        // CPUI applies these requests after update returns. Even offline or without a frame,
        // update_presence must see the result and a requested shutdown must start polling.
        if show || actions.hide || self.shutting_down() {
            app.waker().wake();
        }
    }

    fn take_shell_actions(&mut self) -> ShellActions {
        let mut actions = ShellActions::default();
        if let Some(shell) = &mut self.shell {
            for notification in std::mem::take(&mut self.product.host.notifications) {
                if let Err(error) = shell.notify(notification) {
                    eprintln!("Could not queue desktop notification: {error}");
                }
            }
            actions.notification_clicks = shell.notification_clicks();
            shell.set_language(
                self.product
                    .host
                    .language
                    .unwrap_or_else(|| assets::language(&self.product.prefs)),
            );
            for event in shell.drain() {
                match event {
                    shell::Event::Show => actions.show = true,
                    shell::Event::Quit => actions.quit = true,
                    shell::Event::EndSession => actions.end_session = true,
                    shell::Event::Update(installer, step) => {
                        actions.update = Some((installer, step))
                    }
                }
            }
            actions.hide = std::mem::take(&mut shell.hide);
            actions.quit |= std::mem::take(&mut shell.close);
        } else {
            // Keep at most one native notification queue while tray initialization fails.
            self.product.host.notifications.truncate(64);
        }
        actions
    }

    fn process_update(
        &mut self,
        app: &mut cpui::AppControl<'_>,
        update: Option<(
            crate::native_updater::Installer,
            crate::native_updater::Step,
        )>,
    ) {
        use crate::native_updater::Step;
        match update {
            Some((installer, Step::Ask)) => {
                if let Some(previous) = self.product.updates.installer.replace(installer) {
                    previous.cancel();
                }
                shell::Shell::show(app);
            }
            Some((installer, Step::Prepare)) => {
                return self.begin_shutdown(ExitAction::PrepareUpdate(installer));
            }
            None => {}
        }
        if self.product.updates.installer.is_some() && self.product.dialogs.confirm.is_none() {
            let active = self.native_has_work();
            let title = if active {
                "update.activeWorkTitle"
            } else {
                "update.installRestart"
            };
            self.product.dialogs.confirm = Some((
                "native-update",
                serde_json::json!({"active": active}),
                assets::text(&self.product.prefs, title),
            ));
        }
    }
}

#[test]
fn an_unavailable_notification_service_has_a_bounded_backlog() {
    let mut app = Conversation::default();
    for n in 0..65 {
        app.update_model(Update::Notify(arco_proto::rpc::NotifyParams {
            title: n.to_string(),
            body: String::new(),
            thread_id: None,
        }));
    }
    #[cfg(windows)]
    app.take_shell_actions();
    assert_eq!(
        app.product.host.notifications.len(),
        if cfg!(windows) { 64 } else { 0 }
    );
}

impl App for Conversation {
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        if self.shutting_down() {
            self.update_shutdown_window(app);
            return;
        }
        self.update_presence(app);
        #[cfg(windows)]
        self.poll_tray_audio();
        #[cfg(windows)]
        self.product.notices.focus(shell::focused());
        self.pump_backend();
        if !self.product.host.visible {
            self.advance_download();
        }
        // A preview page's requests wake the app; they are read even while the pane is hidden.
        #[cfg(windows)]
        self.serve_previews();
        self.expire_sessions();
        self.poll_pages(app.waker());
        self.poll_drafts(app.waker());
        self.keep_sign_ins(app.waker());
        if self.awaiting_last_thread() {
            self.restore_last_thread();
        }
        self.return_split();
        #[cfg(windows)]
        self.poll_ssh();
        #[cfg(windows)]
        self.update_computers(app.waker());
        #[cfg(windows)]
        self.poll_hidden_browsers(app.waker());
        self.sync_notices();
        self.update_window_settings(app);
        #[cfg(windows)]
        self.update_shell(app);
        if app.windows().is_empty() {
            #[cfg(windows)]
            if self.shell.is_some() {
                return;
            }
            self.request_shutdown();
        }
    }
    fn close_requested(&mut self, _window: cpui::Window) -> bool {
        if self.shutting_down() {
            return false;
        }
        self.flush_shutdown_drafts();
        #[cfg(windows)]
        {
            if let Some(shell) = &mut self.shell {
                if self.product.settings["closeToTray"] == true {
                    shell.hide = true;
                } else {
                    shell.close = true;
                }
                shell.waker.wake();
                return false;
            }
        }
        self.check_quit();
        false
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // The initial window can extend past a small display. Fit it once, before
        // showing it, leaving subsequent moves and resizes to the user.
        #[cfg(target_os = "macos")]
        if !self.fitted_window
            && let Some(screen) = ui
                .window_monitor()
                .or_else(|| ui.monitors().first().copied())
        {
            self.fitted_window = true;
            let area = screen.work_area;
            let (w, h) = ui.window_size();
            let (w, h) = (w * ui.zoom(), h * ui.zoom());
            if w > area.w || h > area.h {
                let width = w.min(area.w.floor());
                let height = h.min(area.h.floor());
                ui.set_window_size(width, height);
                ui.set_window_position(
                    area.x + (area.w - width) * 0.5,
                    area.y + (area.h - height) * 0.5,
                );
            }
        }
        #[cfg(windows)]
        shell::track_main(ui);
        if self.shutting_down() {
            self.take_arrivals(ui);
            self.poll_drafts(ui.waker());
            #[cfg(windows)]
            self.poll_closed_computers(ui.waker());
            if self.poll_shutdown() {
                ui.quit();
            } else {
                self.shutdown_ui(ui);
            }
            return;
        }
        if self.poll_quit(ui) {
            ui.request_repaint();
            return;
        }
        self.poll_codex_manager(ui);
        self.poll_callback(ui);
        self.window_focus(ui);
        if self.backend.is_none() {
            self.backend = Some(Backend::start(ui.waker(), true));
        }
        self.take_arrivals(ui);
        self.poll_drafts(ui.waker());
        self.sync_notices();
        #[cfg(windows)]
        if (self.product.catalogue.loaded || !self.status.is_empty())
            && let Some(shell) = &mut self.shell
        {
            shell.listed();
        }
        if !self.product.ready || self.drafts_loading() {
            ui.set_themes(
                assets::theme(&self.product.prefs, false),
                assets::theme(&self.product.prefs, true),
            );
            assets::set_current(&self.product.prefs, ui.theme().is_dark());
            self.launch_progress(ui, self.awaiting_last_thread());
            self.dialogs(ui);
            chrome::controls(ui);
            return;
        }
        self.restore_last_thread();
        self.return_split();
        // A paired computer shown in the window renders in place of the local view.
        #[cfg(windows)]
        if self.show_computer(ui) {
            self.draft_timer(ui);
            return;
        }
        self.render(ui);
        if !self.opening && !self.awaiting_last_thread() {
            self.launch_began = None;
        }
        self.draft_timer(ui);
        self.trace_startup_frame();
    }
}
