use super::*;
use crate::ssh_hosts::rows;

impl Terminals {
    pub(super) fn open_picker(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
        if self.pending.is_some() || self.picker.native_pending {
            return;
        }
        self.picker.epoch = self.picker.epoch.wrapping_add(1);
        self.menu_open = false;
        self.host_menu_open = false;
        self.picker.open = true;
        self.picker.opening = true;
        self.picker.form = None;
        self.picker.query.clear();
        self.picker.active = 0;
        self.picker.loaded = false;
        self.picker.hosts.clear();
        self.picker.error.clear();
        self.picker.focus = true;
        self.picker.book = Book::read(prefs);
        self.password.clear();
        let epoch = self.picker.epoch;
        let tx = self.tx.clone();
        let waker = ui.waker();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Hosts(epoch, arco_ssh_terminal::config_hosts()));
            waker.wake();
        });
    }
    pub(super) fn picker_event(&mut self, event: Event) {
        match event {
            Event::Hosts(epoch, hosts) if epoch == self.picker.epoch => {
                self.picker.hosts = hosts;
                self.picker.loaded = true;
            }
            Event::Identity(epoch, identity) if epoch == self.picker.epoch => {
                self.picker.native_pending = false;
                if let Some(identity) = identity {
                    self.identity = identity;
                }
                self.picker.focus = true;
            }
            Event::Config(epoch, result) if epoch == self.picker.epoch => {
                self.picker.native_pending = false;
                match result {
                    Ok(()) => self.picker.open = false,
                    Err(error) => self.picker.error = error,
                }
            }
            Event::Forgotten(epoch, Err(error)) if epoch == self.picker.epoch => {
                self.picker.error = error
            }
            _ => {}
        }
    }
    fn form(&mut self, target: String) {
        let login = self
            .picker
            .book
            .login(&target)
            .cloned()
            .unwrap_or(Login::Key(None));
        self.password_auth = matches!(login, Login::Password(_));
        self.remember = login.remember();
        self.identity = login.identity().unwrap_or("").into();
        self.password.clear();
        self.picker.error.clear();
        self.picker.form = Some(target);
        self.picker.focus = true;
    }
    pub(super) fn choose(&mut self, ui: &mut Ui<'_>, target: String, edit: bool) {
        if self.pending.is_some() || self.picker.native_pending {
            return;
        }
        if let Some(login) = self
            .picker
            .book
            .login(&target)
            .filter(|login| login.direct() && !edit)
            .cloned()
        {
            // A failed saved-key start must reopen the same choices for correction.
            self.form(target.clone());
            self.start(ui, target, login, None);
        } else {
            self.form(target);
        }
    }
    fn start(&mut self, ui: &mut Ui<'_>, target: String, login: Login, password: Option<String>) {
        if self.pending.is_some() || self.tabs.len() >= 8 {
            return;
        }
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        let bg = self.background;
        self.tabs.push(Tab {
            id,
            title: target.clone(),
            login: Some(login.clone()),
            ordinal: self.free_ordinal(&target),
            ..Default::default()
        });
        self.selected = self.tabs.len() - 1;
        self.pending = Some(id);
        self.picker.error.clear();
        let tx = self.tx.clone();
        let waker = ui.waker();
        std::thread::spawn(move || {
            let result = Session::connect(
                &target,
                login.identity(),
                login.authentication(),
                password,
                login.remember(),
                Size::new(80, 12),
                bg,
            )
            .map_err(|error| error.to_string());
            if let Ok(session) = &result {
                let wake = waker.clone();
                session.on_output(Arc::new(move || wake.wake()));
            }
            let _ = tx.send(Event::Connected(id, result));
            waker.wake();
        });
    }
    fn forget(&mut self, ui: &mut Ui<'_>, target: String) {
        self.picker.book.forget(&target);
        self.preferences.extend(self.picker.book.patch());
        let tx = self.tx.clone();
        let epoch = self.picker.epoch;
        let waker = ui.waker();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Forgotten(
                epoch,
                arco_ssh_terminal::forget_passwords(&target).map_err(|error| error.to_string()),
            ));
            waker.wake();
        });
    }
    pub(super) fn show_picker(
        &mut self,
        ui: &mut Ui<'_>,
        trigger: &cpui::Response,
        main_width: f32,
    ) {
        let busy = self.pending.is_some() || self.picker.native_pending;
        let mut back = false;
        let form_back = self.picker.form.is_some() && !busy && ui.input().preedit.is_empty();
        let mut open = self.open && self.picker.open;
        let (window_width, window_height) = ui.window_size();
        let width = (main_width - 24.).clamp(0., 576.);
        let x = window_width - main_width + (main_width - width) / 2.;
        let mut popover = ui
            .popover(trigger)
            .open(&mut open)
            .at(x, 48.)
            .w(width)
            .compact()
            .dialog(assets::t("ssh.title"))
            .dismissible(!busy && !std::mem::take(&mut self.picker.opening));
        if form_back {
            popover = popover.escape_back(&mut back);
        }
        popover.children(|ui| {
            let mut theme = ui.theme();
            theme.control_height_sm = 24.;
            theme.font_size_sm = 12.;
            let palette = assets::current_palette();
            theme.surface = assets::color(&palette["popover"]);
            theme.foreground = assets::color(&palette["popoverForeground"]);
            ui.with_theme(theme, |ui| {
                if let Some(target) = self.picker.form.clone() {
                    self.login_form(ui, target, busy);
                } else {
                    self.host_list(ui, window_height, busy);
                }
            });
        });
        if back {
            self.picker.form = None;
            self.password.clear();
            self.picker.error.clear();
            self.picker.focus = true;
        }
        self.picker.open = open;
        if !open {
            self.password.clear();
        }
    }
    fn host_list(&mut self, ui: &mut Ui<'_>, window_height: f32, busy: bool) {
        let mut choose = None;
        let mut forget = None;
        let previous_active = self.picker.active;
        let mut query_changed = false;
        let pointer_moved = ui.pointer() != self.picker.pointer;
        self.picker.pointer = ui.pointer();
        let count = rows(
            &self.picker.query,
            &self.picker.hosts,
            &self.picker.book.recent,
        )
        .len();
        let list_height = if count > 0 {
            count as f32 * 32. + 12.
        } else if self.picker.loaded {
            self.picker.empty_height.max(48.) + 12.
        } else {
            26.
        };
        let card_height = (80.
            + list_height
            + if self.picker.error.is_empty() {
                0.
            } else {
                28.
            })
        .min((window_height * 0.52).min(352.));
        ui.column()
            .w_fill()
            .h(card_height)
            .gap(0)
            .disabled(busy)
            .children(|ui| {
                let mut found = rows(
                    &self.picker.query,
                    &self.picker.hosts,
                    &self.picker.book.recent,
                );
                self.picker.active = self.picker.active.min(found.len().saturating_sub(1));
                if self
                    .picker
                    .input
                    .as_ref()
                    .is_some_and(|input| ui.is_focused(input))
                    && ui.input().preedit.is_empty()
                    && !busy
                    && !found.is_empty()
                {
                    if ui.take_key(Key::Down) {
                        self.picker.active = (self.picker.active + 1) % found.len();
                    }
                    if ui.take_key(Key::Up) {
                        self.picker.active = (self.picker.active + found.len() - 1) % found.len();
                    }
                    if ui.input().shift
                        && ui.take_key(Key::Delete)
                        && found[self.picker.active].removable
                    {
                        forget = Some(found[self.picker.active].target.clone());
                    }
                }
                let mut submitted = false;
                ui.row()
                    .w_fill()
                    .h(43)
                    .px(14)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        let icon = assets::icon(ui, "square-terminal", false);
                        ui.image(&icon).size(16, 16);
                        let old = self.picker.query.clone();
                        let input = ui
                            .text_input(&mut self.picker.query)
                            .unframed()
                            .placeholder(assets::t("ssh.host"))
                            .max_length(255)
                            .w_fill()
                            .response();
                        self.picker.input = Some(input);
                        if std::mem::take(&mut self.picker.focus) {
                            ui.focus(&input);
                        }
                        if old != self.picker.query {
                            query_changed = true;
                            self.picker.active = 0;
                            found = rows(
                                &self.picker.query,
                                &self.picker.hosts,
                                &self.picker.book.recent,
                            );
                        }
                        submitted = input.submitted();
                        ui.text(if busy {
                            assets::t("ssh.connecting")
                        } else {
                            "Esc".into()
                        })
                        .text_sm()
                        .muted();
                    });
                if submitted
                    && !busy
                    && let Some(row) = found.get(self.picker.active)
                {
                    choose = Some((row.target.clone(), ui.input().shift));
                }
                ui.separator();
                self.picker_error(ui);
                ui.scroll().fill().p(6).gap(0).children(|ui| {
                    for (index, row) in found.iter().enumerate() {
                        ui.key((&row.target, row.typed), |ui| {
                            let selected = index == self.picker.active;
                            let accent = assets::color(&assets::current_palette()["accent"]);
                            ui.row()
                                .w_fill()
                                .h(32)
                                .px(4)
                                .gap(4)
                                .items_center()
                                .bg(if selected {
                                    accent
                                } else {
                                    Color::hex(0).alpha(0.)
                                })
                                .rounded(8)
                                .children(|ui| {
                                    let icon = assets::icon_color_at(
                                        ui,
                                        if row.typed {
                                            "corner-down-left"
                                        } else {
                                            "server"
                                        },
                                        false,
                                        ui.theme().muted_foreground,
                                        14.,
                                    );
                                    let label = if row.typed {
                                        assets::t("ssh.connectTo").replace("{target}", &row.target)
                                    } else {
                                        row.target.clone()
                                    };
                                    let response = ui.action_row(&label, None, |ui, _| {
                                        let available = ui.available_width();
                                        let label_width = ui
                                            .font_system()
                                            .measure(Font::mono(13.), &label)
                                            .min(240.)
                                            .min(
                                                (available - 36.).max(0.)
                                                    * if row.detail.is_empty() { 1. } else { 0.6 },
                                            );
                                        ui.row()
                                            .w_fill()
                                            .h(32)
                                            .px(6)
                                            .gap(10)
                                            .items_center()
                                            .children(|ui| {
                                                ui.image(&icon).size(14, 14);
                                                if row.detail.is_empty() {
                                                    ui.text(&label)
                                                        .mono()
                                                        .text_size(13.)
                                                        .truncate()
                                                        .w_fill();
                                                } else {
                                                    ui.text(&label)
                                                        .mono()
                                                        .text_size(13.)
                                                        .truncate()
                                                        .w(label_width.ceil() + 2.);
                                                    ui.text(&row.detail)
                                                        .mono()
                                                        .text_size(12.)
                                                        .muted()
                                                        .truncate()
                                                        .w_fill();
                                                }
                                                if let Some(login) = self
                                                    .picker
                                                    .book
                                                    .login(&row.target)
                                                    .filter(|login| login.direct())
                                                {
                                                    let password =
                                                        matches!(login, Login::Password(_));
                                                    let method = assets::icon_color_at(
                                                        ui,
                                                        if password {
                                                            "rectangle-ellipsis"
                                                        } else {
                                                            "key-round"
                                                        },
                                                        false,
                                                        ui.theme().muted_foreground,
                                                        14.,
                                                    );
                                                    ui.image(&method).size(14, 14).aria_label(
                                                        assets::t(if password {
                                                            "ssh.password"
                                                        } else {
                                                            "ssh.privateKey"
                                                        }),
                                                    );
                                                }
                                            });
                                    });
                                    ui.tooltip(&response, &row.detail);
                                    if selected
                                        && (query_changed || previous_active != self.picker.active)
                                    {
                                        ui.scroll_into_view(&response);
                                    }
                                    if pointer_moved && response.hovered() {
                                        self.picker.active = index;
                                    }
                                    if response.clicked() {
                                        choose = Some((row.target.clone(), ui.input().shift));
                                    }
                                    if !row.typed && selected {
                                        if header_button(
                                            ui,
                                            "pencil",
                                            &assets::t("ssh.changeLogin"),
                                        ) {
                                            choose = Some((row.target.clone(), true));
                                        }
                                        if row.removable
                                            && header_button(
                                                ui,
                                                "trash-2",
                                                &assets::t("ssh.removeHost"),
                                            )
                                        {
                                            forget = Some(row.target.clone());
                                        }
                                    }
                                });
                        });
                    }
                    if self.picker.loaded && found.is_empty() {
                        ui.key("empty-hosts", |ui| {
                            let (_, response) = ui
                                .column()
                                .w_fill()
                                .px(10)
                                .py(16)
                                .children_with_response(|ui| {
                                    ui.text(assets::t("ssh.noHosts")).text_sm().muted().w_fill();
                                });
                            let height = response.rect().h;
                            if height > 0. && (height - self.picker.empty_height).abs() > 0.1 {
                                self.picker.empty_height = height;
                                ui.request_repaint_after(std::time::Duration::ZERO);
                            }
                        });
                    }
                    if !self.picker.loaded {
                        ui.spinner().size(14);
                    }
                });
                ui.separator();
                let label = assets::t("ssh.openConfig");
                let open_config = ui.action_row(label, None, |ui, response| {
                    let lit = response.hovered() || response.focused();
                    let accent = assets::color(&assets::current_palette()["accent"]);
                    let theme = ui.theme();
                    let ink = if lit {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    };
                    ui.row()
                        .w_fill()
                        .h(35)
                        .px(14)
                        .gap(8)
                        .items_center()
                        // The panel does not clip its children; its bottom corners are rounded.
                        .rounded_b(theme.radius)
                        .bg(if lit { accent } else { Color::hex(0).alpha(0.) })
                        .children(|ui| {
                            let icon = assets::icon_color_at(ui, "file-cog", false, ink, 14.);
                            ui.image(&icon).size(14, 14);
                            ui.text(label).text_sm().text_color(ink).truncate().w_fill();
                        });
                });
                if open_config.clicked() {
                    self.picker.native_pending = true;
                    let epoch = self.picker.epoch;
                    let tx = self.tx.clone();
                    let waker = ui.waker();
                    std::thread::spawn(move || {
                        let _ = tx.send(Event::Config(
                            epoch,
                            arco_ssh_terminal::open_config().map_err(|error| error.to_string()),
                        ));
                        waker.wake();
                    });
                }
            });
        if let Some(target) = forget {
            self.forget(ui, target);
        }
        if let Some((target, edit)) = choose {
            self.choose(ui, target, edit);
        }
    }
    fn picker_error(&self, ui: &mut Ui<'_>) {
        if !self.picker.error.is_empty() {
            let error = assets::color(&assets::current_palette()["error"]);
            ui.row()
                .w_fill()
                .h(28)
                .px(14)
                .items_center()
                .bg(error.alpha(0.05))
                .children(|ui| {
                    ui.text(&self.picker.error)
                        .text_sm()
                        .text_color(error)
                        .truncate()
                        .w_fill()
                        .tooltip(&self.picker.error);
                });
        }
    }
    fn login_form(&mut self, ui: &mut Ui<'_>, target: String, busy: bool) {
        ui.column().w_fill().gap(0).disabled(busy).children(|ui| {
            ui.row()
                .w_fill()
                .h(44)
                .px(6)
                .gap(8)
                .items_center()
                .children(|ui| {
                    if header_button(ui, "arrow-left", &assets::t("ssh.backToHosts")) {
                        self.picker.form = None;
                        self.password.clear();
                        self.picker.error.clear();
                        self.picker.focus = true;
                    }
                    let icon = assets::icon(ui, "server", false);
                    ui.image(&icon).size(14, 14);
                    ui.text(&target).mono().text_size(13.).truncate().w_fill();
                    ui.text("Esc").text_sm().muted();
                });
            ui.separator();
            let mut submit = false;
            ui.column().w_fill().px(14).py(12).gap(10).children(|ui| {
                let before = self.password_auth;
                let key =
                    assets::icon_color_at(ui, "key-round", false, ui.theme().muted_foreground, 14.);
                let lock = assets::icon_color_at(
                    ui,
                    "rectangle-ellipsis",
                    false,
                    ui.theme().muted_foreground,
                    14.,
                );
                let mut theme = ui.theme();
                theme.font_size = 12.;
                ui.with_theme(theme, |ui| {
                    ui.segmented(&mut self.password_auth)
                        .w_fill()
                        .aria_label(assets::t("ssh.authentication"))
                        .children(|group| {
                            group.item(false, assets::t("ssh.privateKey")).icon(&key);
                            group.item(true, assets::t("ssh.password")).icon(&lock);
                        });
                });
                if before != self.password_auth {
                    self.password.clear();
                    self.picker.focus = true;
                }
                if self.password_auth {
                    let saved = self.remember
                        && self.picker.book.login(&target) == Some(&Login::Password(true))
                        && self.password.is_empty();
                    let border = ui.theme().border_strong;
                    ui.row()
                        .w_fill()
                        .h(36)
                        .px(10)
                        .gap(8)
                        .border(1, border)
                        .rounded(8)
                        .items_center()
                        .children(|ui| {
                            ui.image(&lock).size(14, 14);
                            let response = ui
                                .text_input(&mut self.password)
                                .unframed()
                                .password()
                                .max_length(1023)
                                .w_fill()
                                .placeholder(if saved {
                                    "••••••••".into()
                                } else {
                                    assets::t("ssh.password")
                                })
                                .response();
                            if std::mem::take(&mut self.picker.focus) {
                                ui.focus(&response);
                            }
                            submit = response.submitted();
                            if saved {
                                ui.text(assets::t("ssh.savedPassword"))
                                    .text_size(11.)
                                    .muted();
                            }
                            ui.column().w(1).h(16).bg(border).children(|_| {});
                            ui.text(assets::t("ssh.rememberPassword")).text_sm();
                            ui.switch(&mut self.remember, "")
                                .size(32, 16)
                                .aria_label(assets::t("ssh.rememberPassword"));
                        });
                } else {
                    let border = ui.theme().border_strong;
                    ui.row()
                        .w_fill()
                        .h(36)
                        .px(10)
                        .border(1, border)
                        .rounded(8)
                        .gap(6)
                        .items_center()
                        .children(|ui| {
                            let icon = assets::icon_color_at(
                                ui,
                                "file-key",
                                false,
                                ui.theme().muted_foreground,
                                14.,
                            );
                            ui.image(&icon).size(14, 14);
                            let label = if self.identity.is_empty() {
                                assets::t("ssh.defaultIdentity")
                            } else {
                                self.identity
                                    .rsplit(['/', '\\'])
                                    .next()
                                    .unwrap_or("")
                                    .into()
                            };
                            ui.text(label)
                                .text_sm()
                                .mono()
                                .truncate()
                                .w_fill()
                                .tooltip(&self.identity);
                            if !self.identity.is_empty()
                                && header_button(ui, "x", &assets::t("ssh.clearIdentity"))
                            {
                                self.identity.clear();
                            }
                            if ui
                                .button(assets::t("ssh.chooseIdentity"))
                                .small()
                                .ghost()
                                .clicked()
                            {
                                self.picker.native_pending = true;
                                let epoch = self.picker.epoch;
                                let tx = self.tx.clone();
                                let waker = ui.waker();
                                std::thread::spawn(move || {
                                    let identity = rfd::FileDialog::new()
                                        .pick_file()
                                        .map(|path| path.to_string_lossy().into_owned());
                                    let _ = tx.send(Event::Identity(epoch, identity));
                                    waker.wake();
                                });
                            }
                        });
                }
            });
            self.picker_error(ui);
            ui.separator();
            ui.row()
                .w_fill()
                .px(14)
                .py(8)
                .items_center()
                .children(|ui| {
                    ui.spacer();
                    let icon = assets::icon_color_at(
                        ui,
                        "corner-down-left",
                        false,
                        ui.theme().accent_foreground,
                        16.,
                    );
                    let mut theme = ui.theme();
                    theme.control_height_sm = 28.;
                    theme.font_size_sm = 14.;
                    let response = ui.with_theme(theme, |ui| {
                        let response = ui
                            .button(assets::t(if busy {
                                "ssh.connecting"
                            } else {
                                "ssh.connect"
                            }))
                            .small()
                            .primary()
                            .icon_end(&icon)
                            .icon_size(16.)
                            .disabled(self.tabs.len() >= 8)
                            .response();
                        response
                    });
                    if !self.password_auth && std::mem::take(&mut self.picker.focus) {
                        ui.focus(&response);
                    }
                    submit |= response.clicked();
                });
            if submit && !busy {
                let login = if self.password_auth {
                    Login::Password(self.remember)
                } else {
                    Login::Key((!self.identity.is_empty()).then(|| self.identity.clone()))
                };
                let password = Some(std::mem::take(&mut self.password))
                    .filter(|text| !text.is_empty() && self.password_auth);
                self.start(ui, target, login, password);
            }
        });
    }
}

pub(super) fn terminal_background(prefs: &serde_json::Value) -> u32 {
    crate::appearance::ssh_background(prefs)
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
    #[test]
    fn keyboard_navigation_keeps_a_long_host_list_visible_under_a_stationary_pointer() {
        let app = Conversation::default();
        let title = assets::text(&app.product.prefs, "ssh.title");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.click(Role::Button, &title);
        d.frame();
        // Replace the async configuration result with a deterministic long list.
        d.app.0.ssh.picker.epoch += 1;
        d.app.0.ssh.picker.hosts = (0..25)
            .map(|index| arco_ssh_terminal::Host {
                alias: format!("host-{index:02}"),
                detail: String::new(),
            })
            .collect();
        d.app.0.ssh.picker.loaded = true;
        d.frame();
        d.ctx.input.pointer = Some(crate::test_driver::center(&d.node(Role::Button, "host-00")));
        d.frame();
        d.frame();
        d.key(Key::Down);
        assert_eq!(d.app.0.ssh.picker.active, 1);
        for _ in 0..23 {
            d.key(Key::Down);
        }
        d.frame();
        assert_eq!(d.app.0.ssh.picker.active, 24);
        let row = d.node(Role::Button, "host-24").bounds().unwrap();
        assert!(
            row.y0 >= 92. && row.y1 <= 364.,
            "Selected row must be visible: {row:?}"
        );
        d.key(Key::Enter);
        assert_eq!(d.app.0.ssh.picker.form.as_deref(), Some("host-24"));
    }
    #[test]
    fn host_navigation_does_not_steal_keys_from_the_main_composer() {
        use cpui::accesskit::{Action, ActionRequest, TreeId};
        let mut app = crate::render_tests::conversation_fixture();
        app.product.prefs["sshRecent"] = serde_json::json!(["first", "last"]);
        let title = assets::text(&app.product.prefs, "ssh.title");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.click(Role::Button, &title);
        d.frame();
        let editor = d.id(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel"),
        );
        assert!(d.ctx.accessibility_action(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: editor,
            data: None
        }));
        d.frame();
        let active = d.app.0.ssh.picker.active;
        let recent = d.app.0.ssh.picker.book.recent.clone();
        d.key(Key::Down);
        d.ctx.input.shift = true;
        d.key(Key::Delete);
        assert_eq!(d.app.0.ssh.picker.active, active);
        assert_eq!(d.app.0.ssh.picker.book.recent, recent);
    }
    #[test]
    fn a_collapsed_pane_does_not_reopen_for_a_late_failed_start() {
        let mut app = Conversation::default();
        app.ssh.pending = Some(7);
        app.ssh.tabs.push(Tab {
            id: 7,
            title: "late".into(),
            login: Some(Login::Key(None)),
            ..Default::default()
        });
        app.ssh.open = false;
        app.ssh
            .tx
            .send(Event::Connected(7, Err("late failure".into())))
            .unwrap();
        app.poll_ssh();
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        assert!(!d.app.0.ssh.open);
        assert!(!d.app.0.ssh.picker.open);
        assert!(d.app.0.ssh.pending.is_none());
        assert!(d.app.0.ssh.tabs.is_empty());
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog)
        );
    }
    #[test]
    fn form_escape_leaves_a_higher_modal_in_charge() {
        struct Layered {
            app: Conversation,
            open_above: bool,
        }
        impl App for Layered {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.app.render(ui);
                if std::mem::take(&mut self.open_above) {
                    ui.open_dialog("above-ssh");
                }
                ui.dialog("above-ssh").title("Above SSH").children(|ui| {
                    ui.button("Above action");
                });
            }
        }
        let mut app = Conversation::default();
        app.product.prefs["sshRecent"] = serde_json::json!(["form-target"]);
        let title = assets::text(&app.product.prefs, "ssh.title");
        let mut d = crate::test_driver::Driver::with_size(
            Layered {
                app,
                open_above: false,
            },
            1152.,
            720.,
        );
        d.click(Role::Button, &title);
        d.frame();
        d.key(Key::Enter);
        d.frame();
        assert_eq!(d.app.app.ssh.picker.form.as_deref(), Some("form-target"));
        d.app.open_above = true;
        d.frame();
        d.frame();
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog && node.is_modal())
        );
        d.key(Key::Escape);
        d.frame();
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog && node.is_modal())
        );
        assert_eq!(d.app.app.ssh.picker.form.as_deref(), Some("form-target"));
        assert!(d.app.app.ssh.picker.open);
    }
    #[test]
    fn hidden_poll_flushes_preference_updates_without_rendering() {
        let mut app = Conversation::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.product.ready = true;
        app.product.visible = false;
        app.product.prefs = serde_json::json!({"language":"zh","futureSetting":{"keep":true}});
        app.ssh.preferences.extend([
            ("sshRecent", serde_json::json!(["saved"])),
            (
                "sshLogins",
                serde_json::json!({"saved":{"auth":"private_key"}}),
            ),
        ]);
        app.poll_ssh();
        assert_eq!(app.product.prefs["sshRecent"], serde_json::json!(["saved"]));
        let mut saved = Vec::new();
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::Rpc(id, method, params) = command {
                if method == "prefs.set" {
                    saved.push(params);
                    app.receive_reply(id, serde_json::json!({}));
                }
            }
        }
        assert_eq!(saved.len(), 2);
        assert_eq!(saved.last().unwrap()["prefs"]["language"], "zh");
        assert_eq!(
            saved.last().unwrap()["prefs"]["futureSetting"]["keep"],
            true
        );
        assert_eq!(
            saved.last().unwrap()["prefs"]["sshRecent"],
            serde_json::json!(["saved"])
        );
        assert!(
            saved
                .iter()
                .any(|params| params["prefs"]["sshLogins"]["saved"]["auth"] == "private_key")
        );
    }
    #[test]
    fn host_picker_keeps_main_offset_query_navigation_form_back_and_outside_dismissal() {
        let mut app = Conversation::default();
        app.product.prefs["sshRecent"] = serde_json::json!(["first", "last"]);
        let title = assets::text(&app.product.prefs, "ssh.title");
        let back = assets::text(&app.product.prefs, "ssh.backToHosts");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        d.frame();
        d.click(Role::Button, &title);
        d.frame();
        assert!(d.app.0.ssh.picker.open);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::Dialog && !node.is_modal())
        );
        // Window-local top 48, centered within the main area to the right of 256.
        let input = d
            .nodes()
            .into_iter()
            .find(|(_, node)| node.role() == Role::TextInput)
            .unwrap()
            .1;
        let bounds = input.bounds().unwrap();
        assert!(
            bounds.x0 >= 416. && bounds.y0 >= 48. && bounds.y1 <= 94.,
            "{bounds:?}"
        );
        d.key(Key::Down);
        d.key(Key::Enter);
        assert_eq!(d.app.0.ssh.picker.form.as_deref(), Some("last"));
        d.frame();
        assert!(d.nodes().iter().any(|(_,node)| node.role() == Role::Button && node.label() == Some(back.as_str())));
        d.key(Key::Escape);
        d.frame();
        assert!(d.app.0.ssh.picker.open);
        assert!(d.app.0.ssh.picker.form.is_none());
        d.ctx.input.pointer = Some((300., 200.));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        assert!(!d.app.0.ssh.picker.open);
        assert!(d.app.0.ssh.tabs.is_empty());
    }
    #[test]
    fn picker_results_are_epoch_owned_and_a_failed_start_does_not_save_a_login() {
        let mut terminals = Terminals::default();
        terminals.picker.epoch = 4;
        terminals.picker.native_pending = true;
        terminals.picker_event(Event::Identity(3, Some("stale key".into())));
        terminals.picker_event(Event::Hosts(
            3,
            vec![arco_ssh_terminal::Host {
                alias: "stale".into(),
                detail: String::new(),
            }],
        ));
        assert!(terminals.identity.is_empty());
        assert!(terminals.picker.hosts.is_empty());
        assert!(terminals.picker.native_pending);
        terminals.picker_event(Event::Identity(4, Some("current key".into())));
        assert_eq!(terminals.identity, "current key");
        assert!(!terminals.picker.native_pending);
        terminals.tabs.push(Tab {
            id: 8,
            title: "missing".into(),
            login: Some(Login::Key(Some("missing key".into()))),
            ..Default::default()
        });
        terminals.pending = Some(8);
        terminals.open = true;
        terminals
            .tx
            .send(Event::Connected(8, Err("identity missing".into())))
            .unwrap();
        terminals.poll();
        assert!(terminals.tabs.is_empty());
        assert_eq!(terminals.pending, None);
        assert!(terminals.preferences.is_empty());
        assert_eq!(terminals.picker.form.as_deref(), Some("missing"));
        assert_eq!(terminals.picker.error, "identity missing");
        assert!(terminals.picker.open);
    }
    #[test]
    fn terminal_default_follows_palette_and_custom_background_is_strict_hex() {
        for dark in [false, true] {
            let prefs = serde_json::json!({"themeId":"default"});
            assets::set_current(&prefs, dark);
            let expected = assets::color(&assets::current_palette()["background"]);
            let actual = Color::hex(terminal_background(&prefs));
            assert!((expected.r - actual.r).abs() < 0.004);
            assert!((expected.g - actual.g).abs() < 0.004);
            assert!((expected.b - actual.b).abs() < 0.004);
            assert_eq!(
                terminal_background(&serde_json::json!({"sshBackground":"#123AbC"})),
                0x123abc
            );
            assert_eq!(
                terminal_background(&serde_json::json!({"sshBackground":"#1234"})),
                terminal_background(&prefs)
            );
        }
    }
}
