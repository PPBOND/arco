use super::*;

impl Tab {
    pub(super) fn label(&self) -> String {
        if self.ordinal > 1 {
            format!("{} ({})", self.title, self.ordinal)
        } else {
            self.title.clone()
        }
    }
}
impl Terminals {
    pub(super) fn free_ordinal(&self, target: &str) -> usize {
        let mut used = [false; 10];
        for tab in &self.tabs {
            if tab.title == target && tab.ordinal < used.len() {
                used[tab.ordinal] = true;
            }
        }
        (1..used.len()).find(|ordinal| !used[*ordinal]).unwrap_or(9)
    }
    fn open_target(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value, target: String) {
        self.open_picker(ui, prefs);
        self.choose(ui, target, false);
    }
    pub(super) fn header(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &serde_json::Value,
    ) -> Option<cpui::Response> {
        let mut header = None;
        let mut selected = None;
        let mut close = None;
        let wide = ui.available_width() >= 544.;
        let full = self.tabs.len() >= 8 || self.pending.is_some();
        let list = prefs["sshSessionList"] != false;
        let header_bg = ui.theme().background.mix(ui.theme().muted, 0.25);
        let switch_width = (ui.available_width() - 160.).clamp(64., 240.);
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.font_size_sm = 12.;
        ui.with_theme(theme, |ui| {
            ui.row()
                .w_fill()
                .h(HEADER - 2.)
                .bg(header_bg)
                .px(8)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if let Some((target, ordinal, exit, ready)) =
                            self.tabs.get(self.selected).map(|tab| {
                                (
                                    tab.title.clone(),
                                    tab.ordinal,
                                    tab.exited,
                                    tab.session.is_some(),
                                )
                            })
                        {
                            let suffix = if ordinal > 1 {
                                ui.font_system()
                                    .measure(Font::mono(12.), &format!("({ordinal})"))
                                    + 6.
                            } else {
                                0.
                            };
                            let count = if self.tabs.len() > 1 {
                                ui.font_system()
                                    .measure(Font::mono(10.), &self.tabs.len().to_string())
                                    + 14.
                            } else {
                                0.
                            };
                            let width = (ui.font_system().measure(Font::mono(12.), &target).ceil()
                                + 2.
                                + if ready || exit.is_some() { 42. } else { 48. }
                                + suffix
                                + count)
                                .min(switch_width);
                            let response = ui.key("ssh-session-menu", |ui| {
                                ui.row().w(width).gap(0).children(|ui| {
                                    ui.disclosure_row(
                                        assets::t("ssh.switchHost"),
                                        Some(self.menu_open),
                                        |ui, response| {
                                            let fill = if self.menu_open || response.hovered() {
                                                assets::color(&assets::current_palette()["accent"])
                                            } else {
                                                Color::hex(0).alpha(0.)
                                            };
                                            ui.row()
                                                .w_fill()
                                                .h(24)
                                                .px(6)
                                                .gap(6)
                                                .rounded(6)
                                                .bg(fill)
                                                .items_center()
                                                .children(|ui| {
                                                    status_dot(ui, ready, exit.is_some());
                                                    ui.text(&target)
                                                        .text_sm()
                                                        .mono()
                                                        .truncate()
                                                        .w_fill();
                                                    if ordinal > 1 {
                                                        ui.text(format!("({ordinal})"))
                                                            .text_sm()
                                                            .mono()
                                                            .muted();
                                                    }
                                                    if self.tabs.len() > 1 {
                                                        let bg = ui.theme().muted;
                                                        ui.row()
                                                            .h(16)
                                                            .px(4)
                                                            .rounded(4)
                                                            .bg(bg)
                                                            .items_center()
                                                            .children(|ui| {
                                                                ui.text(self.tabs.len())
                                                                    .text_size(10.)
                                                                    .mono()
                                                                    .muted();
                                                            });
                                                    }
                                                    let icon = assets::icon_color_at(
                                                        ui,
                                                        "chevron-down",
                                                        false,
                                                        ui.theme().muted_foreground,
                                                        12.,
                                                    );
                                                    ui.image(&icon).size(12, 12);
                                                });
                                        },
                                    )
                                })
                            });
                            ui.tooltip(&response, assets::t("ssh.switchHost"));
                            if response.clicked() {
                                self.menu_open = !self.menu_open;
                                self.host_menu_open = false;
                            }
                            let mut menu_open = self.menu_open;
                            header = Some(response);
                            ui.popover(&response)
                                .open(&mut menu_open)
                                .w(256)
                                .compact()
                                .children(|ui| {
                                    // Heading 24, separator 9, new connection 28 and padding 8.
                                    ui.column()
                                        .w_fill()
                                        .h((self.tabs.len() as f32 * 28.).min(192.) + 69.)
                                        .p(4)
                                        .gap(0)
                                        .children(|ui| {
                                            menu_heading(ui, assets::t("ssh.sessions"));
                                            ui.scroll().fill().gap(0).children(|ui| {
                                                for (index, tab) in self.tabs.iter().enumerate() {
                                                    ui.key(("session-menu", tab.id), |ui| {
                                                        if session_row(
                                                            ui,
                                                            tab,
                                                            index == self.selected,
                                                            true,
                                                            &mut close,
                                                        )
                                                        .clicked()
                                                        {
                                                            selected = Some(index);
                                                            ui.close_popover();
                                                        }
                                                    });
                                                }
                                            });
                                            ui.menu_separator();
                                            let new = ui.column().w_fill().disabled(full).children(
                                                |ui| {
                                                    menu_action(
                                                        ui,
                                                        "plus",
                                                        assets::t("ssh.newConnection"),
                                                    )
                                                },
                                            );
                                            if new {
                                                ui.close_popover();
                                                self.open_picker(ui, prefs);
                                            }
                                        });
                                });
                            self.menu_open = menu_open;
                            if let Some(exit) = exit {
                                ui.text(
                                    assets::t("ssh.exited").replace("{code}", &exit.to_string()),
                                )
                                .text_size(11.)
                                .muted()
                                .truncate();
                            }
                        } else {
                            ui.row().px(4).gap(6).items_center().children(|ui| {
                                let muted = ui.theme().muted_foreground;
                                let icon =
                                    assets::icon_color_at(ui, "square-terminal", false, muted, 14.);
                                ui.image(&icon).size(14, 14);
                                ui.text(assets::t("ssh.title"))
                                    .text_sm()
                                    .font_medium()
                                    .muted();
                            });
                        }
                    });
                    ui.row().gap(2).items_center().children(|ui| {
                        if self.tabs.len() > 1 && wide {
                            let label = assets::t(if list {
                                "ssh.hideSessions"
                            } else {
                                "ssh.showSessions"
                            });
                            if header_button(
                                ui,
                                if list {
                                    "panel-right-close"
                                } else {
                                    "panel-right-open"
                                },
                                label,
                            ) {
                                self.preferences
                                    .push(("sshSessionList", serde_json::json!(!list)));
                            }
                        }
                        let target = self.tabs.get(self.selected).map(|tab| tab.title.clone());
                        let label = target
                            .as_ref()
                            .map(|target| assets::t("ssh.newSessionTo").replace("{target}", target))
                            .unwrap_or_else(|| assets::t("ssh.newConnection").to_owned());
                        ui.column().disabled(full).children(|ui| {
                            if header_button(ui, "plus", &label) {
                                if let Some(target) = target {
                                    self.open_target(ui, prefs, target);
                                } else {
                                    self.open_picker(ui, prefs);
                                }
                            }
                        });
                        let icon = assets::icon(ui, "chevron-down", false);
                        let host = ui
                            .button(assets::t("ssh.chooseHost"))
                            .icon(&icon)
                            .icon_size(12.)
                            .icon_only()
                            .small()
                            .ghost()
                            .disabled(full)
                            .expanded(self.host_menu_open)
                            .tooltip(assets::t("ssh.chooseHost"))
                            .response();
                        if host.clicked() {
                            self.host_menu_open = !self.host_menu_open;
                            self.menu_open = false;
                        }
                        let mut host_menu_open = self.host_menu_open;
                        ui.popover(&host)
                            .open(&mut host_menu_open)
                            .w(240)
                            .compact()
                            .children(|ui| {
                                // Menu items take their height, padding, text size and hover fill
                                // from the theme; these match the original's h-7 px-2 gap-2 text-xs
                                // rows filled with the accent color.
                                let mut theme = ui.theme();
                                theme.row_height = 28.;
                                theme.spacing = 8.;
                                theme.font_size = 12.;
                                theme.muted = assets::color(&assets::current_palette()["accent"]);
                                let muted = theme.muted_foreground;
                                ui.with_theme(theme, |ui| {
                                    ui.column().w_fill().p(4).gap(0).children(|ui| {
                                        let book = Book::read(prefs);
                                        if !book.recent.is_empty() {
                                            menu_heading(ui, assets::t("ssh.recentHosts"));
                                            let server = assets::icon_color_at(
                                                ui, "server", false, muted, 14.,
                                            );
                                            for target in &book.recent {
                                                if ui.menu_item(target).icon(&server).clicked() {
                                                    self.open_target(ui, prefs, target.clone());
                                                }
                                            }
                                            ui.menu_separator();
                                        }
                                        let plus =
                                            assets::icon_color_at(ui, "plus", false, muted, 14.);
                                        if ui
                                            .menu_item(assets::t("ssh.otherHost"))
                                            .icon(&plus)
                                            .clicked()
                                        {
                                            self.open_picker(ui, prefs);
                                        }
                                    });
                                });
                            });
                        self.host_menu_open = host_menu_open;
                        if header_button(ui, "x", assets::t("ssh.close")) {
                            if let Some(tab) = self.tabs.get(self.selected) {
                                close = Some(tab.id);
                            } else {
                                self.open = false;
                                self.picker.open = false;
                                self.focus_footer = true;
                            }
                        }
                    });
                });
        });
        if let Some(index) = selected {
            self.selected = index;
            self.tabs[index].focus_on_show = true;
            self.picker.open = false;
        }
        if let Some(id) = close {
            self.request_close(ui, id);
        }
        header
    }
    pub(super) fn session_list(&mut self, ui: &mut Ui<'_>) {
        let mut selected = None;
        let mut close = None;
        let bg = ui.theme().background.mix(ui.theme().muted, 0.2);
        // 176 px with the 1 px border drawn before it, as in the original.
        ui.scroll()
            .w(175)
            .h_fill()
            .p(4)
            .gap(1)
            .bg(bg)
            .children(|ui| {
                let mut theme = ui.theme();
                theme.control_height_sm = 20.;
                theme.font_size_sm = 12.;
                ui.with_theme(theme, |ui| {
                    for (index, tab) in self.tabs.iter().enumerate() {
                        ui.key(("session-list", tab.id), |ui| {
                            if session_row(ui, tab, index == self.selected, false, &mut close)
                                .clicked()
                            {
                                selected = Some(index);
                            }
                        });
                    }
                });
            });
        if let Some(index) = selected {
            self.selected = index;
            self.tabs[index].focus_on_show = true;
            self.picker.open = false;
        }
        if let Some(id) = close {
            self.request_close(ui, id);
        }
    }
}
/// A session in the switch menu (`menu`) or the side list. The side list dims other sessions and
/// shows their close button only while the row is hovered, as the original does.
fn session_row(
    ui: &mut Ui<'_>,
    tab: &Tab,
    selected: bool,
    menu: bool,
    close: &mut Option<u64>,
) -> cpui::Response {
    let palette = assets::current_palette();
    let accent = assets::color(&palette["accent"]);
    let hover = if selected { accent } else { accent.alpha(0.6) };
    let clear = Color::hex(0).alpha(0.);
    ui.row()
        .w_fill()
        .h(28)
        .pr(if menu { 4 } else { 2 })
        .gap(if menu { 4 } else { 0 })
        .items_center()
        .rounded(6)
        .bg(if selected { accent } else { clear })
        .hover(|style| style.bg(hover))
        .children(|ui| {
            let response = ui.action_row(tab.label(), Some(selected), |ui, response| {
                let color = if selected {
                    assets::color(&palette["accentForeground"])
                } else if menu || response.hovered() {
                    ui.theme().foreground
                } else {
                    ui.theme().muted_foreground
                };
                ui.row()
                    .w_fill()
                    .h(28)
                    .pl(8)
                    .pr(if menu { 8 } else { 0 })
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        status_dot(ui, tab.session.is_some(), tab.exited.is_some());
                        ui.text(&tab.title)
                            .text_sm()
                            .mono()
                            .text_color(color)
                            .truncate()
                            .w_fill();
                        if tab.ordinal > 1 {
                            ui.text(format!("({})", tab.ordinal))
                                .text_sm()
                                .mono()
                                .muted();
                        }
                        if menu && selected {
                            let muted = ui.theme().muted_foreground;
                            let icon = assets::icon_color_at(ui, "check", false, muted, 12.);
                            ui.image(&icon).size(12, 12);
                        }
                    });
            });
            let shown = menu || response.hovered() || ui.input().touch;
            let label = format!("{} {}", assets::t("ssh.disconnect"), tab.label());
            if ui
                .column()
                .opacity(if shown { 1. } else { 0. })
                .hover(|style| style.opacity(1.))
                .focus_within(|style| style.opacity(1.))
                .children(|ui| close_button(ui, &label))
            {
                *close = Some(tab.id);
            }
            response
        })
}
/// The original's 20 px close button with a 12 px cross.
fn close_button(ui: &mut Ui<'_>, label: &str) -> bool {
    let mut theme = ui.theme();
    theme.control_height_sm = 20.;
    ui.with_theme(theme, |ui| {
        let muted = ui.theme().muted_foreground.alpha(0.7);
        let icon = assets::icon_color_at(ui, "x", false, muted, 12.);
        ui.button(label)
            .icon(&icon)
            .icon_size(12.)
            .icon_only()
            .ghost()
            .small()
            .tooltip(assets::t("ssh.disconnect"))
            .clicked()
    })
}
/// A group heading in the session and host menus.
fn menu_heading(ui: &mut Ui<'_>, text: &str) {
    ui.row().w_fill().h(24).px(8).items_center().children(|ui| {
        let color = ui.theme().muted_foreground.alpha(0.8);
        ui.text(text)
            .text_size(11.)
            .font_medium()
            .text_color(color)
            .truncate();
    });
}
/// A menu command row with a leading 14 px icon, filled with the accent color on hover.
fn menu_action(ui: &mut Ui<'_>, icon: &str, label: &str) -> bool {
    ui.action_row(label, None, |ui, response| {
        let fill = if response.hovered() || response.focused() {
            assets::color(&assets::current_palette()["accent"])
        } else {
            Color::hex(0).alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(28)
            .px(8)
            .gap(8)
            .items_center()
            .rounded(6)
            .bg(fill)
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, icon, false, muted, 14.);
                ui.image(&icon).size(14, 14);
                ui.text(label).text_sm().truncate().w_fill();
            });
    })
    .clicked()
}
fn status_dot(ui: &mut Ui<'_>, ready: bool, exited: bool) {
    if !ready && !exited {
        ui.spinner().size(12);
    } else {
        let color = if exited {
            ui.theme().muted_foreground.alpha(0.5)
        } else {
            Color::hex(0x00bc7d)
        };
        ui.column().size(6, 6).rounded(3).bg(color).children(|_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    fn fixture() -> Conversation {
        let mut app = Conversation::default();
        app.ssh.open = true;
        app.ssh.tabs = vec![
            Tab {
                id: 1,
                title: "same".into(),
                ordinal: 1,
                error: "first error".into(),
                ..Default::default()
            },
            Tab {
                id: 2,
                title: "same".into(),
                ordinal: 2,
                ..Default::default()
            },
        ];
        app
    }
    #[test]
    fn quit_counts_connecting_tabs_but_not_exited_or_empty_tabs() {
        let mut app = fixture();
        assert!(!app.ssh.has_sessions());
        app.ssh.pending = Some(2);
        assert_eq!(app.ssh.live_titles().collect::<Vec<_>>(), ["same"]);
        app.ssh.tabs[1].exited = Some(0);
        assert!(!app.ssh.has_sessions());
    }

    #[test]
    fn disconnect_dialog_cancel_and_confirm_follow_the_requested_session() {
        struct Prompt(Conversation, bool);
        impl App for Prompt {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if std::mem::take(&mut self.1) {
                    ui.open_dialog("ssh-disconnect");
                }
                self.0.ssh.close_dialog(ui);
            }
        }
        let mut app = fixture();
        app.ssh.confirm_close = Some(2);
        let mut d = crate::test_driver::Driver::with_size(Prompt(app, true), 900., 600.);
        d.frame();
        d.click(Role::Button, assets::t("common.cancel"));
        d.frame();
        assert_eq!(d.app.0.ssh.tabs.len(), 2);
        assert!(d.app.0.ssh.confirm_close.is_none());
        d.app.0.ssh.confirm_close = Some(2);
        d.app.1 = true;
        d.frame();
        d.app.0.ssh.tabs.swap(0, 1);
        d.click(Role::Button, assets::t("ssh.disconnect"));
        d.frame();
        assert_eq!(d.app.0.ssh.tabs.len(), 1);
        assert_eq!(d.app.0.ssh.tabs[0].id, 1);
        assert!(d.app.0.ssh.confirm_close.is_none());
    }
    #[test]
    fn session_ordinals_remain_stable_and_reuse_only_a_closed_slot() {
        let mut app = fixture();
        assert_eq!(app.ssh.free_ordinal("same"), 3);
        assert_eq!(app.ssh.free_ordinal("other"), 1);
        app.ssh.close_tab(0);
        assert_eq!(app.ssh.tabs[0].label(), "same (2)");
        assert_eq!(app.ssh.free_ordinal("same"), 1);
    }
    #[test]
    fn long_host_header_retains_ordinal_and_last_close_restores_footer_focus() {
        for width in [640., 1152.] {
            let mut app = fixture();
            app.product.prefs["sshSessionList"] = serde_json::json!(false);
            for tab in &mut app.ssh.tabs {
                tab.title = "long-host-name".repeat(16);
            }
            app.ssh.selected = 1;
            let mut d = crate::test_driver::Driver::with_size(Page(app), width, 720.);
            d.frame();
            let trigger = d
                .node(Role::Button, assets::t("ssh.switchHost"))
                .bounds()
                .unwrap();
            let (before_width, before_pixels) = {
                let before = d.r.snapshot();
                (before.width, before.pixels.to_vec())
            };
            d.app.0.ssh.tabs[1].ordinal = 3;
            d.frame();
            let after = d.r.snapshot();
            let mut changed = 0;
            // The fixed suffix lies before the count and arrow. With the old
            // whole-label truncation, changing 2 to 3 changed no visible pixels.
            for y in trigger.y0 as usize..trigger.y1 as usize {
                for x in trigger.x1 as usize - 80..trigger.x1 as usize - 24 {
                    let at = y * before_width as usize + x;
                    changed += usize::from(before_pixels[at] != after.pixels[at]);
                }
            }
            assert!(
                changed > 3,
                "The long-host session ordinal must remain visible: {trigger:?}"
            );
        }
        let mut app = fixture();
        app.ssh.tabs.truncate(1);
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.click(Role::Button, assets::t("ssh.close"));
        d.frame();
        assert!(d.app.0.ssh.tabs.is_empty());
        assert!(!d.app.0.ssh.open);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::Button, assets::t("ssh.title"))
        );
    }
    #[test]
    fn session_list_and_menu_preserve_independent_errors_and_original_width_breakpoint() {
        let mut d = crate::test_driver::Driver::with_size(Page(fixture()), 1152., 720.);
        d.frame();
        let viewport = d.app.0.ssh.tabs[0].viewport.unwrap();
        assert!((viewport.w - 704.).abs() < 0.1, "{viewport:?}");
        let switch = assets::t("ssh.switchHost");
        d.click(Role::Button, switch);
        d.frame();
        // Last matching button is in the session menu above the side list.
        let row = d
            .nodes()
            .into_iter()
            .rfind(|(_, node)| node.role() == Role::Button && node.label() == Some("same (2)"))
            .unwrap()
            .1;
        d.click_node(&row);
        d.frame();
        assert_eq!(d.app.0.ssh.tabs[d.app.0.ssh.selected].id, 2);
        assert_eq!(d.app.0.ssh.tabs[0].error, "first error");
        assert!(d.app.0.ssh.tabs[1].error.is_empty());
        let hide = assets::t("ssh.hideSessions");
        d.click(Role::Button, hide);
        d.frame();
        assert_eq!(d.app.0.product.prefs["sshSessionList"], false);
        let viewport = d.app.0.ssh.tabs[1].viewport.unwrap();
        assert!((viewport.w - 880.).abs() < 0.1, "{viewport:?}");
        let mut narrow = crate::test_driver::Driver::with_size(Page(fixture()), 640., 600.);
        narrow.frame();
        let viewport = narrow.app.0.ssh.tabs[0].viewport.unwrap();
        assert!((viewport.w - 424.).abs() < 0.1, "{viewport:?}");
        assert!(
            !narrow
                .nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Button && node.label() == Some(hide))
        );
    }
}
