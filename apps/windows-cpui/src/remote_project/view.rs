use super::{
    Action, ID, Page, Picker, Ui,
    browser::{self, Kind, Leave, Opened},
};
use crate::settings::divider;

impl Picker {
    pub(super) fn view(&mut self, ui: &mut Ui<'_>, zh: bool) -> Option<Action> {
        let waiting = self.request.is_some();
        if matches!(self.page, Page::Location) && !waiting {
            return self.location(ui, zh, if zh { "打开项目" } else { "Open project" });
        }
        let folder = matches!(self.page, Page::Directory { .. });
        let (title, hint) = match (folder, zh) {
            (true, true) => ("打开远程目录", "筛选文件夹，或粘贴路径"),
            (true, false) => ("Open remote folder", "Filter folders or paste a path"),
            (false, true) => ("选择服务器", "筛选服务器"),
            (false, false) => ("Choose a server", "Filter servers"),
        };
        let height = (ui.window_size().1 - 290.).clamp(110., 264.);
        let mut action = None;
        let leave = browser::frame(ui, title, true, zh, |ui, width| {
            let (changed, entered) = self.finder.field(ui, hint);
            if changed {
                self.finder.filter(self.page.names());
            }
            if let Page::Directory { host, path, .. } = &self.page {
                let opened = browser::trail(ui, ("server", host), path, waiting, width);
                action = opened.map(|path| Action::List(host.clone(), path));
            } else {
                ui.row().h(12).children(|_| {});
            }
            divider(ui);
            ui.column().w_fill().h(height).gap(0).children(|ui| {
                if waiting && !folder {
                    browser::loading(ui);
                } else if let Some(next) = self.entries(ui, zh, entered) {
                    action = Some(next);
                }
                if let Some(code) = self.error {
                    browser::notice(ui, message(code, zh));
                }
            });
            if !folder {
                return;
            }
            ui.row().w_fill().px(20).pb(12).children(|ui| {
                ui.text(if zh {
                    "将在受信任的 Linux x64 主机缓存并运行 Arco，使用远端账户和工具。"
                } else {
                    "Runs a cached Arco helper on a trusted Linux x64 host using its accounts and tools."
                })
                .text_size(12.)
                .line_height(18)
                .muted()
                .w_fill();
            });
            let open = if zh { "打开此目录" } else { "Open folder" };
            let pressed = browser::footer(ui, zh, None, Some((open, !waiting)));
            if pressed.cancel {
                action = Some(Action::Cancel);
            }
            if pressed.confirm
                && let Page::Directory { host, path, .. } = &self.page
            {
                action = Some(Action::Open(host.clone(), path.clone()));
            }
        });
        match leave {
            Some(Leave::Close) => Some(Action::Cancel),
            Some(Leave::Back) if folder => Some(Action::Hosts),
            Some(Leave::Back) => {
                self.page = Page::Location;
                self.request = None;
                self.error = None;
                None
            }
            None => action.filter(|action| !waiting || matches!(action, Action::Cancel)),
        }
    }

    fn entries(&mut self, ui: &mut Ui<'_>, zh: bool, entered: bool) -> Option<Action> {
        let (names, folder) = match &self.page {
            Page::Hosts(names) => (names, None),
            Page::Directory {
                names, host, path, ..
            } => (names, Some((host, path))),
            Page::Location => return None,
        };
        let kind = Kind {
            icon: if folder.is_some() { "folder" } else { "server" },
            scope: folder.map_or("", |(_, path)| path),
            empty: match (folder.is_some(), zh) {
                (true, true) => ("这里没有子文件夹", "可以直接打开这个目录"),
                (true, false) => ("No folders here", "You can open this one"),
                (false, true) => ("没有 SSH 主机", "在 ~/.ssh/config 里添加主机后会显示在这里"),
                (false, false) => ("No SSH hosts", "Hosts from ~/.ssh/config appear here"),
            },
            paths: folder.is_some(),
        };
        let name = |at: usize| names[at].as_str();
        let opened = self
            .finder
            .rows(ui, &kind, zh, entered, |at| (name(at), true))?;
        Some(match (opened, folder) {
            (Opened::Row(at), Some((host, path))) => Action::List(
                host.clone(),
                format!("{}/{}", path.trim_end_matches('/'), names[at]),
            ),
            (Opened::Path(path), Some((host, _))) => Action::List(host.clone(), path),
            (Opened::Row(at), None) => Action::List(names[at].clone(), "/".into()),
            (Opened::Path(_), None) => return None,
        })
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
