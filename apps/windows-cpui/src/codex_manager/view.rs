use super::*;

pub(super) fn toolbar(
    ui: &mut Ui<'_>,
    busy: bool,
    disabled: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        let icon = assets::icon_color_at(ui, "square-terminal", false, ui.theme().accent, 16.);
        ui.image(&icon).size(16, 16);
        ui.text(tr("CLI 与模型", "CLI & models"))
            .text_size(14.)
            .font_medium();
        if busy {
            crate::activity::loading(ui, 13.);
        }
        ui.spacer();
        if ui
            .button(tr("检测版本", "Scan"))
            .small()
            .ghost()
            .disabled(busy)
            .clicked()
        {
            *task = Some(Task::Scan);
        }
        if ui
            .button(tr("检查更新", "Check for updates"))
            .small()
            .outline()
            .disabled(disabled || busy)
            .clicked()
        {
            *task = Some(Task::Online);
        }
    });
}

pub(super) fn status(ui: &mut Ui<'_>, panel: &mut Panel, zh: bool) {
    let tr = |cn, en| if zh { cn } else { en };
    if panel.retry.is_some() {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(tr(
                "等待任务及后台进程结束后切换",
                "Waiting for active work to finish",
            ))
            .w_fill()
            .text_size(13.)
            .muted();
            if ui
                .button(tr("取消等待", "Cancel"))
                .small()
                .ghost()
                .clicked()
            {
                panel.retry = None;
                panel.task = None;
                panel.skipped = panel.snapshot.as_ref().and_then(|s| s.automatic.clone());
            }
        });
    }
    if !panel.message.is_empty() {
        let theme = ui.theme();
        ui.text(&panel.message)
            .w_fill()
            .text_size(13.)
            .line_height(20.)
            .text_color(if panel.error {
                theme.danger
            } else {
                theme.muted_foreground
            });
    }
}

pub(super) fn release(
    ui: &mut Ui<'_>,
    panel: &Panel,
    agent: &arco_proto::AgentInfo,
    locked: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    if let Some(version) = &panel.latest {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format!("{}  {version}", tr("官方稳定版", "Latest stable")))
                .w_fill()
                .text_size(13.);
            if agent.version.as_deref() == Some(version.as_str()) {
                ui.text(tr("已是当前版本", "Up to date"))
                    .text_size(12.)
                    .muted();
            } else if ui
                .button(tr("安装并切换", "Install & switch"))
                .primary()
                .small()
                .disabled(locked || panel.snapshot.is_none())
                .tooltip(tr(
                    "安装到 Arco 独立目录，保留原版本",
                    "Install separately without replacing the current version",
                ))
                .clicked()
            {
                *task = Some(Task::Apply(Change::Install(version.clone())));
            }
        });
    }
}

pub(super) fn current(
    ui: &mut Ui<'_>,
    snapshot: &Snapshot,
    agent: &arco_proto::AgentInfo,
    locked: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    let version = snapshot
        .version
        .as_deref()
        .or(agent.version.as_deref())
        .unwrap_or("—");
    let mode = if snapshot.follow {
        tr("自动跟随", "Follow latest")
    } else if snapshot.configured.is_some() {
        tr("已指定", "Pinned")
    } else {
        tr("系统默认", "System")
    };
    let bg = ui.theme().background.mix(ui.theme().foreground, 0.045);
    ui.column()
        .w_fill()
        .p(12)
        .rounded(10)
        .bg(bg)
        .gap(6)
        .children(|ui| {
            current_actions(ui, snapshot, locked, mode, version, zh, task);
            if let Some(p) = &snapshot.current {
                let path = p.to_string_lossy();
                ui.text(&path)
                    .mono()
                    .text_size(12.)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&path);
            }
            if let Some(p) = &snapshot.catalog {
                let label = format!("model_catalog_json · {}", p.display());
                ui.text(&label)
                    .w_fill()
                    .text_size(12.)
                    .muted()
                    .truncate()
                    .tooltip(&label);
            }
            catalog_issue(ui, snapshot, zh);
        });
}

fn catalog_issue(ui: &mut Ui<'_>, snapshot: &Snapshot, zh: bool) {
    let tr = |cn, en| if zh { cn } else { en };
    if let Some(issue) = snapshot.catalog_issue.as_deref() {
        let note = match issue {
            "missing" => tr(
                "配置的模型文件不存在。",
                "Configured model file is missing.",
            ),
            "older" => tr(
                "模型文件早于当前 CLI，可能缺少新模型。",
                "Model file predates this CLI and may be stale.",
            ),
            "config" => tr(
                "无法读取 Codex 配置。",
                "Could not read Codex configuration.",
            ),
            _ => tr(
                "模型文件为空或格式异常。",
                "Model file is empty or invalid.",
            ),
        };
        ui.text(note)
            .text_size(12.)
            .line_height(19.)
            .w_fill()
            .text_color(crate::work_header::token("warningForeground"));
    }
}

fn current_actions(
    ui: &mut Ui<'_>,
    snapshot: &Snapshot,
    locked: bool,
    mode: &str,
    version: &str,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(format!("{mode}  ·  {version}"))
            .w_fill()
            .text_size(13.)
            .font_medium()
            .truncate();
        if ui
            .button(tr("刷新模型", "Refresh models"))
            .small()
            .ghost()
            .disabled(locked || snapshot.current.is_none())
            .clicked()
        {
            *task = Some(Task::Apply(Change::Refresh));
        }
        if let Some(previous) = &snapshot.previous
            && ui
                .button(tr("回退", "Roll back"))
                .small()
                .outline()
                .disabled(locked)
                .tooltip(previous.display())
                .clicked()
        {
            *task = Some(Task::Apply(Change::Rollback));
        }
    });
}

pub(super) fn advanced(
    ui: &mut Ui<'_>,
    snapshot: &Snapshot,
    manual: &mut Option<String>,
    locked: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    ui.collapsible(tr("切换版本与高级设置", "Versions and advanced settings"))
        .children(|ui| {
            ui.column().w_fill().gap(8).pt(6).children(|ui| {
                let mut follow = snapshot.follow;
                ui.row().items_center().w_fill().gap(8).children(|ui| {
                    ui.text(tr("自动跟随本机新版本", "Follow newer local versions"))
                        .w_fill()
                        .text_size(13.);
                    if ui
                        .switch(&mut follow, "")
                        .size(34., 20.)
                        .aria_label(tr("自动跟随", "Follow latest"))
                        .disabled(locked || snapshot.automatic.is_none())
                        .changed()
                    {
                        *task = if follow {
                            Some(Task::Apply(Change::Follow))
                        } else {
                            snapshot
                                .current
                                .clone()
                                .map(|p| Task::Apply(Change::Pin(p)))
                        };
                    }
                });
                ui.text(tr(
                    "只跟随系统和 Arco 已安装的版本。下载需手动确认。",
                    "Uses system and Arco installations. Downloads require a click.",
                ))
                .text_size(12.)
                .muted()
                .w_fill();
                installed_versions(ui, snapshot, locked, zh, task);
                manual_ids(ui, snapshot, manual, locked, zh, task);
            });
        });
}

fn installed_versions(
    ui: &mut Ui<'_>,
    snapshot: &Snapshot,
    locked: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    for item in &snapshot.installed {
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            let active = snapshot.current.as_ref() == Some(&item.path);
            let path = item.path.to_string_lossy();
            ui.column().w_fill().gap(3).children(|ui| {
                let source = build_label(&item.path, item.managed, zh);
                ui.text(format!(
                    "{}  ·  {source}",
                    item.version.as_deref().unwrap_or("Codex")
                ))
                .text_size(13.)
                .w_fill()
                .truncate();
                ui.text(&path)
                    .text_size(12.)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&path);
            });
            if ui
                .button(if active {
                    tr("当前", "Current")
                } else {
                    tr("切换", "Switch")
                })
                .small()
                .outline()
                .disabled(locked || active)
                .clicked()
            {
                *task = Some(Task::Apply(Change::Pin(item.path.clone())));
            }
        });
    }
}

fn manual_ids(
    ui: &mut Ui<'_>,
    snapshot: &Snapshot,
    manual: &mut Option<String>,
    locked: bool,
    zh: bool,
    task: &mut Option<Task>,
) {
    let tr = |cn, en| if zh { cn } else { en };
    crate::settings::divider(ui);
    ui.text(tr("补充模型 ID", "Additional model IDs"))
        .text_size(13.)
        .font_medium();
    let ids = manual.get_or_insert_with(|| snapshot.manual.clone());
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text_input(ids)
            .w_fill()
            .aria_label(tr("补充模型 ID", "Additional model IDs"))
            .placeholder(tr("多个 ID 用逗号分隔", "Comma-separated IDs"))
            .disabled(locked);
        if ui
            .button(tr("应用", "Apply"))
            .small()
            .outline()
            .disabled(locked || *ids == snapshot.manual)
            .clicked()
        {
            *task = Some(Task::Apply(Change::Models(ids.clone())));
        }
    });
    ui.text(tr(
        "只补充本账号的选项，实际可用性由服务端决定。清空即可移除。",
        "Applies to this profile only. Availability depends on the provider. Clear to remove.",
    ))
    .text_size(12.)
    .line_height(19.)
    .muted()
    .w_fill();
}
