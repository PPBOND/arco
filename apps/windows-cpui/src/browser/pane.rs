//! The browser shares the right pane with workspace tools. Folding keeps
//! tabs alive, but a hidden page must never cover the conversation.
use super::*;

impl Conversation {
    pub(crate) fn browser_button(&mut self, ui: &mut Ui<'_>) {
        if self.link_ui.available == Some(false) {
            return;
        }
        let label = if assets::language(&self.product.prefs).starts_with("zh") {
            "浏览器 · Ctrl+Shift+L"
        } else {
            "Browser · Ctrl+Shift+L"
        };
        let active = self.browser_open();
        let theme = ui.theme();
        let icon = assets::icon_color_at(
            ui,
            "globe",
            false,
            if active {
                theme.foreground
            } else {
                theme.muted_foreground
            },
            16.,
        );
        if ui
            .button(label)
            .small()
            .icon(&icon)
            .icon_only()
            .ghost()
            .tooltip(label)
            .clicked()
        {
            if self.browser_available() {
                self.return_local();
            }
            self.show_browser(ui, None);
        }
    }

    pub(crate) fn show_browser(&mut self, ui: &mut Ui<'_>, url: Option<String>) {
        if !self.browser_available() {
            self.report(
                if assets::language(&self.product.prefs).starts_with("zh") {
                    "当前电脑不支持内置浏览器。"
                } else {
                    "The built-in browser is unavailable on this computer."
                }
                .into(),
            );
            return;
        }
        let already_visible = self.browser_open();
        self.panel_picker = false;
        if url.is_none() && already_visible {
            self.collapse_browser();
        } else {
            let browser = self.reveal_browser();
            if browser.tabs.is_empty() || url.is_some() {
                browser.add(url);
            }
        }
        ui.request_repaint();
    }

    pub(crate) fn collapse_browser(&mut self) {
        if let Some(browser) = &mut self.browser {
            browser.expanded = false;
            browser.put_away();
        }
    }

    fn select_browser_session(&mut self) -> &mut Browser {
        let browser = self.browser.as_deref_mut().unwrap();
        if self.selected.is_empty() {
            let draft = &self.product.new_draft_key;
            // The first browser page may open after the start was dispatched.
            if (browser.generation != self.generation || browser.owner.is_none())
                && !browser.starts.contains_key(draft)
                && let Some(start) = self.product.composer.starts.get(draft)
                && start.generation == self.generation
            {
                browser.start_draft(draft, start.generation, &start.project, &start.receipt);
            }
            let owner = browser.draft_session(draft, self.generation, &self.product.cwd);
            if browser.draft_cwd != self.product.cwd {
                browser.draft_cwd.clone_from(&self.product.cwd);
            }
            browser.select_session(&owner, self.generation);
        } else {
            let root = self.product.continuity.logical.root(&self.selected);
            let pending = browser.handoffs.get(root).map(|(id, _)| id.clone());
            browser.select_session(pending.as_deref().unwrap_or(root), self.generation);
        }
        browser
    }

    /// Puts the browser in the right pane in place of the other tools, keeping its tabs. The
    /// frame that changed it lays the pane out next, as `sync_browser` asks for one.
    pub(super) fn reveal_browser(&mut self) -> &mut Browser {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        self.panel_picker = false;
        self.pause_side_for_preview();
        if self.child.visible() {
            self.close_child();
        }
        self.workspace.open = false;
        self.close_beside_others();
        self.product.settings_page = None;
        self.browser
            .get_or_insert_with(|| Box::new(Browser::new(zh)));
        let browser = self.select_browser_session();
        browser.expanded = true;
        browser
    }

    pub(crate) fn browser_expanded(&self) -> bool {
        self.browser.as_ref().is_some_and(|b| b.expanded)
    }

    pub(crate) fn browser_holder(&self) -> Option<u64> {
        self.browser
            .as_ref()
            .filter(|b| b.expanded)
            .map(|b| crate::split::pane_of(b.generation))
    }

    pub(crate) fn has_browser_tabs(&self) -> bool {
        self.browser.as_ref().is_some_and(|b| {
            if self.selected.is_empty() {
                b.has_tabs(&b.draft_session(
                    &self.product.new_draft_key,
                    self.generation,
                    &self.product.cwd,
                ))
            } else {
                let root = self.product.continuity.logical.root(&self.selected);
                b.has_tabs(b.handoffs.get(root).map_or(root, |(id, _)| id.as_ref()))
            }
        })
    }

    pub(crate) fn browser_open(&self) -> bool {
        !self.remote_active()
            && !self.panel_picker
            && self.browser_expanded()
            && self.product.settings_page.is_none()
            && !self.side_open()
            && !self.child.visible()
            && !self.workspace.open
    }

    pub(crate) fn prepare_browser_pane(&mut self, ui: &mut Ui<'_>) {
        let browser = self.select_browser_session();
        if browser.tabs.is_empty() {
            browser.add(None);
            browser.tabs[0].focus = false;
        }
        let editing = self.web_comment.is_some();
        self.receive_web_comment(ui);
        if !editing && self.web_comment.is_some() && !self.has_focus() {
            self.focus_pane(crate::split::pane_of(self.generation));
        }
    }

    pub(crate) fn browser_pane(&mut self, ui: &mut Ui<'_>) {
        if let Some(b) = self.browser.as_mut() {
            b.zh = assets::language(&self.product.prefs).starts_with("zh");
            if !ui.with_theme(chrome_theme(ui.theme()), |ui| b.show(ui)) {
                if b.parked.is_empty() {
                    self.browser = None;
                }
                ui.request_repaint();
            }
        }
        if let Some(path) = self.browser.as_mut().and_then(|b| b.source.take()) {
            self.view_page_source(path);
            ui.request_repaint();
        }
    }

    /// Hides the native page when the window stops showing this view, for example when it
    /// switches to another computer. The tabs stay alive and idle out as hidden tabs do.
    pub(crate) fn hide_browser_pane(&mut self, ui: &mut Ui<'_>) {
        if let Some(b) = self.browser.as_mut() {
            b.sync_target(ui, false);
            b.put_away();
            b.idle(ui, false);
        }
    }

    // WebView2 is a native child. Apply its bounds only after rendering all
    // panels and overlays so it never covers a dialog or a different tool.
    pub(crate) fn sync_browser(&mut self, ui: &mut Ui<'_>) {
        if !self.browser_open()
            || self.leaving_computer()
            || self
                .browser
                .as_ref()
                .is_some_and(|b| b.generation != self.generation)
        {
            self.hide_browser_pane(ui);
            return;
        }
        // The pane stays visible when keyboard focus moves to a sibling split.
        let viewport = self.browser.as_ref().and_then(|browser| browser.viewport);
        let round = viewport.map_or([0.; 2], |page| self.page_corners(ui, page));
        let card = self
            .web_comment
            .as_ref()
            .and_then(|form| form.bounds)
            .or(self.product.composer.reply_bounds)
            .or(self.download_bounds);
        let Some(b) = self.browser.as_mut() else {
            return;
        };
        let area = b.viewport.take().filter(|r| r.w > 1. && r.h > 1.);
        b.sync_target(ui, true);
        b.idle(ui, true);
        let Some(tab) = b.tabs.get_mut(b.active) else {
            return;
        };

        // Hiding a WebView fires visibilitychange. A menu in the chat pane
        // must not suspend and restore the page beside it.
        let Some(area) = area.filter(|rect| !ui.overlay_covers(*rect)) else {
            tab.sync_control(ui, true);
            if area.is_none() {
                tab.hide(false);
                ui.request_repaint_after(std::time::Duration::from_millis(16));
            } else {
                tab.cover_page(ui);
            }
            return;
        };
        if tab.waiting_for_slot {
            return;
        }
        let creating = tab.view.is_none() && tab.pending.is_some();
        if creating && !self.reserve_webview() {
            let b = self.browser.as_mut().unwrap();
            let tab = &mut b.tabs[b.active];
            tab.waiting_for_slot = true;
            if tab.page.is_none()
                && let Some(url) = &tab.pending
                && !preview::preview_address(url)
            {
                tab.address.clone_from(url);
            }
            tab.error = Some(
                if b.zh {
                    "8 个页面都在使用中，请关闭一个页面后重试。"
                } else {
                    "All 8 pages are in use. Close a page and retry."
                }
                .into(),
            );
            ui.request_repaint();
            return;
        }
        let b = self.browser.as_mut().unwrap();
        let tab = &mut b.tabs[b.active];
        let returning = tab.hidden.is_some();
        let had_error = tab.error.is_some();
        if let Err(error) = tab
            .sync(ui, &mut b.context, &b.previews, area)
            .and_then(|_| {
                if tab.wait_for_frame(ui) {
                    return Ok(());
                }
                tab.clip(card, round, ui.scale_factor())
            })
        {
            tab.error = Some(format!("WebView2 · {error}"));
        }
        tab.sync_control(ui, true);
        if had_error != tab.error.is_some() {
            ui.request_repaint();
        }
        if creating || returning {
            if tab.view.is_some() {
                b.used();
            } else if b.live.is_empty() {
                b.context = None;
            }
        }
    }

    pub(crate) fn close_browser(&mut self) {
        self.detached_windows = Default::default();
        if let Some(mut b) = self.browser.take()
            && let Some(index) = b.target
        {
            b.tabs[index].stop_pairing();
        }
        self.web_comment = None;
        if let Some(devices) = self.relay.computers.as_mut() {
            devices.detached_windows = Default::default();
            for guest in devices.guests.values_mut() {
                guest.close_browser();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;
    struct Fixture(Conversation);
    impl cpui::App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }

    #[test]
    fn closing_a_tab_requires_confirmation_for_its_temporary_window() {
        let mut app = crate::render_tests::conversation_fixture();
        let browser = app.reveal_browser();
        browser.add(None);
        let (window, _) = external::External::test_window();
        browser.tabs[0].external = Some(window);
        browser.used();
        let mut d = Driver::with_size(Fixture(app), 1280., 800.);
        d.frame();
        d.frame();
        for close in ["关闭独立窗口", "关闭标签页"] {
            d.click(Role::Button, close);
            d.frame();
            d.click(Role::Button, assets::t("common.cancel"));
            d.frame();
            assert!(d.app.0.has_external_window());
        }
        d.ctx.input.shortcuts.push(cpui::Shortcut::command('w'));
        d.frame();
        d.frame();
        crate::render_tests::save(&d.r, "browser-confirm-close");
        d.click(Role::Button, "关闭标签和窗口");
        d.frame();
        assert!(d.app.0.browser.is_none());
    }

    #[test]
    fn tray_retains_windows_and_only_terminal_workers_release_their_slots() {
        let mut app = crate::render_tests::conversation_fixture();
        let (window, finish) = external::External::test_window();
        let epoch = window.epoch();
        let browser = app.reveal_browser();
        browser.add(None);
        let tab = &mut browser.tabs[0];
        tab.external = Some(window);
        tab.grant = Some(
            mcp::Grant::start(
                "https://fixture.invalid/".into(),
                cpui::Waker::new(|| {}),
                epoch,
            )
            .unwrap(),
        );
        browser.target = Some(0);
        browser.used();
        app.park_browsers_for_tray();
        assert!(app.has_external_window());
        assert!(app.native_has_work());
        let browser = app.browser.as_mut().unwrap();
        assert!(browser.tabs[0].grant.is_none() && browser.target.is_none());
        assert!(browser.tabs[0].external.is_some());
        let previous = browser.owner.clone().unwrap();
        browser.select_session("codex:other", 17);
        browser.add(None);
        app.selected = "codex:other".into();
        app.receive_working(
            vec![previous.to_string()],
            app.product.catalogue.clock,
            serde_json::json!({"threads":[], "nextCursor":null}),
        );
        assert!(
            app.has_external_window(),
            "parked window still needs an exit warning"
        );
        finish();
        // Another device can request a slot before this browser's next idle frame.
        assert!(!sessions::discard_oldest(
            app.browser.as_deref_mut().into_iter(),
            |_| None
        ));
        assert!(!app.has_external_window());
        assert!(!app.native_has_work());
        let browser = app.browser.as_mut().unwrap();
        browser.select_session(&previous, 18);
        assert!(browser.tabs[0].external.is_none());
        assert!(browser.tabs[0].error.is_some());
        assert!(browser.tabs[0].grant.is_none());
    }

    #[test]
    fn missing_browser_keeps_the_workspace_and_opens_html_as_source() {
        let mut app = crate::render_tests::conversation_fixture();
        app.link_ui.available = Some(false);
        app.product.connected = true;
        app.open_link("docs/example.html");
        assert!(app.workspace.open && app.browser.is_none());
        assert_eq!(app.workspace.path, "docs/example.html");
        let mut d = Driver::with_size(Fixture(app), 1200., 720.);
        d.frame();
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, n)| n.label() == Some("浏览器 · Ctrl+Shift+L"))
        );
        assert!(d.app.0.workspace.open && !d.app.0.browser_open());
    }

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn composer_focus_and_menus_keep_the_page_visible() {
        use std::sync::atomic::Ordering;
        crate::browser::test_view::with_view(|view, epoch| {
            let mut app = crate::render_tests::conversation_fixture();
            let mut browser = Browser::new(true);
            browser.tabs.push(Tab {
                view: Some(view),
                ..Default::default()
            });
            app.browser = Some(Box::new(browser));
            let mut d = Driver::with_size(Fixture(app), 1460., 820.);
            for _ in 0..4 {
                d.frame();
            }
            let initial = epoch.load(Ordering::Acquire);
            let evaluate = |d: &Driver<Fixture>, script: &str| {
                let view = d.app.0.browser.as_ref().unwrap().tabs[0]
                    .view
                    .as_ref()
                    .unwrap();
                let (tx, rx) = std::sync::mpsc::channel();
                view.evaluate_script_with_callback(script, move |value| {
                    let _ = tx.send(value);
                })
                .unwrap();
                let mut result = None;
                crate::browser::test_view::pump(|| {
                    result = rx.try_recv().ok();
                    result.is_some()
                });
                result.unwrap()
            };
            evaluate(
                &d,
                "document.body.style.height='6000px'; scrollTo(0,900); window.kept=42",
            );
            let assert_visible = |d: &Driver<Fixture>| {
                let tab = &d.app.0.browser.as_ref().unwrap().tabs[0];
                assert!(tab.hidden.is_none());
                assert!(tab.pending.is_none());
                assert_eq!(epoch.load(Ordering::Acquire), initial);
            };
            for _ in 0..3 {
                d.click(Role::MultilineTextInput, assets::t("native.messageLabel"));
                d.frame();
                assert_visible(&d);
                d.click(Role::Button, assets::t("composer.add"));
                d.frame();
                assert!(d.nodes().iter().any(|(_, n)| n.role() == Role::MenuItem));
                assert_visible(&d);
                d.key(cpui::Key::Escape);
                d.frame();
                assert_visible(&d);
            }
            assert_eq!(
                evaluate(&d, "window.kept === 42 && scrollY === 900"),
                "true"
            );
            assert_visible(&d);
        });
    }
    /// The page is a window of its own, so it has to be cut to the round corners of its card.
    #[test]
    #[ignore = "requires Windows WebView2"]
    fn a_page_beside_two_conversations_keeps_to_its_card_and_stays_when_the_focus_moves() {
        use windows::Win32::Graphics::Gdi::*;
        crate::browser::test_view::with_view(|view, epoch| {
            let app = crate::render_tests::conversation_fixture();
            let mut app = crate::render_tests::unscaled(app);
            app.product.connected = true;
            let mut second = app.catalog[0].clone();
            second.id = "codex:second".into();
            app.upsert(vec![second]);
            let mut browser = Browser::new(true);
            browser.tabs.push(Tab {
                view: Some(view),
                ..Default::default()
            });
            app.browser = Some(Box::new(browser));
            let mut d = Driver::with_size(Fixture(app), 1600., 820.);
            d.app.0.open_beside("codex:second".into());
            for _ in 0..5 {
                d.frame();
            }
            // Which corners of the page show: above left and right, below left and right.
            let corners = |d: &Driver<Fixture>| {
                let tab = &d.app.0.browser.as_ref().unwrap().tabs[0];
                assert!(tab.hidden.is_none());
                let (_, _, w, h) = tab.bounds.unwrap();
                let (w, h) = (w as i32, h as i32);
                // SAFETY: the region belongs to this test, and the window lives as long as its tab.
                unsafe {
                    let region = CreateRectRgn(0, 0, 0, 0);
                    let kind = GetWindowRgn(tab.view.as_ref().unwrap().hwnd(), region);
                    let points = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)];
                    let inside = points
                        .map(|(x, y)| kind == RGN_ERROR || PtInRegion(region, x, y).as_bool());
                    let middle = kind == RGN_ERROR || PtInRegion(region, 40, h - 1).as_bool();
                    assert!(middle);
                    let _ = DeleteObject(region.into());
                    inside
                }
            };
            assert_eq!(corners(&d), [true, true, false, false]);
            let first = d.app.0.selected.clone();
            let browser = d.app.0.browser.as_mut().unwrap();
            let tab = &mut browser.tabs[0];
            tab.grant = Some(
                mcp::Grant::start(
                    tab.view.as_ref().unwrap().url().unwrap(),
                    cpui::Waker::new(|| {}),
                    epoch.clone(),
                )
                .unwrap(),
            );
            browser.target = Some(0);
            // Let the pairing bar take its space before comparing split geometry.
            for _ in 0..4 {
                d.frame();
            }
            let place = d.app.0.browser.as_ref().unwrap().tabs[0].bounds;
            d.ctx.input.shortcuts.push(cpui::Shortcut::command('1'));
            for _ in 0..4 {
                d.frame();
            }
            assert_ne!(d.app.0.selected, first);
            assert!(d.app.0.browser.as_ref().unwrap().tabs[0].grant.is_some());
            assert_eq!(d.app.0.browser.as_ref().unwrap().tabs[0].bounds, place);
            assert_eq!(corners(&d), [true, true, false, false]);
            assert_eq!(epoch.load(std::sync::atomic::Ordering::Acquire), 1);
            d.app.0.collapse_browser();
            assert!(d.app.0.browser.as_ref().unwrap().tabs[0].grant.is_none());
            d.app.0.browser.as_mut().unwrap().expanded = true;
            // One conversation alone has a row below the page.
            d.app.0.close_split_of("codex:second");
            for _ in 0..4 {
                d.frame();
            }
            assert_eq!(corners(&d), [true; 4]);
        });
    }

    #[test]
    fn browser_splits_the_chat_and_toggling_keeps_tabs() {
        for (width, height) in [(900., 600.), (1280., 800.)] {
            let app = crate::render_tests::conversation_fixture();
            let mut d = Driver::with_size(Fixture(app), width, height);
            d.frame();
            d.click(Role::Button, "浏览器 · Ctrl+Shift+L");
            assert!(d.frame().open_windows.is_empty());
            d.frame();
            if width > 1000. {
                crate::render_tests::save(&d.r, "browser-pane-empty");
            }
            let address = d.node(Role::TextInput, "网址");
            assert!(address.bounds().unwrap().x0 > width as f64 * 0.45);
            assert!(d.app.0.browser_open());
            assert!(d.app.0.browser.as_ref().unwrap().context.is_none());
            d.click(Role::Button, "新建标签页");
            d.frame();
            assert_eq!(d.app.0.browser.as_ref().unwrap().tabs.len(), 2);
            d.click(Role::Button, "收起浏览器");
            d.frame();
            assert!(!d.app.0.browser_open());
            d.click(Role::Button, "浏览器 · Ctrl+Shift+L");
            d.frame();
            assert_eq!(d.app.0.browser.as_ref().unwrap().tabs.len(), 2);
            crate::render_tests::save(&d.r, &format!("browser-tabs-{width}"));
            for _ in 0..2 {
                d.click(Role::Button, "关闭标签页");
                d.frame();
            }
            assert!(d.app.0.browser.is_none());
        }
    }
}
