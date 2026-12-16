//! Native MCP management is allocated only while visiting this settings category.
use super::*;
use arco_proto::rpc::McpServer;
use serde::Deserialize;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};
mod catalog;
mod editor;
mod market;
mod probe;
#[cfg(test)]
mod tests;
use editor::Editor;

mod persistence;
use persistence::Save;

struct Native {
    names: Vec<String>,
    labels: String,
}
type Outcome<T> = Result<T, &'static str>;
enum Job {
    Scan(PathBuf, Receiver<Outcome<Native>>),
    Probe(McpServer, Receiver<Outcome<probe::Report>>),
}

fn worker<T: Send + 'static>(
    ui: &Ui<'_>,
    task: impl FnOnce() -> Outcome<T> + Send + 'static,
) -> Receiver<Outcome<T>> {
    let wake = ui.waker();
    let (tx, rx) = mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("mcp-worker".into())
        .spawn(move || {
            if tx.send(task()).is_ok() {
                wake.wake()
            }
        })
        .is_err()
    {
        ui.waker().wake()
    }
    rx
}

fn ready<T>(rx: &Receiver<Outcome<T>>) -> Option<Outcome<T>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err("MCP worker stopped")),
    }
}

struct Summary {
    count: usize,
    names: String,
    tunnel: Option<bool>,
    cleanup_failed: bool,
}
#[derive(Default)]
pub(crate) struct Center {
    agent: String,
    revision: Option<u64>,
    path: PathBuf,
    save: Save,
    notice: Option<String>,
    servers: Vec<McpServer>,
    native: Option<Result<Native, &'static str>>,
    running: Option<Job>,
    checked: Option<(McpServer, Outcome<Summary>)>,
    editor: Option<Editor>,
    remove: Option<String>,
    market: market::Market,
    browsing: bool,
}

fn card(ui: &mut Ui<'_>, f: impl FnOnce(&mut Ui<'_>)) {
    group(ui, |ui| {
        ui.column().w_fill().p(16).gap(9).children(f);
    });
}
fn choice(ui: &mut Ui<'_>, label: &str, selected: bool) -> bool {
    if selected {
        ui.button(label).small().primary().clicked()
    } else {
        ui.button(label).outline().small().clicked()
    }
}

impl Conversation {
    pub(crate) fn local_mcp_allowed(&self) -> bool {
        #[cfg(windows)]
        if crate::remote_project::link::target().is_some() {
            return false;
        }
        self.product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| !info.remote_client)
    }
    pub(super) fn mcp_settings(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let t = |cn, en| if zh { cn } else { en };
        let Some(info) = self
            .product
            .host
            .app_info
            .as_ref()
            .filter(|_| self.local_mcp_allowed())
        else {
            ui.text(t(
                "仅本机可管理 MCP",
                "MCP management requires the local desktop",
            ));
            return;
        };
        if !self.product.settings_loaded || !self.product.connected {
            ui.text(t(
                "等待确认服务器配置，暂不可修改。",
                "Waiting for confirmed settings before editing.",
            ))
            .w_fill();
            if self.product.connected
                && ui
                    .button(t("重新读取", "Reload settings"))
                    .small()
                    .clicked()
            {
                self.fetch("settings.get", json!({}), "settings");
            }
            return;
        }
        let revision = self
            .product
            .revisions
            .get("settings")
            .copied()
            .unwrap_or_default();
        let state = self.product.mcp.get_or_insert_with(|| {
            Box::new(Center {
                agent: "codex".into(),
                ..Default::default()
            })
        });
        if matches!(state.save, Save::Pending(_)) {
            ui.text(t("正在保存…", "Saving…")).muted();
            return;
        }
        state.poll();
        state.market.poll();
        let busy = state.running.is_some() || state.market.busy();
        let mut next = None;
        ui.row()
            .w_fill()
            .pb(12)
            .gap(6)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                ui.row()
                    .disabled(busy || state.editor.is_some())
                    .gap(6)
                    .flex_wrap()
                    .children(|ui| {
                        for (id, name) in [("codex", "Codex"), ("claude", "Claude Code")]
                            .into_iter()
                            .chain(
                                self.product
                                    .agents
                                    .iter()
                                    .filter(|a| arco_core::registry::is_codex_profile(&a.id))
                                    .map(|a| (a.id.as_str(), a.name.as_str())),
                            )
                        {
                            if choice(ui, name, id == state.agent) && id != state.agent {
                                next = Some(id.to_owned())
                            }
                        }
                    });
            });
        if let Some(agent) = next {
            **state = Center {
                agent,
                ..Default::default()
            }
        }
        let config = &self.product.settings["agents"][&state.agent];
        let claude = state.agent == "claude";
        if state.revision != Some(revision) {
            state.revision = Some(revision);
            let servers = Vec::<McpServer>::deserialize(&config["mcpServers"]).unwrap_or_default();
            if state.servers != servers {
                state.servers = servers;
                state.checked = None;
                state.remove = None;
            }
            let key = if claude {
                "CLAUDE_CONFIG_DIR"
            } else {
                "CODEX_HOME"
            };
            let dir = config["env"]
                .as_object()
                .and_then(|env| env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
                .and_then(|(_, v)| v.as_str());
            let path =
                arco_core::mcp::native_path(std::path::Path::new(&info.home_dir), claude, dir);
            if state.path != path {
                state.path = path;
                state.native = None;
                state.checked = None;
            }
        }
        if state.native.is_none() && state.running.is_none() {
            let path = state.path.clone();
            state.running = Some(Job::Scan(
                path.clone(),
                worker(ui, move || {
                    let names = arco_core::mcp::native_names(&path, claude)?;
                    let mut labels = names
                        .iter()
                        .take(128)
                        .map(|n| n.chars().take(128).collect::<String>())
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    if names.len() > 128 {
                        labels.push_str("  …")
                    }
                    Ok(Native { names, labels })
                }),
            ));
        }
        if let Some(message) = &state.notice {
            ui.text(message).w_fill();
        }
        if let Some(servers) = state.draw(ui, zh) {
            self.save_mcp(servers);
        }
    }
}

impl Center {
    fn poll(&mut self) {
        match &self.running {
            Some(Job::Scan(path, rx)) => {
                let Some(result) = ready(rx) else { return };
                if path == &self.path {
                    self.native = Some(result)
                }
            }
            Some(Job::Probe(server, rx)) => {
                let Some(result) = ready(rx) else { return };
                if self.servers.contains(server) {
                    self.checked = Some((
                        server.clone(),
                        result.map(|r| Summary {
                            count: r.tools.len(),
                            names: r.tools.join("  ·  "),
                            tunnel: r.tunnel,
                            cleanup_failed: r.cleanup_failed,
                        }),
                    ));
                }
            }
            None => return,
        }
        self.running = None;
    }
    fn draw(&mut self, ui: &mut Ui<'_>, zh: bool) -> Option<Vec<McpServer>> {
        let t = |cn, en| if zh { cn } else { en };
        if self.editor.is_none() {
            ui.row()
                .w_fill()
                .gap(8)
                .pb(12)
                .items_center()
                .children(|ui| {
                    if choice(ui, t("已安装", "Installed"), !self.browsing) {
                        self.browsing = false
                    }
                    if choice(ui, t("插件市场", "Marketplace"), self.browsing) {
                        self.browsing = true;
                        self.remove = None
                    }
                });
            if self.browsing {
                self.editor = self.market.draw(
                    ui,
                    zh,
                    &self.servers,
                    self.native
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .map(|n| n.names.as_slice()),
                );
                if self.editor.is_some() {
                    ui.waker().wake();
                }
                return None;
            }
        }
        let mut patch = None;
        let mut test = None;
        let busy = self.running.is_some();
        ui.row()
            .w_fill()
            .items_center()
            .gap(8)
            .pb(10)
            .children(|ui| {
                ui.text(if self.browsing {
                    t("确认安装", "Review installation")
                } else {
                    t("Arco 管理", "Managed by Arco")
                })
                .font_semibold()
                .w_fill();
                if self.editor.is_none()
                    && ui
                        .button(t("+ 添加服务器", "+ Add server"))
                        .small()
                        .clicked()
                {
                    self.editor = Some(Editor::new(McpServer {
                        enabled: true,
                        ..Default::default()
                    }));
                    self.remove = None;
                }
            });
        if let Some(editor) = &mut self.editor {
            match editor.form(ui, zh) {
                Some(false) => self.editor = None,
                Some(true) => {
                    let result = editor.parse().and_then(|s| {
                        let mut servers = self.servers.clone();
                        if let Some(name) = &editor.original {
                            let old = servers
                                .iter_mut()
                                .find(|v| &v.name == name)
                                .ok_or("Server changed. Reopen the editor.")?;
                            *old = s.clone();
                        } else {
                            servers.push(s.clone())
                        }
                        arco_core::mcp::validate(&servers)?;
                        Ok((s, servers))
                    });
                    match result {
                        Err(e) => editor.error = Some(e),
                        Ok((s, _)) if editor.preview() => {
                            let mut e = Editor::new(s);
                            e.original = None;
                            self.editor = Some(e)
                        }
                        Ok((_, servers)) => patch = Some(servers),
                    }
                }
                None => {}
            }
        } else if self.servers.is_empty() {
            card(ui, |ui| {
                ui.text(t("尚未添加服务器", "No managed servers yet"))
                    .font_semibold();
                ui.text(t(
                    "通过本地命令、HTTP 地址或 JSON 配置添加服务。只对所选 Agent 生效。",
                    "Add a command, HTTP endpoint or JSON configuration for the selected agent.",
                ))
                .muted()
                .text_sm()
                .w_fill();
            });
        } else {
            for (i, s) in self.servers.iter().enumerate() {
                ui.key(&s.name, |ui| {
                    card(ui, |ui| {
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            let icon = assets::settings_icon(ui, "plug", 0x087f78, 28.);
                            ui.image(&icon).size(28, 28);
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.text(&s.name)
                                    .font_semibold()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&s.name);
                                let detail = if s.url.is_empty() {
                                    format!("stdio  ·  {}", s.command)
                                } else {
                                    format!("HTTP  ·  {}", s.url)
                                };
                                ui.text(&detail)
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&detail);
                            });
                            let mut on = s.enabled;
                            if toggle(ui, &mut on, &s.name) {
                                let mut list = self.servers.clone();
                                list[i].enabled = on;
                                patch = Some(list)
                            }
                        });
                        if self.remove.as_ref() == Some(&s.name) {
                            ui.text(t(
                                "从当前 Agent 移除这个服务？",
                                "Remove this server from the selected agent?",
                            ))
                            .w_fill();
                            dialog_footer(ui, |ui| {
                                if ui.button(t("取消", "Cancel")).small().outline().clicked() {
                                    self.remove = None
                                }
                                if danger_outline(ui, t("确认移除", "Confirm removal")) {
                                    let mut list = self.servers.clone();
                                    list.remove(i);
                                    patch = Some(list);
                                    self.remove = None;
                                }
                            });
                        } else {
                            ui.row()
                                .w_fill()
                                .gap(6)
                                .flex_wrap()
                                .items_center()
                                .children(|ui| {
                                    let testing = self.running.as_ref().is_some_and(
                                        |v| matches!(v,Job::Probe(server,_) if server==s),
                                    );
                                    ui.row().disabled(busy).children(|ui| {
                                        if ui
                                            .button(if testing {
                                                t("检测中…", "Checking…")
                                            } else {
                                                t("测试连接", "Test connection")
                                            })
                                            .small()
                                            .outline()
                                            .tooltip(t("使用桌面环境列出工具，不调用工具。","Uses the desktop environment. Lists tools without calling them."))
                                            .clicked()
                                        {
                                            test = Some(s.clone())
                                        }
                                    });
                                    if ui.button(t("编辑", "Edit")).small().outline().clicked() {
                                        self.editor = Some(Editor::new(s.clone()))
                                    }
                                    if danger_outline(ui, t("移除", "Remove")) {
                                        self.remove = Some(s.name.clone())
                                    }
                                });
                        }
                        if let Some((server, result)) = &self.checked
                            && server == s
                        {
                            match result {
                                Ok(Summary {
                                    count,
                                    names,
                                    tunnel,
                                    cleanup_failed,
                                }) => {
                                    ui.badge(format!(
                                        "{} · {}",
                                        t("已列出工具", "Tools listed"),
                                        count
                                    ))
                                    .success();
                                    ui.text(names).mono().text_sm().w_fill().selectable();
                                    if let Some(open) = tunnel {
                                        ui.text(if *open {
                                            t(
                                                "本地隧道端口可达，未验证远端记忆读取。",
                                                "Local tunnel reachable. Remote reads unverified.",
                                            )
                                        } else {
                                            t(
                                                "本地隧道端口 18888 不可达，远端记忆不可用。",
                                                "Local tunnel port 18888 unreachable.",
                                            )
                                        })
                                        .w_fill()
                                        .text_sm();
                                    }
                                    if *cleanup_failed {
                                        ui.text(t(
                                            "未确认连接已释放。",
                                            "Session cleanup not confirmed.",
                                        ))
                                        .text_sm()
                                        .w_fill();
                                    }
                                }
                                Err(e) => {
                                    ui.text(format!("{} · {e}", t("连接失败", "Check failed")))
                                        .w_fill();
                                }
                            }
                        }
                    })
                });
            }
        }
        if let Some(server) = test {
            self.checked = None;
            self.running = Some(Job::Probe(
                server.clone(),
                worker(ui, move || probe::check(&server)),
            ))
        }
        if self.browsing {
            return patch;
        }
        ui.row()
            .w_fill()
            .gap(8)
            .pb(10)
            .items_center()
            .children(|ui| {
                ui.text(t("Agent 原有配置", "Agent configuration"))
                    .font_semibold()
                    .w_fill();
                if !busy
                    && ui
                        .button(t("重新扫描", "Rescan"))
                        .outline()
                        .small()
                        .clicked()
                {
                    self.native = None;
                    ui.waker().wake()
                }
            });
        card(ui, |ui| {
            ui.text(t(
                "只读 · 仅显示用户级服务名称，保留原有配置。",
                "Read only · user-level names only. Original settings are preserved.",
            ))
            .muted()
            .text_sm()
            .w_fill();
            match &self.native {
                None => {
                    ui.text(t("正在读取…", "Reading…")).muted();
                }
                Some(Err(e)) => {
                    ui.text(*e).w_fill();
                }
                Some(Ok(native)) if native.names.is_empty() => {
                    ui.text(t("未发现服务器", "No servers found")).muted();
                }
                Some(Ok(native)) => {
                    ui.text(&native.labels).mono().w_fill().selectable();
                }
            }
        });
        patch
    }
}
