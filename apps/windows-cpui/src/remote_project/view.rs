use super::{Action, ID, Page, Picker, Ui};

impl Picker {
    pub(super) fn filter(&mut self) {
        let names = match &self.page {
            Page::Directory { names, .. } | Page::Hosts(names) => names,
            _ => return,
        };
        let q = self.search.to_lowercase();
        self.hits.clear();
        self.hits.extend(
            names
                .iter()
                .enumerate()
                .filter_map(|(i, n)| (q.is_empty() || n.to_lowercase().contains(&q)).then_some(i)),
        );
    }

    pub(super) fn view(&mut self, ui: &mut Ui<'_>, zh: bool) -> Option<Action> {
        let mut action = None;
        let (w, h) = ui.window_size();
        let title = if zh { "打开项目" } else { "Open project" };
        if matches!(self.page, Page::Location) && self.request.is_none() {
            return self.location(ui, zh, title);
        }
        ui.dialog(ID)
            .title(title)
            .w((w - 36.).clamp(260., 510.))
            .children(|ui| {
                if self.request.is_some() {
                    ui.text(if zh {
                        "正在连接…"
                    } else {
                        "Connecting…"
                    })
                    .muted();

                } else {
                    action = self.browse(ui, zh, (h - 390.).clamp(68., 280.));
                    let hint=if zh {
                        "将在受信任的 Linux x64 主机缓存并运行 Arco，使用远端账户和工具。"
                    }else{
                        "Runs a cached Arco helper on a trusted Linux x64 host using its accounts and tools."
                    };
                    ui.text(hint).text_sm().muted().w_fill();
                }
                if let Some(e) = self.error {
                    ui.text(message(e, zh)).w_fill().text_sm();
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui
                        .button(if zh { "取消" } else { "Cancel" })
                        .ghost()
                        .clicked()
                    {
                        action = Some(Action::Cancel)
                    }
                    if let Page::Directory { host, path, .. } = &self.page
                        && ui
                            .button(if zh { "打开此目录" } else { "Open folder" })
                            .primary()
                            .disabled(self.path != *path || self.request.is_some())
                            .clicked()
                    {
                        action = Some(Action::Open(host.clone(), path.clone()))
                    }
                });
            });
        action
    }

    fn browse(&mut self, ui: &mut Ui<'_>, zh: bool, height: f32) -> Option<Action> {
        let mut action = None;
        if let Page::Directory { host, path, .. } = &self.page {
            ui.row().gap(6).w_fill().items_center().children(|ui| {
                if ui.button(host).outline().small().clicked() {
                    action = Some(Action::Hosts)
                }
                if ui
                    .button(if zh { "上级" } else { "Up" })
                    .disabled(path == "/")
                    .small()
                    .clicked()
                {
                    let parent = path.rsplit_once('/').map(|p| p.0).unwrap_or("");
                    action = Some(Action::List(
                        host.clone(),
                        if parent.is_empty() {
                            "/".into()
                        } else {
                            parent.into()
                        },
                    ));
                }
            });
            ui.row().w_fill().gap(6).children(|ui| {
                ui.text_input(&mut self.path)
                    .w_fill()
                    .max_length(4096)
                    .aria_label(if zh { "远程路径" } else { "Remote path" });
                if ui.button(if zh { "前往" } else { "Go" }).clicked() {
                    action = Some(Action::List(host.clone(), self.path.clone()));
                }
            });
        } else {
            ui.text(if zh {
                "SSH 主机 · ~/.ssh/config"
            } else {
                "SSH hosts · ~/.ssh/config"
            })
            .muted();
            if self.error.is_some()
                && ui
                    .button(if zh {
                        "返回主机列表"
                    } else {
                        "All hosts"
                    })
                    .clicked()
            {
                return Some(Action::Hosts);
            }
        }
        self.search_box(ui, zh);
        action.or_else(|| self.rows(ui, zh, height))
    }
    fn search_box(&mut self, ui: &mut Ui<'_>, zh: bool) {
        if ui
            .text_input(&mut self.search)
            .w_fill()
            .placeholder(if zh { "筛选" } else { "Filter" })
            .changed()
        {
            self.filter()
        }
    }

    fn rows(&self, ui: &mut Ui<'_>, zh: bool, height: f32) -> Option<Action> {
        let (names, location) = match &self.page {
            Page::Hosts(names) => (names, None),
            Page::Directory {
                names, host, path, ..
            } => (names, Some((host, path))),
            _ => return None,
        };
        if self.hits.is_empty() {
            ui.text(if zh { "没有匹配项" } else { "No matches" })
                .muted();
        }
        let mut next = None;
        ui.key((location, self.search.as_str()), |ui| {
            ui.list(self.hits.len())
                .row_height(34)
                .h(height)
                .show(|ui, i| {
                    let name = &names[self.hits[i]];
                    let row = ui.action_row(name, None, |ui, response| {
                        let bg = ui
                            .theme()
                            .muted
                            .alpha(if response.hovered() { 1. } else { 0. });
                        ui.row()
                            .h(32)
                            .px(8)
                            .gap(9)
                            .items_center()
                            .w_fill()
                            .rounded(7)
                            .bg(bg)
                            .children(|ui| {
                                if location.is_some() {
                                    crate::assets::project_folder(ui, 16.);
                                }
                                ui.text(name).truncate().w_fill();
                                ui.text("›").muted();
                            });
                    });
                    ui.tooltip(&row, name);
                    if row.clicked() {
                        next = Some(match location {
                            Some((host, path)) => Action::List(
                                host.clone(),
                                format!("{}/{name}", path.trim_end_matches('/')),
                            ),
                            None => Action::List(name.clone(), "/".into()),
                        });
                    }
                });
        });
        next
    }
}

fn message(code: &str, zh: bool) -> &'static str {
    let (cn, en) = match code {
        "path" => (
            "请输入兼容 Windows 的绝对目录路径。",
            "Use an absolute Windows-compatible remote path.",
        ),
        "launch" => (
            "无法启动远程窗口，请使用含 Linux Helper 的版本。",
            "Could not launch the window. Use a build with the Linux helper.",
        ),
        "read" => (
            "目录不可读或过大，请重新选择。",
            "Directory inaccessible or too large.",
        ),
        _ => (
            "连接失败。请检查 OpenSSH 配置、密钥及已信任的主机指纹。",
            "Check OpenSSH config, keys and trusted host fingerprints.",
        ),
    };
    if zh { cn } else { en }
}

impl Picker {
    fn location(&self, ui: &mut Ui<'_>, zh: bool, title: &str) -> Option<Action> {
        let mut action = None;
        let width = (ui.window_size().0 - 32.).clamp(252., 428.);
        ui.dialog(ID)
            .title(title)
            .w(width)
            .compact()
            .children(|ui| {
                ui.column().w_fill().p(16).gap(10).children(|ui| {
                    ui.row().w_fill().pl(4).pb(2).items_center().children(|ui| {
                        ui.text(title).text_size(17.).font_semibold().w_fill();
                        let cancel = if zh { "取消" } else { "Cancel" };
                        if crate::assets::button(ui, "x", cancel) {
                            action = Some(Action::Cancel);
                        }
                    });
                    let local = if zh {
                        ("本地目录", "从这台电脑选择项目文件夹")
                    } else {
                        ("Local folder", "Choose a folder on this PC")
                    };
                    let remote = if zh {
                        ("远程目录", "通过 SSH 选择服务器上的文件夹")
                    } else {
                        ("Remote folder", "Browse a server over SSH")
                    };
                    if location_row(ui, local, "folder-open", 0x1685ee) {
                        action = Some(Action::Local);
                    }
                    if location_row(ui, remote, "server", 0x009b89) {
                        action = Some(Action::Hosts);
                    }
                    if let Some(code) = self.error {
                        ui.text(message(code, zh)).text_sm().muted().w_fill();
                    }
                });
            });
        action
    }
}

fn location_row(ui: &mut Ui<'_>, (label, hint): (&str, &str), icon: &str, rgb: u32) -> bool {
    let theme = ui.theme();
    let tint = cpui::Color::hex(rgb);
    ui.action_row(label, None, |ui, r| {
        let active = r.hovered() || r.focused();
        let fill = if r.pressed() {
            0.16
        } else if active {
            0.10
        } else if theme.is_dark() {
            0.055
        } else {
            0.032
        };
        let border = if active {
            tint.alpha(0.65)
        } else {
            theme.foreground.alpha(0.10)
        };
        ui.row()
            .w_fill()
            .px(14)
            .py(13)
            .gap(12)
            .items_center()
            .rounded(12)
            .bg(theme.surface.mix(tint, fill))
            .border(1, border)
            .children(|ui| {
                let tile = crate::assets::settings_icon(ui, icon, rgb, 36.);
                ui.image(&tile).size(36, 36);
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(label)
                        .font_semibold()
                        .text_size(14.)
                        .line_height(20)
                        .w_fill();
                    ui.text(hint)
                        .text_size(12.)
                        .line_height(18)
                        .muted()
                        .w_fill();
                });
                let ink = if active { tint } else { theme.muted_foreground };
                let arrow = crate::assets::icon_color_at(ui, "chevron-right", false, ink, 16.);
                ui.image(&arrow).size(16, 16);
            });
    })
    .clicked()
}
