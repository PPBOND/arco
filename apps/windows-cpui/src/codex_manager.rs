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
use std::path::Path;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
#[path = "codex_manager/view.rs"]
mod view;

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
    if zh { "系统".into() } else { "System".into() }
}

#[derive(Default)]
pub(crate) struct Manager {
    profiles: BTreeMap<String, Panel>,
    next_scan: Option<Instant>,
    next_poll: Option<Instant>,
    running: Option<(String, Running)>,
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

/// A request to the host.
enum Running {
    Scan(Asked<Snapshot>),
    Online(Asked<CodexLatestResult>),
    Change(Change, Asked<Snapshot>),
}

impl Running {
    fn start(app: &mut Conversation, task: Task, expected: Option<String>) -> Self {
        match task {
            Task::Scan => Self::Scan(app.ask("harnesses.codex", json!({}))),
            Task::Online => Self::Online(app.ask("harnesses.codexLatest", json!({}))),
            Task::Apply(change) => {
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
                answer => answer.map(Outcome::Changed),
            },
        };
        Some(outcome.unwrap_or_else(|refusal| Outcome::Failed(refusal.message)))
    }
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
            view::toolbar(ui, busy, disabled, zh, &mut task);
            view::status(ui, panel, zh);
            let locked = disabled || busy || panel.retry.is_some();
            view::release(ui, panel, agent, locked, zh, &mut task);
            let Some(snapshot) = &panel.snapshot else {
                return;
            };
            view::current(ui, snapshot, agent, locked, zh, &mut task);
            view::advanced(ui, snapshot, &mut panel.manual, locked, zh, &mut task);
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

impl Panel {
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
        false
    }
}
impl Manager {
    /// Pending while the host works. Otherwise the agent that has just changed, if one has.
    fn poll_result(
        &mut self,
        now: Instant,
        own: bool,
        zh: bool,
    ) -> std::task::Poll<Option<String>> {
        let Some((_, running)) = &mut self.running else {
            return std::task::Poll::Ready(None);
        };
        let Some(outcome) = running.poll() else {
            return std::task::Poll::Pending;
        };
        let (id, _) = self.running.take().unwrap();
        let panel = self.profiles.entry(id.clone()).or_default();
        let changed = panel.finish(outcome, now, own, zh);
        std::task::Poll::Ready(changed.then_some(id))
    }
}
impl Manager {
    fn schedule_scans(&mut self, now: Instant, agents: &[arco_proto::AgentInfo]) {
        if self.next_scan.is_none_or(|next| now >= next) {
            for agent in agents {
                // Added agents run on the same program and change with it.
                if agent.id == "codex" {
                    let p = self.profiles.entry(agent.id.clone()).or_default();
                    if p.task.is_none() {
                        p.task = Some(Task::Scan);
                    }
                }
            }
            self.next_scan = Some(now + Duration::from_secs(120));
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
        // Another computer looks after its Codex by itself. From here it is asked only while the
        // page is open.
        let own = !self.remote_files();
        let page = self.product.settings_page.as_deref();
        if !self.full_access() || !own && page != Some("harnesses/codex") {
            return;
        }
        if !self.product.ready || !self.product.connected || self.product.agents.is_empty() {
            return;
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let manager = &mut self.codex_manager;
        let std::task::Poll::Ready(updated) = manager.poll_result(now, own, zh) else {
            return;
        };
        manager.schedule_scans(now, &self.product.agents);
        let mut delay = manager.next_scan.unwrap().saturating_duration_since(now);
        let mut next = None;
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
            let expected = panel.snapshot.as_ref().and_then(|s| s.configured.clone());
            next = Some((id.clone(), task, expected));
            break;
        }
        manager.next_poll = next.is_none().then_some(now + delay);
        if let Some((id, task, expected)) = next {
            let running = Running::start(self, task, expected);
            self.codex_manager.running = Some((id, running));
        }
        ui.request_repaint_after(delay);
        if let Some(id) = updated {
            self.refresh_profile(&id);
        }
    }

    fn refresh_profile(&mut self, id: &str) {
        let field = format!("agent:{id}:binary");
        if self.product.dialogs.fields.get(&field).is_some_and(|v| {
            v == self.product.settings["agents"][id]["binaryPath"]
                .as_str()
                .unwrap_or_default()
        }) {
            self.product.dialogs.fields.remove(&field);
        }
        self.fetch("settings.get", json!({}), "settings");
        self.fetch("agents.list", json!({}), "agents");
        if self.composer_agent().is_some_and(|a| a.id == id) {
            self.load_options(true);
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
