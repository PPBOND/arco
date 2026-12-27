use super::*;
use crate::sidebar::grid;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A row of the device list at the top of every view's sidebar.
#[derive(Clone, Copy)]
pub(crate) enum Item {
    Local,
    Host(usize),
}

/// What a device row shows about an opened computer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Closed,
    Connecting,
    Online,
    Retrying,
    Failed,
}

impl Conversation {
    pub(crate) fn computer_actions(&mut self, ui: &mut Ui<'_>) {
        if self.relay.computers.is_none() {
            return;
        }
        ui.row()
            .w_fill()
            .h(32)
            .pl(grid::START)
            .pr(grid::EDGE)
            .items_center()
            .children(|ui| {
                ui.text(tr("设备", "Devices"))
                    .text_size(12.)
                    .font_medium()
                    .muted();
                ui.spacer();
                let label = tr("添加设备", "Add device");
                let plus = assets::icon(ui, "plus", false);
                let trigger = ui
                    .button(label)
                    .icon(&plus)
                    .icon_only()
                    .icon_size(16.)
                    .ghost()
                    .small()
                    .tooltip(label)
                    .response();
                ui.dropdown_menu(&trigger).children(|ui| {
                    let qr = assets::icon(ui, "qr-code", false);
                    if ui
                        .menu_item(tr(
                            "让手机或电脑访问本机",
                            "Allow a phone or computer to access this PC",
                        ))
                        .icon(&qr)
                        .clicked()
                        && !self.computer_local_page("remote")
                    {
                        self.product.settings_page = Some("remote".into());
                        self.start_add_device();
                    }
                    let monitor = assets::icon(ui, "monitor", false);
                    if ui
                        .menu_item(tr("连接另一台电脑", "Connect another computer"))
                        .icon(&monitor)
                        .clicked()
                    {
                        self.open_add_computer();
                    }
                });
            });
    }
}

impl Computers {
    /// This PC, then every saved computer. The rows of the view's own projects follow them.
    pub(crate) fn rows(&self) -> (bool, Vec<(u64, Item)>) {
        let hosts = &self.directory.view.hosts;
        if hosts.is_empty() {
            return (false, Vec::new());
        }
        let key = |id: &str| {
            let mut hasher = DefaultHasher::new();
            ("device", id).hash(&mut hasher);
            hasher.finish()
        };
        let mut rows = Vec::with_capacity(hosts.len() + 1);
        rows.push((key(""), Item::Local));
        rows.extend(
            hosts
                .iter()
                .enumerate()
                .map(|(i, host)| (key(&host.id), Item::Host(i))),
        );
        (false, rows)
    }

    pub(crate) fn row(&mut self, ui: &mut Ui<'_>, item: Item) {
        match item {
            Item::Local => {
                let shown = self.active.is_none();
                let text = tr("本机", "This computer");
                let state = device_row(
                    ui,
                    DeviceRow {
                        title: text,
                        icon: "monitor",
                        local: true,
                        shown,
                        link: Link::Online,
                        attention: false,
                        latency: None,
                    },
                    tr("当前设备", "This device"),
                );
                if state.clicked {
                    self.active = None;
                }
            }
            Item::Host(i) => {
                let host = self.directory.view.hosts[i].clone();
                ui.key(&host.id, |ui| self.host(ui, &host));
            }
        }
    }

    fn host(&mut self, ui: &mut Ui<'_>, h: &arco_mobile::Entry) {
        let locked = h.title == "Locked" && h.detail == "Forget and pair again";
        let pending = h.detail.starts_with("Pending");
        let state = match self.guests.get(&h.id) {
            Some(view) => Some(super::desktop::Shown::of(&h.id, view)),
            None => self
                .shown
                .as_ref()
                .filter(|shown| shown.id == h.id)
                .cloned(),
        };
        // Whether the drafts of a closed computer could not be saved, while they are not.
        let unsaved = self.leaving.get(&h.id).map(|l| l.error().is_some());
        let link = state.as_ref().map_or(Link::Closed, |s| match s.failure {
            _ if s.connected => Link::Online,
            Some(arco_mobile::Failure::UntrustedKey)
            | Some(arco_mobile::Failure::Locked)
            | Some(arco_mobile::Failure::UnsupportedVersion) => Link::Failed,
            Some(_) => Link::Retrying,
            None => Link::Connecting,
        });
        let link = match unsaved {
            Some(true) => Link::Failed,
            Some(false) => Link::Connecting,
            None => link,
        };
        let attention = state.as_ref().is_some_and(|s| s.waiting);
        let title = if locked {
            tr("已锁定", "Locked")
        } else {
            &h.title
        };
        let status = match link {
            _ if unsaved == Some(true) => tr("草稿未保存", "Drafts not saved"),
            _ if unsaved == Some(false) => tr("正在保存草稿", "Saving drafts"),
            _ if locked => tr("重新配对", "Pair again"),
            _ if pending => tr("待配对", "Pending"),
            Link::Online => tr("在线", "Online"),
            Link::Connecting => tr("连接中", "Connecting"),
            Link::Retrying => tr("重新连接中", "Reconnecting"),
            Link::Failed => tr("无法连接", "Can't connect"),
            Link::Closed => tr("点按连接", "Click to connect"),
        };
        let shown = self.active.as_deref() == Some(h.id.as_str());
        let state = device_row(
            ui,
            DeviceRow {
                title,
                icon: if locked { "lock" } else { "monitor" },
                local: false,
                shown,
                link,
                attention,
                latency: state
                    .as_ref()
                    .filter(|_| link == Link::Online && !locked && !pending)
                    .and_then(|s| s.latency),
            },
            status,
        );
        if state.clicked && !locked {
            self.select(&h.id);
        }
        let Some(trigger) = state.menu else {
            return;
        };
        let mut revoke = false;
        ui.dropdown_menu(&trigger).children(|ui| {
            if unsaved == Some(true)
                && ui
                    .menu_item(tr("重试保存草稿", "Retry saving drafts"))
                    .clicked()
            {
                self.retry_leaving(&h.id);
            }
            if self.opened(&h.id) {
                if ui.menu_item(tr("断开连接", "Disconnect")).clicked() {
                    self.disconnect(&h.id);
                }
                if link == Link::Online
                    && ui
                        .menu_item(tr("撤销本机访问权限", "Revoke this device"))
                        .clicked()
                {
                    revoke = true;
                }
            } else if !self.removing(&h.id)
                && !self.directory.loading()
                && self.directory.view.origin.is_empty()
            {
                if !locked && ui.menu_item(tr("重命名", "Rename")).clicked() {
                    self.add();
                    self.directory.rename = Some((h.id.clone(), h.title.clone()));
                }
                if ui.menu_item(tr("从本机移除", "Forget locally")).clicked() {
                    self.add();
                    let note = tr(
                        "仅删除本地记录？对方电脑上的授权仍然有效。",
                        "Forget locally? Access stays active on the host.",
                    );
                    self.directory.confirm = Some((
                        format!("{} · {note}", h.title),
                        Operation::Forget { id: h.id.clone() },
                    ));
                }
            }
        });
        if revoke {
            self.add();
            self.revoking = Some(h.id.clone());
        }
    }
}

struct DeviceRow<'a> {
    title: &'a str,
    icon: &'static str,
    local: bool,
    shown: bool,
    link: Link,
    attention: bool,
    latency: Option<u32>,
}

struct RowState {
    clicked: bool,
    /// The trigger of a saved computer's menu.
    menu: Option<cpui::Response>,
}

/// One device in the sidebar, styled like the project rows below it. The shown device carries
/// the selection the way the open conversation does.
fn device_row(ui: &mut Ui<'_>, row: DeviceRow<'_>, status: &str) -> RowState {
    let theme = ui.theme();
    let local = row.local;
    let mut menu = None;
    let mut clicked = false;
    ui.row()
        .w_fill()
        .h(34)
        .px(grid::EDGE)
        .gap(2)
        .items_center()
        .children(|ui| {
            let response = ui.action_row(row.title, None, |ui, r| {
                let hover = token("sidebarRowHover");
                let line = ui.row().w_fill().h(32).gap(grid::PAD).items_center();
                let line = line.pl(grid::PAD).pr(grid::END - grid::EDGE);
                let line = line.rounded(crate::sidebar::ROUND);
                let line = if row.shown {
                    crate::sidebar::open_row(line, &theme)
                } else {
                    line.bg(hover.alpha(if r.hovered() { hover.a } else { 0. }))
                };
                line.children(|ui| {
                    let color = if row.shown {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    };
                    icon(ui, row.icon, 16., color);
                    if row.shown {
                        ui.text(row.title)
                            .text_size(13.)
                            .font_medium()
                            .w_fill()
                            .truncate();
                    } else {
                        ui.text(row.title).text_size(13.).w_fill().truncate();
                    }
                    if row.attention {
                        dot(ui, token("warningForeground"));
                    }
                    if let Some(ms) = row.latency {
                        let color = match ms {
                            0..100 => theme.muted_foreground,
                            100..=250 => token("warningForeground"),
                            _ => token("errorForeground"),
                        };
                        ui.text(format_args!("{ms} ms"))
                            .text_size(12.)
                            .text_color(color);
                    }
                    if !local {
                        let color = match row.link {
                            Link::Online => token("success"),
                            Link::Failed => token("errorForeground"),
                            Link::Connecting | Link::Retrying => {
                                token("warningForeground").alpha(0.7)
                            }
                            Link::Closed => theme.muted_foreground.alpha(0.45),
                        };
                        ui.row().w(6).h(6).rounded(3).bg(color).children(|_| {});
                    }
                });
            });
            let state = if row.attention {
                format!("{status} · {}", tr("等待确认", "Needs approval"))
            } else {
                status.to_owned()
            };
            let mut tip = format!("{} · {state}", row.title);
            if let Some(ms) = row.latency {
                let label = tr(
                    "最近中继往返（含主机处理）",
                    "Last relay round trip including host processing",
                );
                tip.push_str(&format!("\n{label} · {ms} ms"));
            }
            ui.aria_description(&response, &tip);
            ui.tooltip(&response, tip);
            clicked = response.clicked();
            if !local {
                menu = Some(more(ui));
            }
        });
    RowState { clicked, menu }
}

fn dot(ui: &mut Ui<'_>, color: cpui::Color) {
    ui.row()
        .w(12)
        .h(12)
        .rounded(6)
        .items_center()
        .justify_center()
        .bg(color.alpha(0.18))
        .children(|ui| {
            ui.row().w(7).h(7).rounded(4).bg(color).children(|_| {});
        });
}
