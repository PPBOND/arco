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
                        header = self.session_picker(
                            ui,
                            prefs,
                            switch_width,
                            full,
                            &mut selected,
                            &mut close,
                        );
                    });
                    ui.row().gap(2).items_center().children(|ui| {
                        self.session_controls(ui, prefs, wide, list, full);
                        self.host_menu(ui, prefs, full);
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

    fn session_picker(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &serde_json::Value,
        switch_width: f32,
        full: bool,
        selected: &mut Option<usize>,
        close: &mut Option<u64>,
    ) -> Option<cpui::Response> {
        let mut header = None;
        if let Some(tab) = self.tabs.get(self.selected) {
            let exit = tab.exited;
            let response = self.switch_session(ui, tab, switch_width);
            ui.tooltip(&response, assets::t("ssh.switchHost"));
            if response.clicked() {
                self.menu_open = !self.menu_open;
                self.host_menu_open = false;
            }
            header = Some(response);
            self.session_menu(ui, prefs, &response, full, selected, close);
            if let Some(exit) = exit {
                ui.text(assets::t("ssh.exited").replace("{code}", &exit.to_string()))
                    .text_size(11.)
                    .muted()
                    .truncate();
            }
        } else {
            ui.row().px(4).gap(6).items_center().children(|ui| {
                let muted = ui.theme().muted_foreground;
                let icon = assets::icon_color_at(ui, "square-terminal", false, muted, 14.);
                ui.image(&icon).size(14, 14);
                ui.text(assets::t("ssh.title"))
                    .text_sm()
                    .font_medium()
                    .muted();
            });
        }
        header
    }

    fn switch_session(&self, ui: &mut Ui<'_>, tab: &Tab, switch_width: f32) -> cpui::Response {
        let ordinal = tab.ordinal;
        let exit = tab.exited;
        let ready = tab.session.is_some();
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
        let width = (ui.font_system().measure(Font::mono(12.), &tab.title).ceil()
            + 2.
            + if ready || exit.is_some() { 42. } else { 48. }
            + suffix
            + count)
            .min(switch_width);
        ui.key("ssh-session-menu", |ui| {
            ui.row().w(width).gap(0).children(|ui| {
                ui.disclosure_row(
                    assets::t("ssh.switchHost"),
                    Some(self.menu_open),
                    |ui, response| {
                        self.session_label(ui, tab, response.hovered());
                    },
                )
            })
        })
    }
    fn session_label(&self, ui: &mut Ui<'_>, tab: &Tab, hovered: bool) {
        let fill = if self.menu_open || hovered {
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
                status_dot(ui, tab.session.is_some(), tab.exited.is_some());
                ui.text(&tab.title).text_sm().mono().truncate().w_fill();
                let ordinal = tab.ordinal;
                if ordinal > 1 {
                    ui.text(format!("({ordinal})")).text_sm().mono().muted();
                }
                self.session_count(ui);
                let icon = assets::icon_color_at(
                    ui,
                    "chevron-down",
                    false,
                    ui.theme().muted_foreground,
                    12.,
                );
                ui.image(&icon).size(12, 12);
            });
    }
    fn session_count(&self, ui: &mut Ui<'_>) {
        if self.tabs.len() > 1 {
            let bg = ui.theme().muted;
            ui.row()
                .h(16)
                .px(4)
                .rounded(4)
                .bg(bg)
                .items_center()
                .children(|ui| {
                    ui.text(self.tabs.len()).text_size(10.).mono().muted();
                });
        }
    }
    fn session_menu(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &serde_json::Value,
        response: &cpui::Response,
        full: bool,
        selected: &mut Option<usize>,
        close: &mut Option<u64>,
    ) {
        let mut menu_open = self.menu_open;
        ui.popover(response)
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
                                    if session_row(ui, tab, index == self.selected, true, close)
                                        .clicked()
                                    {
                                        *selected = Some(index);
                                        ui.close_popover();
                                    }
                                });
                            }
                        });
                        ui.menu_separator();
                        let new =
                            ui.column().w_fill().disabled(full).children(|ui| {
                                menu_action(ui, "plus", assets::t("ssh.newConnection"))
                            });
                        if new {
                            ui.close_popover();
                            self.open_picker(ui, prefs);
                        }
                    });
            });
        self.menu_open = menu_open;
    }
    fn session_controls(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &serde_json::Value,
        wide: bool,
        list: bool,
        full: bool,
    ) {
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
        let label = self
            .tabs
            .get(self.selected)
            .map(|tab| assets::t("ssh.newSessionTo").replace("{target}", &tab.title))
            .unwrap_or_else(|| assets::t("ssh.newConnection").to_owned());
        ui.column().disabled(full).children(|ui| {
            if header_button(ui, "plus", &label) {
                if let Some(tab) = self.tabs.get(self.selected) {
                    self.open_target(ui, prefs, tab.title.clone());
                } else {
                    self.open_picker(ui, prefs);
                }
            }
        });
    }
    fn host_menu(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value, full: bool) {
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
                self.host_choices(ui, prefs);
            });
        self.host_menu_open = host_menu_open;
    }
    fn host_choices(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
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
                    let server = assets::icon_color_at(ui, "server", false, muted, 14.);
                    for target in &book.recent {
                        if ui.menu_item(target).icon(&server).clicked() {
                            self.open_target(ui, prefs, target.clone());
                        }
                    }
                    ui.menu_separator();
                }
                let plus = assets::icon_color_at(ui, "plus", false, muted, 14.);
                if ui
                    .menu_item(assets::t("ssh.otherHost"))
                    .icon(&plus)
                    .clicked()
                {
                    self.open_picker(ui, prefs);
                }
            });
        });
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
                session_title(ui, tab, selected, menu, color);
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

fn session_title(ui: &mut Ui<'_>, tab: &Tab, selected: bool, menu: bool, color: Color) {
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
        crate::activity::loading(ui, 12.);
    } else {
        let color = if exited {
            ui.theme().muted_foreground.alpha(0.5)
        } else {
            Color::hex(0x00bc7d)
        };
        ui.column().size(6, 6).rounded(3).bg(color).children(|_| {});
    }
}

#[path = "ssh_sessions/tests.rs"]
#[cfg(test)]
mod tests;
