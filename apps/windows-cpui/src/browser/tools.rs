//! The user chooses a browser window. An MCP grant cannot change its own target.
use super::{
    Tab, Ui, allowed, assets,
    external::{BrowserKind, External},
    preview,
};

#[derive(Clone, Copy)]
pub(super) enum Close {
    Window,
    Tab,
}

impl BrowserKind {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires Windows WebView2"]
fn browser_tools_menu_applies_and_clears_the_viewport() {
    use super::{
        Browser, Conversation,
        test_view::{pump, with_view},
    };
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;
    struct Window(Conversation);
    impl cpui::App for Window {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    impl Window {
        fn tab(&self) -> &Tab {
            &self.0.browser.as_ref().unwrap().tabs[0]
        }
    }
    with_view(|view, epoch| {
        let mut app = crate::render_tests::unscaled(crate::render_tests::conversation_fixture());
        let mut browser = Browser::new(true);
        browser.tabs.push(Tab {
            view: Some(view),
            navigated: epoch,
            ..Default::default()
        });
        app.browser = Some(Box::new(browser));
        let mut d = Driver::with_size(Window(app), 1460., 820.);
        for _ in 0..4 {
            d.frame();
        }
        for (label, size) in [
            ("手机 · 390 × 844", Some((390, 844))),
            ("平板 · 768 × 1024", Some((768, 1024))),
            ("桌面", None),
        ] {
            d.click(Role::Button, "浏览器工具");
            // Wait for the native child to be clipped and input to be blocked.
            pump(|| {
                d.frame();
                d.app.tab().input_blocked
            });
            d.frame();
            crate::render_tests::save(&d.r, "browser-viewport-menu");
            d.node(Role::MenuItem, "Chrome");
            d.node(Role::MenuItem, "Edge");
            assert!(!d.node(Role::MenuItem, label).is_disabled());
            d.click(Role::MenuItem, label);
            assert!(d.app.tab().error.is_none());
            pump(|| {
                d.frame();
                d.app.tab().cdp.device() == size && !d.app.tab().input_blocked
            });
        }
    });
}

impl Tab {
    pub(super) fn browser_tools(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let tr = |cn, en| if zh { cn } else { en };
        let label = tr("浏览器工具", "Browser tools");
        let icon = assets::icon_color_at(ui, "ellipsis", false, ui.theme().muted_foreground, 16.);
        let trigger = ui
            .button(label)
            .icon(&icon)
            .icon_only()
            .small()
            .ghost()
            .tooltip(label)
            .response();
        ui.dropdown_menu(&trigger).children(|ui| {
            use super::cdp::Preset;
            ui.menu_label(tr("内置页面尺寸", "Built-in viewport"));
            let current = self.cdp.device();
            let check = assets::icon(ui, "check", false);
            for (preset, label) in [
                (Preset::Desktop, tr("桌面", "Desktop")),
                (Preset::Phone, tr("手机 · 390 × 844", "Phone · 390 × 844")),
                (
                    Preset::Tablet,
                    tr("平板 · 768 × 1024", "Tablet · 768 × 1024"),
                ),
            ] {
                let item = ui.menu_item(label);
                let item = if current == preset.size() {
                    item.icon(&check)
                } else {
                    item
                };
                if item
                    .disabled(self.view.is_none() || self.agent_controls_view())
                    .clicked()
                    && let Some(view) = &self.view
                {
                    self.error = self.cdp.set_device(view, preset).err();
                }
            }
            if self.page.is_some() || self.external.is_some() {
                return;
            }
            ui.menu_separator();
            ui.menu_label(tr("在独立临时窗口中打开", "Open in a temporary window"));
            for kind in [BrowserKind::Chrome, BrowserKind::Edge] {
                if !ui
                    .menu_item(kind.label())
                    .disabled(
                        self.grant.is_some()
                            || self.paired_elsewhere
                            || self.pending.is_some()
                            || self.view.is_none(),
                    )
                    .clicked()
                {
                    continue;
                }
                // Only open the loaded HTTP(S) document, never editable address text or a preview.
                let Some(url) = self
                    .view
                    .as_ref()
                    .and_then(|view| view.url().ok())
                    .filter(|url| allowed(url) && !preview::preview_address(url))
                else {
                    return;
                };
                match External::launch(kind, &url, ui.waker()) {
                    Ok(target) => {
                        self.error = None;
                        self.external = Some(target);
                    }
                    Err(error) => self.error = Some(error),
                }
                ui.request_repaint();
            }
        });
    }

    /// Returns true only when the user confirmed closing the owning tab as well.
    pub(super) fn external_bar(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let Some(target) = &self.external else {
            return false;
        };
        let name = target.kind().label();
        if let Some(action) = self.confirm_close {
            let mut confirmed = false;
            ui.row()
                .w_fill()
                .px(10)
                .h(42)
                .items_center()
                .gap(6)
                .children(|ui| {
                    let warning = if zh {
                        format!("请先保存 {name} 窗口中的内容")
                    } else {
                        format!("Save your work in {name} first")
                    };
                    ui.text(&warning)
                        .text_sm()
                        .w_fill()
                        .truncate()
                        .tooltip(&warning);
                    if ui
                        .button(assets::t("common.cancel"))
                        .small()
                        .ghost()
                        .clicked()
                    {
                        self.confirm_close = None;
                        ui.request_repaint();
                    }
                    let label = match (action, zh) {
                        (Close::Tab, true) => "关闭标签和窗口",
                        (Close::Tab, false) => "Close tab and window",
                        (Close::Window, true) => "确认关闭窗口",
                        (Close::Window, false) => "Confirm close",
                    };
                    confirmed = ui.button(label).small().danger().clicked();
                });
            if confirmed {
                self.confirm_close = None;
                self.stop_pairing();
                self.external = None;
                ui.request_repaint();
                return matches!(action, Close::Tab);
            }
            return false;
        }
        let error = target.error();
        let close = if zh {
            "关闭独立窗口"
        } else {
            "Close temporary window"
        };
        ui.row()
            .w_fill()
            .px(10)
            .h(36)
            .items_center()
            .gap(6)
            .children(|ui| {
                ui.text(name).font_medium().text_size(13.);
                if let Some(message) = error {
                    ui.text(&message)
                        .text_sm()
                        .w_fill()
                        .truncate()
                        .tooltip(&message);
                } else {
                    ui.text(if zh {
                        "AI 目标 · 独立窗口"
                    } else {
                        "AI target · temporary window"
                    })
                    .text_sm()
                    .muted()
                    .w_fill()
                    .truncate();
                    self.pair_button(ui, zh);
                }
                if assets::button(ui, "x", close) {
                    self.confirm_close = Some(Close::Window);
                    ui.request_repaint();
                }
            });
        false
    }
}
