use super::*;

impl Workspace {
    pub(super) fn header(&mut self, ui: &mut Ui<'_>, op: &mut Option<Operation>) -> bool {
        let loading = self.loading();
        let v = &self.view;
        let mut close = false;
        let muted = ui.theme().muted_foreground;
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            if !v.online {
                let label = if self.rename.is_some() {
                    tr("重命名", "Rename")
                } else if loading {
                    tr("连接中…", "Connecting…")
                } else if !v.host.is_empty() {
                    &v.host
                } else {
                    tr("添加设备", "Add device")
                };
                close = assets::button(ui, "arrow-left", tr("返回本机", "Return to local"));
                ui.text(label).font_medium().w_fill().truncate();
                return;
            }
            let compact = ui.available_width() < 520.;
            icon(ui, "monitor", 16., token("infoForeground"));
            let chars = if compact { 6 } else { 15 };
            let mut label = v.host.chars().take(chars).collect::<String>();
            if label != v.host {
                label.push('…');
            }
            ui.text(label).font_medium().tooltip(&v.host);
            icon(ui, "chevron-right", 14., muted);
            if v.project.is_empty() {
                ui.text(tr("项目", "Projects")).font_medium();
            } else {
                let project = v.projects.iter().find(|p| p.id == v.project).map_or_else(
                    || v.project.rsplit(['/', '\\']).next().unwrap_or(""),
                    |p| p.title.as_str(),
                );
                if !compact {
                    let label = project.chars().take(12).collect::<String>();
                    if ui
                        .button(label)
                        .ghost()
                        .small()
                        .tooltip(&v.project)
                        .clicked()
                    {
                        *op = Some(Operation::Projects)
                    }
                    icon(ui, "chevron-right", 14., muted);
                }
                let title = if v.thread.is_empty() {
                    tr("新会话", "New chat")
                } else {
                    &v.title
                };
                ui.text(title)
                    .font_medium()
                    .w_fill()
                    .truncate()
                    .tooltip(title);
            }
            if v.project.is_empty() {
                ui.spacer();
            }
            if self.busy && !compact {
                ui.text(tr("处理中…", "Working…")).text_size(12.).muted();
            }
            if !v.project.is_empty() {
                let trigger = more(ui);
                ui.dropdown_menu(&trigger).children(|ui| {
                    if ui
                        .menu_item(tr("查看文件或差异", "Preview file or diff"))
                        .clicked()
                    {
                        self.show_files = !self.show_files;
                    }
                    if ui.menu_item(tr("新会话", "New chat")).clicked() {
                        *op = Some(Operation::Project {
                            path: v.project.clone(),
                        })
                    }
                    if ui.menu_item(tr("所有项目", "All projects")).clicked() {
                        *op = Some(Operation::Projects)
                    }
                });
            }
            close |= assets::button(ui, "arrow-left", tr("返回本机", "Return to local"));
        });
        close
    }

    pub(super) fn form(&mut self, ui: &mut Ui<'_>, height: f32, op: &mut Option<Operation>) {
        let space = ((height - 300.) * 0.39).max(8.);
        ui.scroll()
            .w_fill()
            .max_h(height)
            .pt(space)
            .px(6)
            .gap(16)
            .children(|ui| {
                device_pair(ui);
                if let Some(error) = self.view.failure {
                    ui.text(failure(error))
                        .text_size(13.)
                        .text_color(token("errorForeground"))
                        .w_fill()
                        .text_align(cpui::Align::Center);
                }
                if !self.view.origin.is_empty() {
                    self.pairing(ui, op);
                    return;
                }
                if let Some((id, name)) = &mut self.rename {
                    let mut done = false;
                    ui.row().gap(6).w_fill().children(|ui| {
                        let submit = ui
                            .text_input(name)
                            .w_fill()
                            .aria_label(tr("电脑名称", "Computer name"))
                            .submitted();
                        if ui.button(tr("保存", "Save")).primary().clicked() || submit {
                            *op = Some(Operation::Rename {
                                id: id.clone(),
                                name: name.clone(),
                            });
                            done = true;
                        }
                        done |= assets::button(ui, "x", tr("取消", "Cancel"));
                    });
                    if done {
                        self.rename = None
                    }
                } else {
                    self.invitation_input(ui, op);
                }
            });
    }

    fn pairing(&mut self, ui: &mut Ui<'_>, op: &mut Option<Operation>) {
        let v = &self.view;
        let comparing = !v.fingerprint.is_empty();
        if comparing {
            invitation_title(
                ui,
                tr("核对配对码", "Compare pairing codes"),
                tr(
                    "两台电脑上的配对码一致时，请在另一台电脑上允许连接。",
                    "Approve on the other computer only if both codes match.",
                ),
            );
        } else {
            invitation_title(
                ui,
                tr("确认中继地址", "Confirm relay address"),
                tr(
                    "请核对另一台电脑上显示的地址。",
                    "Check the address on the other computer.",
                ),
            );
        }
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .items_center()
            .p(16)
            .rounded(14)
            .border(1, theme.border)
            .bg(theme.surface)
            .gap(8)
            .children(|ui| {
                if comparing {
                    ui.text(&v.fingerprint)
                        .mono()
                        .text_size(22.)
                        .font_semibold()
                        .w_fill()
                        .text_align(cpui::Align::Center);
                }
                ui.text(&v.origin)
                    .text_size(if comparing { 13. } else { 15. })
                    .w_fill()
                    .text_align(cpui::Align::Center)
                    .selectable();
            });
        ui.row().w_fill().justify_center().gap(10).children(|ui| {
            if ui.button(tr("取消", "Cancel")).ghost().clicked() {
                if self.busy {
                    self.restart = true
                } else {
                    *op = Some(Operation::Hosts)
                }
            }
            if !comparing
                && ui
                    .button(tr("确认配对", "Pair computer"))
                    .primary()
                    .disabled(self.busy)
                    .clicked()
            {
                *op = Some(Operation::Pair)
            }
        });
    }

    fn invitation_input(&mut self, ui: &mut Ui<'_>, op: &mut Option<Operation>) {
        invitation_title(
            ui,
            tr("连接另一台电脑", "Connect another computer"),
            tr(
                "在那台电脑上点「添加设备」，复制邀请。",
                "Choose Add device on the other computer and copy the invitation.",
            ),
        );
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(54)
            .pl(16)
            .pr(10)
            .gap(10)
            .items_center()
            .rounded(15)
            .bg(theme.surface)
            .border(1, theme.border)
            .shadow_sm()
            .children(|ui| {
                icon(ui, "device-clipboard", 18., theme.muted_foreground);
                let label = tr("在这里粘贴邀请", "Paste invitation here");
                let submitted = ui
                    .text_input(&mut self.input)
                    .password()
                    .unframed()
                    .w_fill()
                    .max_length(4097)
                    .aria_label(label)
                    .placeholder(label)
                    .submitted();
                let empty = self.input.is_empty();
                let button = if empty {
                    tr("粘贴", "Paste")
                } else {
                    tr("继续", "Continue")
                };
                let mut colors = theme;
                colors.secondary = theme.surface.mix(token("info"), 0.09);
                colors.secondary_foreground = token("infoForeground");
                let busy = self.loading();
                let clicked =
                    ui.with_theme(colors, |ui| ui.button(button).disabled(busy).clicked());
                if (clicked || submitted) && !busy {
                    if empty {
                        self.input = ui.clipboard_text().unwrap_or_default()
                    }
                    if !self.input.trim().is_empty() {
                        let input = std::mem::take(&mut self.input);
                        *op = Some(Operation::Inspect {
                            offer: invitation_package(&input).unwrap_or_default().to_string(),
                        });
                    }
                }
            });
        ui.row()
            .w_fill()
            .items_center()
            .justify_center()
            .gap(6)
            .children(|ui| {
                icon(ui, "lock", 13., theme.muted_foreground);
                ui.text(tr(
                    "仅在对方确认后连接",
                    "Connection requires approval on the other computer",
                ))
                .text_size(12.)
                .muted();
            });
    }
}

fn invitation_title(ui: &mut Ui<'_>, title: &str, help: &str) {
    ui.column().w_fill().gap(9).pb(6).children(|ui| {
        ui.text(title)
            .text_size(23.)
            .font_semibold()
            .w_fill()
            .text_align(cpui::Align::Center);
        ui.text(help)
            .text_size(14.)
            .muted()
            .w_fill()
            .text_align(cpui::Align::Center);
    });
}

fn device_pair(ui: &mut Ui<'_>) {
    let theme = ui.theme();
    let muted = theme.muted_foreground;
    let device = |ui: &mut Ui<'_>, name: &str, color: cpui::Color| {
        ui.row()
            .w(60)
            .h(60)
            .rounded(17)
            .bg(theme.surface)
            .border(1, theme.border)
            .items_center()
            .justify_center()
            .shadow_sm()
            .children(|ui| icon(ui, name, 30., color));
    };
    let dash = |ui: &mut Ui<'_>| {
        for _ in 0..3 {
            ui.row().w(4).h(1).bg(muted.alpha(0.45)).children(|_| {});
        }
    };
    ui.row()
        .w_fill()
        .py(8)
        .gap(5)
        .items_center()
        .justify_center()
        .children(|ui| {
            device(ui, "monitor", token("info"));
            dash(ui);
            icon(ui, "device-link", 20., muted);
            dash(ui);
            device(
                ui,
                "device-laptop",
                if theme.is_dark() {
                    cpui::Color::hex(0xb398ff)
                } else {
                    cpui::Color::hex(0x8063d9)
                },
            );
        });
}

// Only extract the fragment. Never open the supplied link or use it as a relay endpoint.
fn invitation_package(input: &str) -> Option<&str> {
    let input = input.trim();
    if input.len() > 4096 {
        return None;
    }
    if input.starts_with("ARCO1.") {
        return Some(input);
    }
    let (site, raw) = input.split_once('#')?;
    let url = reqwest::Url::parse(site).ok()?;
    if url.scheme() != "https"
        || url.path() != "/relay.html"
        || url.query().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || !raw.starts_with("ARCO1.")
        || site.contains(['@', '\\'])
        || site.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(raw)
}

#[test]
fn relay_invitation_accepts_only_native_or_trusted_site_format() {
    assert_eq!(invitation_package(" ARCO1.example "), Some("ARCO1.example"));
    assert_eq!(
        invitation_package("https://web.example/relay.html#ARCO1.example"),
        Some("ARCO1.example")
    );
    for invalid in [
        "http://example/relay.html#ARCO1.example",
        "https://example/x#ARCO1.example",
        "https://example/relay.html?token=x#ARCO1.example",
        "https://u@example/relay.html#ARCO1.example",
    ] {
        assert!(invitation_package(invalid).is_none());
    }
}
