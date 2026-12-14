//! Desktop-only Codex management. The render thread only reads snapshots.
use crate::{Conversation, assets};
use arco_core::{
    registry::is_codex_profile,
    service::codex_cli::{Change, Snapshot, latest_version},
};
use cpui::Ui;
use serde_json::json;
use std::path::Path;
use std::{
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, Instant},
};

fn build_label(path: &Path, managed: bool, zh: bool) -> String {
    if managed {
        return "Arco".into();
    }
    if let Some(parent) = path.parent()
        && parent
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|p| p.eq_ignore_ascii_case("codex-runtimes"))
    {
        return format!(
            "CXPalm · {}",
            parent.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    if path
        .components()
        .any(|p| p.as_os_str().eq_ignore_ascii_case("node_modules"))
    {
        return "npm".into();
    }
    if zh { "本机".into() } else { "Local".into() }
}

#[derive(Default)]
pub(crate) struct Manager {
    profiles: BTreeMap<String, Panel>,
    next_scan: Option<Instant>,
    next_poll: Option<Instant>,
    running: Option<(String, mpsc::Receiver<Outcome>)>,
}

#[derive(Default)]
struct Panel {
    snapshot: Option<Snapshot>,
    latest: Option<String>,
    manual: Option<String>,
    task: Option<Task>,
    retry: Option<Instant>,
    message: String,
    error: bool,
    skipped: Option<std::path::PathBuf>,
}

#[derive(Clone)]
enum Task {
    Scan,
    Online,
    Apply(Change),
}
enum Outcome {
    Scan(Snapshot),
    Latest(String),
    Changed(Snapshot),
    Waiting(Change),
    Failed(String),
}

async fn run(
    core: std::sync::Arc<arco_core::Core>,
    id: String,
    task: Task,
    expected: Option<String>,
) -> Outcome {
    use arco_proto::rpc::ErrorCode;
    let result = match task {
        Task::Scan => core.codex_cli_snapshot(id).await.map(Outcome::Scan),
        Task::Online => latest_version().await.map(Outcome::Latest),
        Task::Apply(mut change) => {
            if let Change::Install(version) = &change {
                match core.install_codex_cli(version.clone()).await {
                    Ok(p) => change = Change::Pin(p),
                    Err(e) => return Outcome::Failed(e.message),
                }
            }
            match core.switch_codex_cli(id, expected, change.clone()).await {
                Err(e) if matches!(e.code, ErrorCode::Busy | ErrorCode::BackgroundWork) => {
                    return Outcome::Waiting(change);
                }
                r => r.map(Outcome::Changed),
            }
        }
    };
    result.unwrap_or_else(|e| Outcome::Failed(e.message))
}

impl Manager {
    pub(crate) fn rescan(&mut self) {
        self.next_scan = None;
        self.next_poll = None;
    }

    pub(crate) fn panel(
        &mut self,
        ui: &mut Ui<'_>,
        agent: &arco_proto::AgentInfo,
        disabled: bool,
        zh: bool,
    ) {
        let tr = |cn, en| if zh { cn } else { en };
        let busy = self.running.as_ref().is_some_and(|(id, _)| id == &agent.id);
        let panel = self.profiles.entry(agent.id.clone()).or_default();
        let mut task = None;
        ui.column().w_fill().px(16).py(12).gap(9).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let icon=assets::icon_color_at(ui,"square-terminal",false,ui.theme().accent,16.);
                ui.image(&icon).size(16,16);
                ui.text(tr("CLI 与模型","CLI & models")).text_size(14.).font_medium();
                if busy {ui.spinner().size(13);}
                ui.spacer();
                if ui.button(tr("检测版本","Scan")).small().ghost().disabled(busy).clicked(){task=Some(Task::Scan);}
                if ui.button(tr("检查更新","Check for updates")).small().outline().disabled(disabled || busy).clicked(){task=Some(Task::Online);}
            });
            if panel.retry.is_some(){
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(tr("等待任务及后台进程结束后切换","Waiting for active work to finish")).w_fill().text_size(13.).muted();
                    if ui.button(tr("取消等待","Cancel")).small().ghost().clicked(){panel.retry=None;panel.task=None;panel.skipped=panel.snapshot.as_ref().and_then(|s|s.automatic.clone());}
                });
            }
            if !panel.message.is_empty(){
                let theme=ui.theme();
                ui.text(&panel.message).w_fill().text_size(13.).line_height(20.).text_color(if panel.error{theme.danger}else{theme.muted_foreground});
            }
            let locked=disabled || busy || panel.retry.is_some();
            if let Some(version)=&panel.latest {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(format!("{}  {version}",tr("官方稳定版","Latest stable"))).w_fill().text_size(13.);
                    if agent.version.as_deref()==Some(version.as_str()) {
                        ui.text(tr("已是当前版本","Up to date")).text_size(12.).muted();
                    } else if ui.button(tr("安装并切换","Install & switch")).primary().small().disabled(locked||panel.snapshot.is_none())
                        .tooltip(tr("安装到 Arco 独立目录，保留原版本","Install separately without replacing the current version")).clicked(){
                        task=Some(Task::Apply(Change::Install(version.clone())));
                    }
                });
            }
            let Some(snapshot)=&panel.snapshot else {return;};
            let version=snapshot.version.as_deref().or(agent.version.as_deref()).unwrap_or("—");
            let mode=if snapshot.follow{tr("自动跟随","Follow latest")}else if snapshot.configured.is_some(){tr("已指定","Pinned")}else{tr("系统默认","System")};
            let bg=ui.theme().background.mix(ui.theme().foreground,0.045);
            ui.column().w_fill().p(12).rounded(10).bg(bg).gap(6).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(format!("{mode}  ·  {version}")).w_fill().text_size(13.).font_medium().truncate();
                    if ui.button(tr("刷新模型","Refresh models")).small().ghost().disabled(locked || snapshot.current.is_none()).clicked(){task=Some(Task::Apply(Change::Refresh));}
                    if let Some(previous)=&snapshot.previous
                        && ui.button(tr("回退","Roll back")).small().outline().disabled(locked)
                        .tooltip(previous.display()).clicked(){task=Some(Task::Apply(Change::Rollback));}
                });
                if let Some(p)=&snapshot.current {
                    let path=p.to_string_lossy();
                    ui.text(&path).mono().text_size(12.).muted().w_fill().truncate().tooltip(&path);
                }
                if let Some(p)=&snapshot.catalog {
                    let label=format!("model_catalog_json · {}",p.display());
                    ui.text(&label).w_fill().text_size(12.).muted().truncate().tooltip(&label);
                }
                if let Some(issue)=snapshot.catalog_issue.as_deref(){
                    let note=match issue{
                        "missing"=>tr("配置的模型文件不存在。","Configured model file is missing."),
                        "older"=>tr("模型文件早于当前 CLI，可能缺少新模型。","Model file predates this CLI and may be stale."),
                        "config"=>tr("无法读取 Codex 配置。","Could not read Codex configuration."),
                        _=>tr("模型文件为空或格式异常。","Model file is empty or invalid."),
                    };
                    ui.text(note).text_size(12.).line_height(19.).w_fill().text_color(crate::work_header::token("warningForeground"));
                }
            });
            ui.collapsible(tr("切换版本与高级设置","Versions and advanced settings")).children(|ui| {
                ui.column().w_fill().gap(8).pt(6).children(|ui| {
                    let mut follow=snapshot.follow;
                    ui.row().items_center().w_fill().gap(8).children(|ui| {
                        ui.text(tr("自动跟随本机新版本","Follow newer local versions")).w_fill().text_size(13.);
                        if ui.switch(&mut follow,"").size(34.,20.).aria_label(tr("自动跟随","Follow latest")).disabled(locked || snapshot.automatic.is_none()).changed(){
                            task=if follow{Some(Task::Apply(Change::Follow))}else{snapshot.current.clone().map(|p|Task::Apply(Change::Pin(p)))};
                        }
                    });
                    ui.text(tr("只跟随系统和 Arco 已安装的版本。下载需手动确认。","Uses system and Arco installations. Downloads require a click.")).text_size(12.).muted().w_fill();
                    for item in &snapshot.installed {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            let active=snapshot.current.as_ref()==Some(&item.path);
                            let path=item.path.to_string_lossy();
                            ui.column().w_fill().gap(3).children(|ui| {
                                let source=build_label(&item.path,item.managed,zh);
                                ui.text(format!("{}  ·  {source}",item.version.as_deref().unwrap_or("Codex"))).text_size(13.).w_fill().truncate();
                                ui.text(&path).text_size(12.).muted().w_fill().truncate().tooltip(&path);
                            });
                            if ui.button(if active{tr("当前","Current")}else{tr("切换","Switch")}).small().outline().disabled(locked||active).clicked(){
                                task=Some(Task::Apply(Change::Pin(item.path.clone())));
                            }
                        });
                    }
                    crate::settings::divider(ui);
                    ui.text(tr("补充模型 ID","Additional model IDs")).text_size(13.).font_medium();
                    let ids=panel.manual.get_or_insert_with(||snapshot.manual.clone());
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text_input(ids).w_fill().aria_label(tr("补充模型 ID","Additional model IDs"))
                            .placeholder(tr("多个 ID 用逗号分隔","Comma-separated IDs")).disabled(locked);
                        if ui.button(tr("应用","Apply")).small().outline().disabled(locked || *ids==snapshot.manual).clicked(){
                            task=Some(Task::Apply(Change::Models(ids.clone())));
                        }
                    });
                    ui.text(tr("只补充本账号的选项，实际可用性由服务端决定。清空即可移除。","Applies to this profile only. Availability depends on the provider. Clear to remove.")).text_size(12.).line_height(19.).muted().w_fill();
                });
            });
        });
        if let Some(task) = task
            && panel.retry.is_none()
        {
            self.next_poll = None;
            panel.skipped = None;
            panel.message = match task {
                Task::Apply(Change::Install(_)) => tr(
                    "正在下载并校验官方安装包…",
                    "Downloading and verifying the official package…",
                ),
                Task::Apply(_) => tr("正在验证 CLI 和模型列表…", "Checking CLI and models…"),
                _ => "",
            }
            .into();
            panel.task = Some(task);
            panel.error = false;
            ui.request_repaint();
        }
    }
}

impl Conversation {
    pub(crate) fn poll_codex_manager(&mut self, ui: &mut Ui<'_>) {
        let now = Instant::now();
        if let Some(at) = self.codex_manager.next_poll
            && at > now
        {
            ui.request_repaint_after(at - now);
            return;
        }
        let (Some(runtime), Some(core)) = (&self.core_runtime, self.core.upgrade()) else {
            return;
        };
        if !self.product.ready || !self.product.connected || self.product.agents.is_empty() {
            return;
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let mut updated = None;
        let manager = &mut self.codex_manager;
        if let Some((id, rx)) = &manager.running {
            let outcome = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Outcome::Failed("Codex manager stopped".into()),
            };
            let id = id.clone();
            manager.running = None;
            let panel = manager.profiles.entry(id.clone()).or_default();
            match outcome {
                Outcome::Scan(snapshot) => {
                    if let Some(change) =
                        snapshot.auto_change(panel.snapshot.as_ref().unwrap_or(&snapshot))
                        && (change != Change::Follow || snapshot.automatic != panel.skipped)
                    {
                        panel.task = Some(Task::Apply(change));
                    }
                    if panel.manual.as_ref() == panel.snapshot.as_ref().map(|s| &s.manual) {
                        panel.manual = None;
                    }
                    panel.snapshot = Some(snapshot);
                }
                Outcome::Changed(snapshot) => {
                    panel.manual = None;
                    panel.snapshot = Some(snapshot);
                    panel.error = false;
                    panel.message = if zh {
                        "已验证 CLI 并刷新模型列表"
                    } else {
                        "CLI verified and models refreshed"
                    }
                    .into();
                    updated = Some(id);
                }
                Outcome::Waiting(change) => {
                    panel.task = Some(Task::Apply(change));
                    panel.message.clear();
                    panel.retry = Some(now + Duration::from_secs(5));
                }
                Outcome::Latest(version) => {
                    panel.latest = Some(version);
                }
                Outcome::Failed(error) => {
                    panel.error = true;
                    panel.skipped = panel.snapshot.as_ref().and_then(|s| s.automatic.clone());
                    panel.message = if zh {
                        format!("操作未完成，当前版本保持不变。{error}")
                    } else {
                        error
                    };
                }
            }
        }
        if manager.next_scan.is_none_or(|next| now >= next) {
            for agent in &self.product.agents {
                if agent.id == "codex" || is_codex_profile(&agent.id) {
                    let p = manager.profiles.entry(agent.id.clone()).or_default();
                    if p.task.is_none() {
                        p.task = Some(Task::Scan);
                    }
                }
            }
            manager.next_scan = Some(now + Duration::from_secs(120));
        }
        let mut delay = manager.next_scan.unwrap().saturating_duration_since(now);
        for (id, panel) in &mut manager.profiles {
            if let Some(at) = panel.retry
                && now < at
            {
                delay = delay.min(at - now);
                continue;
            }
            let Some(task) = panel.task.take() else {
                continue;
            };
            if !self.product.agents.iter().any(|a| a.id == *id)
                || self.product.settings["agents"][id]["enabled"] == false
            {
                panel.retry = None;
                continue;
            }
            panel.retry = None;
            let (tx, rx) = mpsc::channel();
            let expected = panel.snapshot.as_ref().and_then(|s| s.configured.clone());
            let wake = ui.waker();
            let profile = id.clone();
            manager.running = Some((profile.clone(), rx));
            runtime.spawn(async move {
                let _ = tx.send(run(core, profile, task, expected).await);
                wake.wake();
            });
            break;
        }
        manager.next_poll = manager.running.is_none().then_some(now + delay);
        ui.request_repaint_after(delay);
        if let Some(id) = updated {
            let field = format!("agent:{id}:binary");
            if self.product.fields.get(&field).is_some_and(|v| {
                v == self.product.settings["agents"][&id]["binaryPath"]
                    .as_str()
                    .unwrap_or_default()
            }) {
                self.product.fields.remove(&field);
            }
            self.fetch("settings.get", json!({}), "settings");
            self.fetch("agents.list", json!({}), "agents");
            if self.composer_agent().is_some_and(|a| a.id == id) {
                self.load_options(true);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, false);
            let agent = self.0.product.agents[0].clone();
            ui.column()
                .fill()
                .p(16)
                .children(|ui| self.0.codex_manager.panel(ui, &agent, false, true));
        }
    }
    #[test]
    fn version_controls_use_per_profile_choices_without_an_automatic_download() {
        use arco_core::service::codex_cli::Installation;
        let mut app = crate::render_tests::conversation_fixture();
        app.product.agents=serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
        let active = std::path::PathBuf::from("C:/Arco/Codex/0.177.3/bin/codex.exe");
        let other = std::path::PathBuf::from("C:/Arco/Codex/0.177.4/bin/codex.exe");
        app.codex_manager.profiles.insert(
            "codex".into(),
            Panel {
                snapshot: Some(Snapshot {
                    current: Some(active.clone()),
                    version: Some("0.177.3".into()),
                    previous: Some(other.clone()),
                    installed: vec![
                        Installation {
                            path: other.clone(),
                            version: Some("0.177.4".into()),
                            managed: true,
                        },
                        Installation {
                            path: active,
                            version: Some("0.177.3".into()),
                            managed: false,
                        },
                    ],
                    automatic: Some(other.clone()),
                    catalog: Some("C:/Codex/models.json".into()),
                    catalog_issue: Some("older".into()),
                    ..Default::default()
                }),
                latest: Some("0.177.4".into()),
                ..Default::default()
            },
        );
        let mut d = Driver::with_size(Page(app), 540., 690.);
        d.frame();
        d.click(Role::Button, "切换版本与高级设置");
        for _ in 0..5 {
            d.frame();
        }
        crate::render_tests::save(&d.r, "cli-versions");
        assert!(d.app.0.codex_manager.profiles["codex"].task.is_none());
        d.click(Role::Button, "切换");
        assert!(
            matches!(&d.app.0.codex_manager.profiles["codex"].task,Some(Task::Apply(Change::Pin(p))) if p==&other)
        );
    }
}
