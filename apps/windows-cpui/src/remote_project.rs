//! Windows-only, opt-in remote folder picker. No connection or host scan on startup.
pub(crate) mod link;
mod sftp;
mod view;

use crate::Conversation;
use cpui::Ui;
use std::{path::PathBuf, time::Duration};
use tokio::{runtime::Handle, sync::oneshot, task::JoinHandle};

const ID: &str = "open-project-location";
fn alias(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.ends_with([' ', '.'])
        && !s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !s.chars().any(char::is_control)
}
fn absolute(path: &str) -> bool {
    path == "/"
        || path.len() <= 4096
            && path
                .strip_prefix('/')
                .is_some_and(|p| p.split('/').all(component))
}
fn openssh() -> std::io::Result<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(|p| PathBuf::from(p).join("System32/OpenSSH/ssh.exe"))
        .ok_or(std::io::ErrorKind::NotFound.into())
}

enum Page {
    Location,
    Hosts(Vec<String>),
    Directory {
        host: String,
        path: String,
        names: Vec<String>,
        browser: Box<sftp::Browser>,
    },
}
enum Action {
    Local,
    Hosts,
    List(String, String),
    Open(String, String),
    Cancel,
}
type Reply = Result<Page, &'static str>;
struct Request {
    task: JoinHandle<()>,
    rx: oneshot::Receiver<Reply>,
}
impl Drop for Request {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Picker {
    local: &'static str,
    generation: u64,
    page: Page,
    request: Option<Request>,
    error: Option<&'static str>,
    path: String,
    search: String,
    hits: Vec<usize>,
}

#[derive(Default)]
pub(crate) struct State {
    picker: Option<Picker>,
}

impl Picker {
    fn start(
        &mut self,
        rt: &Handle,
        ui: &Ui<'_>,
        work: impl Future<Output = Reply> + Send + 'static,
    ) {
        let (tx, rx) = oneshot::channel();
        let wake = ui.waker();
        let task = rt.spawn(async move {
            let value = tokio::time::timeout(Duration::from_secs(18), work)
                .await
                .unwrap_or(Err("timeout"));
            if tx.send(value).is_ok() {
                wake.wake();
            }
        });
        self.error = None;
        self.request = Some(Request { task, rx });
    }

    fn poll(&mut self) {
        let Some(request) = &mut self.request else {
            return;
        };
        let result = match request.rx.try_recv() {
            Ok(r) => r,
            Err(oneshot::error::TryRecvError::Empty) => return,
            Err(_) => Err("connect"),
        };
        self.request = None;
        match result {
            Ok(page) => {
                if let Page::Directory { path, .. } = &page {
                    self.path.clone_from(path)
                }
                self.page = page;
                self.search.clear();
                self.filter();
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn list(&mut self, rt: &Handle, ui: &Ui<'_>, host: String, path: String) {
        if !alias(&host) || !absolute(&path) {
            self.error = Some("path");
            return;
        }
        let old = std::mem::replace(&mut self.page, Page::Hosts(vec![host.clone()]));
        let cached = match old {
            Page::Directory {
                browser,
                host: prior,
                ..
            } if prior == host => Some(browser),
            _ => None,
        };
        self.path.clone_from(&path);
        self.start(rt, ui, async move {
            let mut browser = match cached {
                Some(b) => b,
                None => Box::new(sftp::Browser::connect(&host).await.map_err(|_| "connect")?),
            };
            let names = browser.list(&path).await.map_err(|_| "read")?;
            Ok(Page::Directory {
                host,
                path,
                names,
                browser,
            })
        });
    }
}

impl Conversation {
    pub(crate) fn choose_project(&mut self, ui: &mut Ui<'_>, local: &'static str) {
        if link::target().is_some() {
            self.report(
                if crate::assets::language(&self.product.prefs).starts_with("zh") {
                    "请回到本地 Arco 窗口选择另一个 SSH 项目。"
                } else {
                    "Choose another SSH project in the local Arco window."
                }
                .into(),
            );
            return;
        }
        let state = self.remote_projects.get_or_insert_with(Default::default);
        state.picker = Some(Picker {
            local,
            generation: self.generation,
            page: Page::Location,
            request: None,
            error: None,
            path: String::new(),
            search: String::new(),
            hits: Vec::new(),
        });
        ui.open_dialog(ID);
    }

    pub(crate) fn project_location(&mut self, ui: &mut Ui<'_>) {
        let Some(state) = self.remote_projects.as_mut() else {
            return;
        };
        let Some(p) = state.picker.as_mut() else {
            return;
        };
        if !ui.is_dialog_open(ID) || p.generation != self.generation {
            state.picker = None;
            ui.close_dialog(ID);
            return;
        }
        p.poll();
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        let Some(action) = p.view(ui, zh) else { return };
        match action {
            Action::Local => ui.show_file_dialog(p.local, cpui::FileDialog::open_folder()),
            Action::Cancel => {}
            Action::Open(host, path) => {
                if link::launch(&host, &path).is_err() {
                    p.error = Some("launch");
                    return;
                }
            }
            other => {
                let Some(rt) = &self.core_runtime else {
                    p.error = Some("connect");
                    return;
                };
                match other {
                    Action::Hosts => p.start(rt, ui, async {
                        let hosts = tokio::task::spawn_blocking(arco_ssh_terminal::config_hosts)
                            .await
                            .map_err(|_| "connect")?;
                        Ok(Page::Hosts(
                            hosts
                                .into_iter()
                                .map(|h| h.alias)
                                .filter(|h| alias(h))
                                .collect(),
                        ))
                    }),
                    Action::List(host, path) => p.list(rt, ui, host, path),
                    _ => unreachable!(),
                }
                return;
            }
        }
        ui.close_dialog(ID);
        state.picker = None;
    }
}

#[cfg(test)]
mod tests;
