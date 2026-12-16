use super::*;
use arco_mobile::Entry;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy)]
pub(crate) enum Item {
    Host(usize),
    Project(usize, usize),
    Thread(usize, usize),
    More(usize),
    Receipt(usize, usize),
}

impl Conversation {
    pub(crate) fn computer_actions(&mut self, ui: &mut Ui<'_>) {
        if self.relay.computers.is_none() {
            return;
        }
        ui.row()
            .w_fill()
            .h(36)
            .pl(18)
            .pr(12)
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
    pub(crate) fn local_group(&mut self, ui: &mut Ui<'_>) {
        let text = tr("本机", "This computer");
        ui.row()
            .w_fill()
            .h(34)
            .px(8)
            .gap(2)
            .items_center()
            .children(|ui| {
                let arrow = if self.local_collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                };
                if assets::button(ui, arrow, tr("展开或折叠本机", "Toggle local projects")) {
                    self.local_collapsed = !self.local_collapsed;
                }
                if computer_name(
                    ui,
                    text,
                    tr("返回本机", "Return to local"),
                    true,
                    false,
                    false,
                ) {
                    self.active = None;
                    self.local_collapsed = false;
                }
            });
    }

    pub(crate) fn rows(&self) -> (bool, Vec<(u64, Item)>) {
        let mut rows = Vec::new();
        for (i, h) in self.directory.view.hosts.iter().enumerate() {
            let mut push = |item: Item, project: &str, entry: &str| {
                let mut key = DefaultHasher::new();
                (&h.id, std::mem::discriminant(&item), project, entry).hash(&mut key);
                rows.push((key.finish(), item));
            };
            push(Item::Host(i), "", "");
            let Some(work) = self.open.get(&h.id) else {
                continue;
            };
            if work.collapsed || !work.view.online {
                continue;
            }
            let v = &work.view;
            for (j, attempt) in v.attempts.iter().enumerate() {
                push(Item::Receipt(i, j), "", &attempt.id);
            }
            for (j, project) in v.projects.iter().enumerate() {
                push(Item::Project(i, j), &project.id, "");
                if v.project == project.id {
                    for (k, thread) in v.threads.iter().enumerate() {
                        push(Item::Thread(i, k), &project.id, &thread.id);
                    }
                    if v.more_threads {
                        push(Item::More(i), &project.id, "");
                    }
                }
            }
        }
        (self.local_collapsed && !rows.is_empty(), rows)
    }

    pub(crate) fn row(&mut self, ui: &mut Ui<'_>, item: Item) {
        use Item::*;
        let i = match item {
            Host(i) | Project(i, _) | Thread(i, _) | More(i) | Receipt(i, _) => i,
        };
        let h = &self.directory.view.hosts[i];
        if matches!(item, Host(_)) {
            let h = h.clone();
            ui.key(&h.id, |ui| self.host(ui, &h));
            return;
        }
        let Some(work) = self.open.get_mut(&h.id) else {
            return;
        };
        let selected = self.active.as_ref() == Some(&h.id);
        let v = &work.view;
        let mut op = None;
        let mut activate = false;
        let indent = if matches!(item, Project(..) | Receipt(..)) {
            42
        } else {
            60
        };
        ui.column()
            .w_fill()
            .pl(indent)
            .pr(8)
            .children(|ui| match item {
                Project(_, j) => {
                    let p = &v.projects[j];
                    let open = v.project == p.id;
                    ui.row()
                        .w_fill()
                        .pr(4)
                        .gap(2)
                        .items_center()
                        .children(|ui| {
                            ui.column().w_fill().children(|ui| {
                                if nav_row(
                                    ui,
                                    if open { "folder-open" } else { "folder" },
                                    &p.title,
                                    false,
                                ) {
                                    activate = true;
                                    if !open {
                                        op = Some(Operation::Project { path: p.id.clone() });
                                    }
                                }
                            });
                            if assets::button(ui, "square-pen", tr("新会话", "New chat")) {
                                op = Some(Operation::Project { path: p.id.clone() });
                            }
                        });
                }
                Thread(_, j) => {
                    let t = &v.threads[j];
                    let current = v.thread == t.id;
                    let waiting = if current {
                        !v.approvals.is_empty()
                    } else {
                        t.detail.ends_with(" · AwaitingInput")
                    };
                    let running = if current {
                        !v.turn.is_empty()
                    } else {
                        t.detail.ends_with(" · Running")
                    };
                    let mark = if waiting {
                        Some(token("warningForeground"))
                    } else if running {
                        Some(token("info"))
                    } else {
                        None
                    };
                    if chat_row(ui, t, selected && current, mark) {
                        activate = true;
                        if !current {
                            op = Some(Operation::Open { id: t.id.clone() });
                        }
                    }
                }
                More(_) => {
                    if action(ui, "chevron-down", tr("更多会话", "More chats")) {
                        op = Some(Operation::MoreThreads)
                    }
                }
                Receipt(_, j) => {
                    let a = &v.attempts[j];
                    section(ui, tr("尚未确认送达", "Delivery unconfirmed"));
                    if matches!(a.title.as_str(), "threads.start" | "threads.send")
                        && action(ui, "refresh-cw", tr("核对回执", "Check receipt"))
                    {
                        op = Some(Operation::Recover { id: a.id.clone() });
                    }
                    if action(ui, "trash-2", tr("丢弃记录", "Discard record")) {
                        activate = true;
                        work.confirm = Some((
                            tr(
                                "丢弃这条恢复记录？请先核对会话历史。",
                                "Discard this record? Check history first.",
                            )
                            .into(),
                            Operation::Discard { id: a.id.clone() },
                        ));
                    }
                }
                Host(_) => unreachable!(),
            });
        if activate || op.is_some() {
            self.active = Some(h.id.clone());
        }
        if let Some(op) = op {
            work.submit(op);
        }
    }

    fn host(&mut self, ui: &mut Ui<'_>, h: &Entry) {
        let mut select = false;
        ui.row()
            .w_fill()
            .h(34)
            .px(8)
            .items_center()
            .gap(2)
            .children(|ui| {
                let work = self.open.get_mut(&h.id);
                let online = work.as_ref().is_some_and(|w| w.view.online);
                let pending = work.as_ref().is_some_and(|w| {
                    online
                        && w.collapsed
                        && (!w.view.approvals.is_empty()
                            || w.view.threads.iter().any(|t| {
                                t.id != w.view.thread && t.detail.ends_with(" · AwaitingInput")
                            }))
                });
                let locked = h.title == "Locked" && h.detail == "Forget and pair again";
                let title = if locked {
                    tr("已锁定", "Locked")
                } else {
                    &h.title
                };
                let status = if online {
                    tr("在线", "Online")
                } else if work.as_ref().is_some_and(|w| w.loading()) {
                    tr("连接中", "Connecting")
                } else if locked {
                    tr("重新配对", "Pair again")
                } else if h.detail.starts_with("Pending") {
                    tr("待配对", "Pending")
                } else if work.is_some() {
                    tr("重连", "Retry")
                } else {
                    tr("连接", "Connect")
                };
                if let Some(w) = work.filter(|_| online) {
                    let arrow = if w.collapsed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    };
                    let toggle = assets::button(ui, arrow, tr("展开或折叠电脑", "Toggle computer"));
                    if toggle {
                        w.collapsed = !w.collapsed;
                    }
                } else {
                    ui.row()
                        .w(26)
                        .justify_center()
                        .items_center()
                        .children(|ui| {
                            icon(ui, "chevron-right", 14., ui.theme().muted_foreground);
                        });
                }
                select = computer_name(ui, title, status, online, pending, locked) && !locked;
                let trigger = more(ui);
                ui.dropdown_menu(&trigger).children(|ui| {
                    if let Some(w) = self.open.get_mut(&h.id) {
                        if ui
                            .menu_item(tr("断开连接", "Disconnect"))
                            .disabled(w.loading())
                            .clicked()
                        {
                            w.submit(Operation::Hosts);
                            w.disconnecting = w.busy;
                        }
                        if online
                            && ui
                                .menu_item(tr("撤销本机访问权限", "Revoke this device"))
                                .disabled(w.loading())
                                .clicked()
                        {
                            self.active = Some(h.id.clone());
                            w.confirm = Some((
                                tr(
                                    "撤销本机的访问权限？重新连接需要再次配对。",
                                    "Revoke access? You will need a new invitation.",
                                )
                                .into(),
                                Operation::Revoke,
                            ));
                        }
                    } else if !self.directory.loading() && self.directory.view.origin.is_empty() {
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
            });
        if select {
            self.select(&h.id);
        }
    }
}

fn computer_name(
    ui: &mut Ui<'_>,
    title: &str,
    status: &str,
    online: bool,
    pending: bool,
    locked: bool,
) -> bool {
    let theme = ui.theme();
    let state = if pending {
        format!("{status} · {}", tr("等待确认", "Needs approval"))
    } else {
        status.to_owned()
    };
    let response = ui.action_row(title, None, |ui, r| {
        let bg = if r.hovered() {
            token("sidebarRowHover")
        } else {
            theme.surface.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(30)
            .px(4)
            .gap(7)
            .rounded(7)
            .items_center()
            .bg(bg)
            .children(|ui| {
                icon(
                    ui,
                    if locked { "lock" } else { "monitor" },
                    16.,
                    theme.muted_foreground,
                );
                ui.text(title)
                    .text_size(13.)
                    .font_semibold()
                    .w_fill()
                    .truncate();
                let color = if online {
                    token("success")
                } else {
                    theme.muted_foreground.alpha(0.55)
                };
                ui.row().w(6).h(6).rounded(3).bg(color).children(|_| {});
                if pending {
                    dot(ui, token("warningForeground"));
                }
            });
    });
    ui.tooltip(&response, format!("{title} · {state}"));
    response.clicked()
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

fn chat_row(ui: &mut Ui<'_>, entry: &Entry, selected: bool, mark: Option<cpui::Color>) -> bool {
    let theme = ui.theme();
    ui.action_row(&entry.title, None, |ui, r| {
        let bg = if selected {
            theme.surface.mix(theme.foreground, 0.07)
        } else if r.hovered() {
            token("sidebarRowHover")
        } else {
            theme.surface.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(32)
            .px(9)
            .gap(8)
            .rounded(8)
            .bg(bg)
            .items_center()
            .children(|ui| {
                let agent = entry.detail.split(" · ").next().unwrap_or_default();
                let glyph = assets::sidebar_agent_icon(ui, agent);
                ui.image(&glyph).size(16, 16);
                ui.text(&entry.title)
                    .text_size(13.)
                    .w_fill()
                    .truncate()
                    .tooltip(&entry.title);
                if let Some(color) = mark {
                    dot(ui, color);
                }
            });
    })
    .clicked()
}
