//! The copies of the Codex CLI on the host. The host does the work, and the page shows what it said
//! last.
use crate::{
    Conversation,
    application::{Asked, Refusal},
    assets,
};
use arco_core::service::codex_cli::{Change, Snapshot, auto_change};
use arco_proto::rpc::CodexLatestResult;
use cpui::Ui;
use serde_json::json;
use std::{
    path::Path,
    time::{Duration, Instant},
};
#[path = "codex_manager/view.rs"]
mod view;

fn build_label(path: &Path, managed: bool, zh: bool) -> String {
    if managed {
        return "Arco".into();
    }
    if let Some(build) = path.ancestors().skip(1).take(2).find(|dir| {
        dir.parent()
            .and_then(|p| p.file_name())
            .is_some_and(|p| p.eq_ignore_ascii_case("codex-runtimes"))
    }) {
        return format!(
            "CXPalm · {}",
            build.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    if path
        .components()
        .any(|p| p.as_os_str().eq_ignore_ascii_case("node_modules"))
    {
        return "npm".into();
    }
    if zh { "系统".into() } else { "System".into() }
}

#[derive(Default)]
pub(crate) struct Manager {
    // The harness RPCs always address the host's main Codex installation.
    panel: Panel,
    next_scan: Option<Instant>,
    next_poll: Option<Instant>,
    running: Option<Running>,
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

enum Task {
    Scan,
    Online,
    Apply(Change),
}
enum Outcome {
    Scan(Snapshot),
    Latest(String),
    Changed {
        snapshot: Snapshot,
        models_saved: bool,
    },
    Waiting(Change),
    Failed(Refusal),
}

/// A request to the host.
enum Running {
    Scan(Asked<Snapshot>),
    Online(Asked<CodexLatestResult>),
    Change(Change, Asked<Snapshot>),
}

impl Running {
    fn start(app: &mut Conversation, task: Task) -> Self {
        match task {
            Task::Scan => Self::Scan(app.ask("harnesses.codex", json!({}))),
            Task::Online => Self::Online(app.ask("harnesses.codexLatest", json!({}))),
            Task::Apply(change) => {
                let snapshot = app.codex_manager.panel.snapshot.as_ref();
                let expected = snapshot.and_then(|s| s.configured.as_deref());
                let params = json!({"expected": expected, "change": change});
                Self::Change(change, app.ask("harnesses.changeCodex", params))
            }
        }
    }

    fn poll(&mut self) -> Option<Outcome> {
        let outcome = match self {
            Self::Scan(asked) => asked.poll()?.map(Outcome::Scan),
            Self::Online(asked) => asked.poll()?.map(|latest| Outcome::Latest(latest.version)),
            Self::Change(change, asked) => match asked.poll()? {
                Err(Refusal { code, .. }) if matches!(&*code, "busy" | "background_work") => {
                    Ok(Outcome::Waiting(change.clone()))
                }
                answer => answer.map(|snapshot| Outcome::Changed {
                    snapshot,
                    models_saved: matches!(change, Change::Models(_)),
                }),
            },
        };
        Some(outcome.unwrap_or_else(Outcome::Failed))
    }
}

impl Manager {
    pub(crate) fn offer_release(&mut self, latest: Option<&str>) {
        if let Some(latest) = latest
            && self
                .panel
                .latest
                .as_deref()
                .is_none_or(|known| arco_core::updater::is_newer_version(known, latest))
        {
            self.panel.latest = Some(latest.to_owned());
            self.rescan();
        }
    }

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
        let busy = self.running.is_some();
        let panel = &mut self.panel;
        let locked = disabled || busy || panel.retry.is_some();
        let mut task = None;
        ui.column().w_fill().px(16).py(12).gap(9).children(|ui| {
            view::toolbar(ui, busy, locked, zh, &mut task);
            view::status(ui, panel, zh);
            let version = panel
                .snapshot
                .as_ref()
                .and_then(|s| s.version.as_deref())
                .or(agent.version.as_deref());
            view::release(ui, panel, version, locked, zh, &mut task);
            let Some(snapshot) = &panel.snapshot else {
                return;
            };
            view::current(ui, snapshot, version.unwrap_or("—"), locked, zh, &mut task);
            view::advanced(ui, snapshot, &mut panel.manual, locked, zh, &mut task);
        });
        if let Some(task) = task {
            self.next_poll = None;
            if matches!(task, Task::Apply(Change::Follow)) {
                panel.skipped = None;
            }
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

impl Panel {
    fn skip_follow(&mut self) {
        self.skipped = self.snapshot.as_ref().and_then(|s| s.automatic.clone());
    }

    fn set_snapshot(&mut self, snapshot: Snapshot, models_saved: bool) {
        // Only the models action submits the text. A background refresh may arrive mid-edit.
        if models_saved || self.manual.as_ref() == self.snapshot.as_ref().map(|s| &s.manual) {
            self.manual = None;
        }
        self.snapshot = Some(snapshot);
    }

    /// `own` is this computer's Codex. Only its own desktop changes it without being asked.
    fn finish(&mut self, outcome: Outcome, now: Instant, own: bool, zh: bool) -> bool {
        let panel = self;
        match outcome {
            Outcome::Scan(snapshot) => {
                if own
                    && let Some(change) =
                        auto_change(&snapshot, panel.snapshot.as_ref().unwrap_or(&snapshot))
                    && (change != Change::Follow || snapshot.automatic != panel.skipped)
                {
                    panel.task = Some(Task::Apply(change));
                }
                panel.set_snapshot(snapshot, false);
            }
            Outcome::Changed {
                snapshot,
                models_saved,
            } => {
                panel.set_snapshot(snapshot, models_saved);
                panel.error = false;
                panel.message = if zh {
                    "已验证 CLI 并刷新模型列表"
                } else {
                    "CLI verified and models refreshed"
                }
                .into();
                return true;
            }
            Outcome::Waiting(change) => {
                panel.task = Some(Task::Apply(change));
                panel.message.clear();
                panel.retry = Some(now + Duration::from_secs(5));
            }
            Outcome::Latest(version) => {
                panel.latest = Some(version);
            }
            Outcome::Failed(Refusal { code, message }) => {
                panel.error = true;
                panel.message = if matches!(&*code, "delivery_unknown" | "invalid_response") {
                    if zh {
                        format!("操作结果未知，请重新检测版本。{message}")
                    } else {
                        format!("Outcome unknown. Scan again. {message}")
                    }
                } else {
                    message
                };
            }
        }
        false
    }
}
impl Manager {
    fn poll_result(&mut self, now: Instant, own: bool, zh: bool) -> std::task::Poll<bool> {
        let Some(running) = &mut self.running else {
            return std::task::Poll::Ready(false);
        };
        let Some(outcome) = running.poll() else {
            return std::task::Poll::Pending;
        };
        if matches!(running, Running::Change(Change::Follow, _))
            && matches!(outcome, Outcome::Failed(_))
        {
            self.panel.skip_follow();
        }
        self.running = None;
        std::task::Poll::Ready(self.panel.finish(outcome, now, own, zh))
    }

    fn next_task(&mut self, now: Instant, enabled: bool) -> Option<Task> {
        if self.next_scan.is_none_or(|next| now >= next) {
            self.panel.task.get_or_insert(Task::Scan);
            self.next_scan = Some(now + Duration::from_secs(120));
        }
        self.next_poll = self.next_scan;
        if let Some(at) = self.panel.retry
            && now < at
        {
            self.next_poll = self.next_poll.min(Some(at));
            return None;
        }
        self.panel.retry = None;
        let task = self.panel.task.take()?;
        if !enabled {
            return None;
        }
        self.next_poll = None;
        Some(task)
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
        let own = !self.remote_files();
        let open = self.product.settings_page.as_deref() == Some("harnesses/codex");
        if !self.full_access() || !own && !open && self.codex_manager.running.is_none() {
            return;
        }
        if !self.product.ready || !self.product.connected || self.product.agents.is_empty() {
            return;
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let std::task::Poll::Ready(updated) = self.codex_manager.poll_result(now, own, zh) else {
            return;
        };
        if updated {
            self.refresh_profile();
        }
        // Consume the reply even after navigation, but leave background scans to the host.
        if !own && !open {
            return;
        }
        let enabled = self.product.settings["agents"]["codex"]["enabled"] != false
            && self.product.agents.iter().any(|a| a.id == "codex");
        if let Some(task) = self.codex_manager.next_task(now, enabled) {
            self.codex_manager.running = Some(Running::start(self, task));
        } else if let Some(at) = self.codex_manager.next_poll {
            ui.request_repaint_after(at - now);
        }
    }

    fn refresh_profile(&mut self) {
        self.fetch("settings.get", json!({}), "settings");
        self.fetch("agents.list", json!({}), "agents");
        if matches!(
            self.product.settings_page.as_deref(),
            Some("harnesses" | "harnesses/codex")
        ) {
            self.fetch("harnesses.list", json!({}), "harnesses");
        }
        // Match Core::agents_on_program. An added account can have its own binary.
        let shares_program = |id: &str, settings: &serde_json::Value| {
            id == "codex"
                || arco_proto::harness_of(id) == "codex"
                    && !settings["agents"][id]["binaryPath"].is_string()
        };
        self.invalidate_model_lists();
        for agent in &self.product.agents {
            if shares_program(&agent.id, &self.product.settings) {
                self.recent.invalidate_agent(&agent.id);
            }
        }
        self.each_pane(|view| {
            if view.composer_agent().is_some_and(|agent| {
                shares_program(&agent.id, &view.product.settings)
                    && view.product.settings["agents"][&agent.id]["enabled"] != false
            }) {
                view.supersede_fetch("options");
                view.load_options(true);
            }
        });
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
            self.0.poll_codex_manager(ui);
            let agent = self.0.product.agents[0].clone();
            ui.column()
                .fill()
                .p(16)
                .children(|ui| self.0.codex_manager.panel(ui, &agent, false, true));
        }
    }
    fn fixture() -> Conversation {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.agents = serde_json::from_value(json!([{
            "id":"codex","name":"Codex","kind":"codex","installed":true,
            "auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        }]))
        .unwrap();
        app
    }

    #[test]
    fn cxpalm_build_with_optional_bin() {
        for suffix in ["codex.exe", "bin/codex.exe"] {
            let path = Path::new("CXPalm/codex-runtimes/4242").join(suffix);
            assert_eq!(build_label(&path, false, false), "CXPalm · 4242");
        }
    }

    #[test]
    fn refresh_preserves_unsaved_model_ids() {
        let mut manager = Manager::default();
        manager.panel.snapshot = Some(Snapshot::default());
        manager.panel.manual = Some(" x, x ".into());
        let mut answer = |change, manual: &str| {
            let (reply, asked) = Asked::new();
            manager.running = Some(Running::Change(change, asked));
            let snapshot = Snapshot {
                manual: manual.into(),
                ..Default::default()
            };
            reply.send(Ok(json!(snapshot))).unwrap();
            assert_eq!(
                manager.poll_result(Instant::now(), true, false),
                std::task::Poll::Ready(true)
            );
            manager.panel.manual.clone()
        };
        assert_eq!(answer(Change::Refresh, "").as_deref(), Some(" x, x "));
        assert_eq!(answer(Change::Models(" x, x ".into()), "x"), None);
        assert_eq!(manager.panel.snapshot.unwrap().manual, "x");
    }

    #[test]
    fn scan_respects_cancelled_follow_and_lost_replies_do_not_retry() {
        let mut app = fixture();
        let now = Instant::now();
        let snapshot = Snapshot {
            follow: true,
            automatic: Some("new".into()),
            installed: vec![arco_core::service::codex_cli::Installation {
                path: "new".into(),
                version: Some("1.0.0".into()),
                managed: true,
            }],
            ..Default::default()
        };
        let manager = &mut app.codex_manager;
        manager.panel.snapshot = Some(snapshot.clone());
        manager
            .panel
            .finish(Outcome::Waiting(Change::Follow), now, true, true);
        assert!(manager.next_task(now, true).is_none());
        assert_eq!(manager.next_poll, Some(now + Duration::from_secs(5)));
        let mut d = Driver::with_size(Page(app), 540., 690.);
        for label in ["检测版本", "检查更新"] {
            assert!(d.node(Role::Button, label).is_disabled());
        }
        d.click(Role::Button, "取消等待");
        d.frame();
        d.click(Role::Button, "检测版本");
        let manager = &mut d.app.0.codex_manager;
        assert!(matches!(manager.next_task(now, true), Some(Task::Scan)));
        manager
            .panel
            .finish(Outcome::Scan(snapshot), now, true, true);
        assert!(manager.panel.task.is_none());
        let (_, asked) = Asked::new();
        manager.running = Some(Running::Change(Change::Rollback, asked));
        assert_eq!(
            manager.poll_result(now, true, true),
            std::task::Poll::Ready(false)
        );
        assert!(manager.panel.message.contains("结果未知"));
        assert!(manager.next_task(now, true).is_none());
    }

    #[test]
    fn remote_change_finishes_after_leaving_codex() {
        let mut app = fixture();
        app.product.connected = true;
        app.product.settings_page = Some("harnesses".into());
        app.product.host.app_info = serde_json::from_value(json!({
            "version":"1","protocolVersion":1,"platform":"windows","hostname":"Studio",
            "homeDir":"","dataDir":"","remoteClient":true,"fullAccess":true
        }))
        .unwrap();
        let (reply, asked) = Asked::new();
        app.codex_manager.running = Some(Running::Change(Change::Refresh, asked));
        reply.send(Ok(json!(Snapshot::default()))).unwrap();
        let d = Driver::with_size(Page(app), 540., 690.);
        assert!(d.app.0.awaits(&["harnesses"]));
        assert!(d.app.0.codex_manager.running.is_none());
    }

    #[test]
    fn refresh_updates_panes_sharing_the_codex_binary() {
        use crate::backend::{Backend, Command};
        let mut app = fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let mut added = app.product.agents[0].clone();
        added.id = "codex-0123456789abcdef".into();
        app.product.agents.push(added.clone());
        app.start_beside();
        app.product.agent = added.id.clone();
        app.product.settings_page = Some("harnesses/codex".into());
        while commands.try_recv().is_ok() {}
        for pinned in [false, true] {
            if pinned {
                app.product.settings["agents"][&added.id]["binaryPath"] = json!("own.exe");
            }
            app.refresh_profile();
            let mut agents = Vec::new();
            let mut harnesses = 0;
            while let Ok(command) = commands.try_recv() {
                match command {
                    Command::Rpc(_, "harnesses.list", _) => harnesses += 1,
                    Command::Rpc(_, "agents.options", params) => {
                        agents.push(params["agentId"].clone())
                    }
                    _ => {}
                }
            }
            assert_eq!(harnesses, 1);
            assert!(agents.contains(&json!("codex")));
            assert_eq!(agents.contains(&json!(added.id)), !pinned);
        }
    }

    #[test]
    fn version_controls_use_per_profile_choices_without_an_automatic_download() {
        use arco_core::service::codex_cli::Installation;
        let mut app = fixture();
        let active = std::path::PathBuf::from("C:/Arco/Codex/0.177.3/bin/codex.exe");
        let other = std::path::PathBuf::from("C:/Arco/Codex/0.177.4/bin/codex.exe");
        app.codex_manager.panel = Panel {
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
        };
        let mut d = Driver::with_size(Page(app), 540., 690.);
        d.frame();
        d.click(Role::Button, "切换版本与高级设置");
        for _ in 0..5 {
            d.frame();
        }
        crate::render_tests::save(&d.r, "cli-versions");
        assert!(d.app.0.codex_manager.panel.task.is_none());
        d.click(Role::Button, "切换");
        assert!(
            matches!(&d.app.0.codex_manager.panel.task, Some(Task::Apply(Change::Pin(p))) if p == &other)
        );
    }
}
