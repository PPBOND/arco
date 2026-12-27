use super::*;
#[derive(Default)]
struct HostActions {
    choose: Option<(String, bool)>,
    forget: Option<String>,
    previous_active: usize,
    pointer_moved: bool,
    query_changed: bool,
}

impl Terminals {
    pub(super) fn host_list(&mut self, ui: &mut Ui<'_>, window_height: f32, busy: bool) {
        let mut actions = HostActions {
            previous_active: self.picker.active,
            pointer_moved: ui.pointer() != self.picker.pointer,
            ..HostActions::default()
        };
        self.picker.pointer = ui.pointer();
        let mut found = self
            .host_rows
            .take()
            .unwrap_or_else(|| self.matching_hosts());
        let card_height = self.host_height(found.len(), window_height);
        ui.column()
            .w_fill()
            .h(card_height)
            .gap(0)
            .disabled(busy)
            .children(|ui| {
                actions.forget = self.host_keys(ui, &found, busy);
                let (submitted, changed) = self.query_field(ui, busy);
                if changed {
                    actions.query_changed = true;
                    self.picker.active = 0;
                    found = self.matching_hosts();
                }
                if submitted
                    && !busy
                    && let Some(row) = found.get(self.picker.active)
                {
                    actions.choose = Some((row.target.clone(), ui.input().shift));
                }
                ui.separator();
                self.picker_error(ui);
                ui.scroll().fill().p(6).gap(0).children(|ui| {
                    let accent = assets::color(&assets::current_palette()["accent"]);
                    for (index, row) in found.iter().enumerate() {
                        self.host_row(ui, index, row, accent, &mut actions);
                    }
                    self.host_placeholder(ui, found.is_empty());
                });
                self.open_config_row(ui);
            });
        self.host_rows = Some(found);
        if self.picker.native_pending {
            return;
        }
        if let Some(target) = actions.forget {
            self.forget(ui, target);
        } else if let Some((target, edit)) = actions.choose {
            self.choose(ui, target, edit);
        }
    }

    pub(super) fn matching_hosts(&self) -> Vec<Row> {
        rows(
            &self.picker.query,
            &self.picker.hosts,
            &self.picker.book.recent,
        )
    }
    fn host_height(&self, count: usize, window_height: f32) -> f32 {
        let list_height = if count > 0 {
            count as f32 * 32. + 12.
        } else if self.picker.loaded {
            self.picker.empty_height.max(48.) + 12.
        } else {
            26.
        };
        (80. + list_height
            + if self.picker.error.is_empty() {
                0.
            } else {
                28.
            })
        .min((window_height * 0.52).min(352.))
    }
    fn host_keys(&mut self, ui: &mut Ui<'_>, found: &[Row], busy: bool) -> Option<String> {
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
            // Windows maps Shift+Delete to Cut. Ctrl+X must still edit the query.
            if ui
                .input()
                .shortcuts
                .contains(&cpui::Shortcut::new(Key::Delete).shift())
            {
                ui.take_key(Key::Cut);
                ui.take_key(Key::Delete);
                let row = &found[self.picker.active];
                return (self.picker.loaded && row.removable).then(|| row.target.clone());
            }
        }
        None
    }
    fn query_field(&mut self, ui: &mut Ui<'_>, busy: bool) -> (bool, bool) {
        let mut changed = false;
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
                changed = input.changed();
                submitted = input.submitted();
                if busy {
                    crate::activity::loading(ui, 14.);
                } else {
                    ui.text("Esc").text_sm().muted();
                }
            });
        (submitted, changed)
    }
    fn host_row(
        &mut self,
        ui: &mut Ui<'_>,
        index: usize,
        row: &Row,
        accent: Color,
        actions: &mut HostActions,
    ) {
        ui.key((&row.target, row.typed), |ui| {
            let selected = index == self.picker.active;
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
                    let response = self.host_link(ui, row);
                    ui.tooltip(&response, &row.detail);
                    if selected
                        && (actions.query_changed || actions.previous_active != self.picker.active)
                    {
                        ui.scroll_into_view(&response);
                    }
                    if actions.pointer_moved && response.hovered() {
                        self.picker.active = index;
                    }
                    if response.clicked() {
                        actions.choose = Some((row.target.clone(), ui.input().shift));
                    }
                    if !row.typed && selected {
                        self.host_buttons(ui, row, actions);
                    }
                });
        });
    }
    fn host_buttons(&self, ui: &mut Ui<'_>, row: &Row, actions: &mut HostActions) {
        if header_button(ui, "pencil", assets::t("ssh.changeLogin")) {
            actions.choose = Some((row.target.clone(), true));
        }
        if self.picker.loaded
            && row.removable
            && header_button(ui, "trash-2", assets::t("ssh.removeHost"))
        {
            actions.forget = Some(row.target.clone());
        }
    }
    fn host_link(&self, ui: &mut Ui<'_>, row: &Row) -> cpui::Response {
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
        let typed_label;
        let label = if row.typed {
            typed_label = assets::t("ssh.connectTo").replace("{target}", &row.target);
            typed_label.as_str()
        } else {
            row.target.as_str()
        };
        ui.action_row(label, None, |ui, _| {
            let label_width = if row.detail.is_empty() {
                0.
            } else {
                let available = ui.available_width();
                ui.font_system()
                    .measure(Font::mono(13.), label)
                    .min(240.)
                    .min((available - 36.).max(0.) * 0.6)
            };
            ui.row()
                .w_fill()
                .h(32)
                .px(6)
                .gap(10)
                .items_center()
                .children(|ui| {
                    ui.image(&icon).size(14, 14);
                    if row.detail.is_empty() {
                        ui.text(label).mono().text_size(13.).truncate().w_fill();
                    } else {
                        ui.text(label)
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
                    self.login_icon(ui, row);
                });
        })
    }
    fn login_icon(&self, ui: &mut Ui<'_>, row: &Row) {
        if let Some(login) = self
            .picker
            .book
            .login(&row.target)
            .filter(|login| login.direct())
        {
            let password = matches!(login, Login::Password(_));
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
            ui.image(&method)
                .size(14, 14)
                .aria_label(assets::t(if password {
                    "ssh.password"
                } else {
                    "ssh.privateKey"
                }));
        }
    }
    fn host_placeholder(&mut self, ui: &mut Ui<'_>, empty: bool) {
        if self.picker.loaded && empty {
            ui.key("empty-hosts", |ui| {
                let (_, response) =
                    ui.column()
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
            crate::activity::loading(ui, 14.);
        }
    }
    fn open_config_row(&mut self, ui: &mut Ui<'_>) {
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
    }
}

#[test]
fn shift_delete_forgets_the_active_host_but_ctrl_x_only_cuts_text() {
    struct Keys(Terminals, Option<String>);
    impl cpui::App for Keys {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let found = self.0.matching_hosts();
            if let Some(target) = self.0.host_keys(ui, &found, false) {
                self.1 = Some(target);
                assert!(!ui.input().keys.contains(&Key::Cut));
            }
            self.0.query_field(ui, false);
        }
    }
    let mut terminals = Terminals::default();
    terminals.picker.book.recent.push("work".into());
    terminals.picker.focus = true;
    let mut d = crate::test_driver::Driver::new(Keys(terminals, None));
    let remove = cpui::Shortcut::new(Key::Delete).shift();
    d.ctx.input.push_shortcut(remove);
    d.frame();
    assert!(d.app.1.is_none());
    d.app.0.picker.loaded = true;
    d.ctx.input.push_shortcut(cpui::Shortcut::new('x').ctrl());
    d.frame();
    assert!(d.app.1.is_none());
    d.ctx.input.push_shortcut(remove);
    d.frame();
    assert_eq!(d.app.1.as_deref(), Some("work"));
}
