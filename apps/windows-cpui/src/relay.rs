//! Local and paired computers share the main window, each with its own backend.
use crate::{Conversation, document::Picture};
use arco_mobile::{Controller, Operation, Vault, View};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::Ui;
use std::{
    cell::RefCell, collections::HashMap, fs, io::Write, path::PathBuf, sync::Arc, time::Duration,
};
use stellar_agent_windows_identity::{
    admits_only_current_user, create_owner_only_directory, dpapi_protect, dpapi_unprotect,
};

mod computers;
mod controls;
mod conversation;
mod desktop;
mod groups;
mod host;
use crate::assets;
use controls::*;
use desktop::Computers;

struct LocalVault(PathBuf);
impl LocalVault {
    fn path(&self, id: &str) -> Option<PathBuf> {
        uuid::Uuid::parse_str(id)
            .ok()
            .filter(|v| v.to_string() == id)?;
        let dir = &self.0;
        if !dir.try_exists().ok()? {
            create_owner_only_directory(dir).ok()?
        }
        if !dir.symlink_metadata().ok()?.is_dir() || !admits_only_current_user(dir, true).ok()? {
            return None;
        }
        Some(dir.join(format!("{id}.card")))
    }
}

impl Vault for LocalVault {
    fn ids(&self) -> Option<Vec<String>> {
        if !self.0.try_exists().ok()? {
            return Some(Vec::new());
        }
        self.path(&uuid::Uuid::nil().to_string())?;
        let mut result = Vec::new();
        for entry in fs::read_dir(&self.0).ok()? {
            let name = entry.ok()?.file_name();
            if let Some(id) = name.to_str()?.strip_suffix(".card") {
                result.push(id.to_owned())
            }
        }
        Some(result)
    }
    fn load(&self, id: String) -> Option<Vec<u8>> {
        let path = self.path(&id)?;
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 9 * 1024 * 1024 {
            return None;
        }
        dpapi_unprotect(&fs::read(path).ok()?).ok()
    }
    fn store(&self, id: String, mut data: Vec<u8>) -> bool {
        let sealed = dpapi_protect(&data);
        data.fill(0);
        let (Some(path), Ok(sealed)) = (self.path(&id), sealed) else {
            return false;
        };
        let Ok(mut temp) = tempfile::NamedTempFile::new_in(&self.0) else {
            return false;
        };
        temp.write_all(&sealed)
            .and_then(|_| temp.as_file().sync_all())
            .is_ok()
            && temp.persist(path).is_ok()
    }
    fn remove(&self, id: String) -> bool {
        self.path(&id).is_some_and(|p| fs::remove_file(p).is_ok())
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    setup: host::Setup,
    pub(crate) show_other: bool,
    web: String,
    offer: serde_json::Value,
    qr: Option<cpui::Bitmap>,
    browser_qr: bool,
    invites: host::Invites,
    pub(crate) computers: Option<Box<Computers>>,
}

struct Workspace {
    client: Arc<Controller>,
    view: View,
    busy: bool,
    restart: bool,
    connecting: Option<String>,
    disconnecting: bool,
    collapsed: bool,
    input: String,
    path: String,
    agent: String,
    rename: Option<(String, String)>,
    show_files: bool,
    answers: HashMap<(String, String), Vec<String>>,
    confirm: Option<(String, Operation)>,
    picture: Option<RefCell<Picture>>,
}

fn permission_label(title: &str, kind: &str) -> String {
    let scope = match kind {
        "AllowOnce" => tr("允许一次", "Allow once"),
        "AllowAlways" => tr("始终允许", "Always allow"),
        "RejectOnce" => tr("拒绝一次", "Deny once"),
        "RejectAlways" => tr("始终拒绝", "Always deny"),
        _ => return title.to_owned(),
    };
    if [
        "allow",
        "deny",
        "reject",
        "allow once",
        "deny once",
        "always allow",
        "always deny",
        "允许",
        "拒绝",
        "允许一次",
        "拒绝一次",
        "始终允许",
        "始终拒绝",
    ]
    .iter()
    .any(|s| s.eq_ignore_ascii_case(title.trim()))
    {
        scope.into()
    } else {
        format!("{title} · {scope}")
    }
}

#[cfg(test)]
impl Panel {
    pub(crate) fn sample_workspace(&mut self, view: View) {
        let computers = self.computers.as_mut().unwrap();
        computers.sample(view);
    }

    pub(crate) fn sample_current(&self) -> (&View, &str) {
        let c = self.computers.as_ref().unwrap();
        let view = &c.open[c.active.as_ref().unwrap()].view;
        (view, c.drafts.get(&key(view)).map_or("", String::as_str))
    }

    pub(crate) fn sample_zh_conversation(&mut self) {
        let computers = self.computers.as_mut().unwrap();
        let view = &mut computers.current_mut().unwrap().view;
        view.host = "工作室".into();
        view.title = "检查本次修改".into();
        view.threads[0].title = view.title.clone();
        view.threads[1].title = "恢复历史会话".into();
        view.threads[2].title = "预览文件内容".into();
        view.items[0].detail = "帮我检查一下刚才的改动，尤其是断线重连。".into();
        view.items[1].detail="重连后会重新核对发送回执。\n\n配对和历史记录测试已通过，还需要运行完整测试来检查并发场景。".into();
        view.approvals[0].title = "允许运行项目测试吗？".into();
        let scope = key(view);
        computers
            .drafts
            .insert(scope, "也请检查一下重试时会不会重复发送。".into());
    }

    pub(crate) fn sample_long_request(&mut self) {
        self.computers
            .as_mut()
            .unwrap()
            .current_mut()
            .unwrap()
            .view
            .approvals[0]
            .detail = (1..=30)
            .map(|n| format!("Check {n} of 30 · Review before allowing access."))
            .collect::<Vec<_>>()
            .join("\n");
    }
}

#[cfg(test)]
#[test]
fn relay_vault_is_private_and_replaces_atomically() {
    let root = tempfile::tempdir().unwrap();
    let vault = LocalVault(root.path().join("controllers"));
    let id = uuid::Uuid::new_v4().to_string();
    assert!(vault.ids().unwrap().is_empty());
    assert!(!vault.store("../invalid".into(), vec![1]));
    assert!(vault.store(id.clone(), b"first".to_vec()));
    assert!(vault.store(id.clone(), b"second".to_vec()));
    assert_ne!(fs::read(vault.path(&id).unwrap()).unwrap(), b"second");
    assert_eq!(vault.load(id.clone()).unwrap(), b"second");
    assert!(vault.remove(id));
    assert!(vault.ids().unwrap().is_empty());
}

impl Conversation {
    pub(crate) fn poll_computers(&mut self, ui: &mut Ui<'_>) {
        if self.product.settings_page.as_deref() != Some("remote") {
            if self.relay_setup_pending() {
                self.cancel_relay_setup()
            }
            self.relay.clear_setup();
            self.leave_add_device();
        }
        let Some(app) = self
            .product
            .host
            .app_info
            .as_ref()
            .filter(|a| !a.remote_client)
        else {
            self.relay.computers = None;
            return;
        };
        let panel = &mut self.relay;
        if panel
            .computers
            .as_ref()
            .is_none_or(|c| c.home != app.data_dir)
        {
            panel.computers = Some(Box::new(Computers::new(app.data_dir.clone())));
        }
        panel.computers.as_mut().unwrap().poll(ui);
    }

    pub(crate) fn open_add_computer(&mut self) {
        if let Some(c) = self.relay.computers.as_mut() {
            self.product.settings_page = None;
            c.add();
        }
    }

    pub(crate) fn remote_active(&self) -> bool {
        self.relay
            .computers
            .as_ref()
            .is_some_and(|c| c.active.is_some())
    }

    pub(crate) fn return_local(&mut self) {
        if let Some(c) = self.relay.computers.as_mut() {
            c.active = None;
        }
    }
}

type Scope = (String, String, String);
type Drafts = HashMap<Scope, String>;

fn key(v: &View) -> Scope {
    (v.card.clone(), v.project.clone(), v.thread.clone())
}

impl Workspace {
    fn poll(&mut self, drafts: &mut Drafts) -> bool {
        let mut changed = false;
        for _ in 0..16 {
            let Some(batch) = self.client.try_batch() else {
                break;
            };
            changed = true;
            if batch.completed {
                self.busy = false
            }
            if let Some(next) = batch.snapshot {
                if let Some(sent) = &next.confirmed {
                    let owner = (next.card.clone(), sent.project.clone(), sent.thread.clone());
                    if drafts.get(&owner) == Some(&sent.text) {
                        drafts.remove(&owner);
                    }
                }
                if next.generation != self.view.generation || key(&next) != key(&self.view) {
                    self.path.clear();
                    self.rename = None;
                    self.show_files = false;
                    self.agent.clear();
                    self.answers.clear();
                    self.confirm = None;
                }
                self.picture = (!next.image.is_empty()).then(|| {
                    RefCell::new(Picture::Encoded {
                        mime: "image/png".into(),
                        data: STANDARD.encode(&next.image),
                    })
                });
                self.view = next;
            } else if batch.generation == self.view.generation
                && batch.first_seq == self.view.seq + 1
                && let Some(item) = self
                    .view
                    .items
                    .iter_mut()
                    .rev()
                    .find(|row| row.id == batch.item)
            {
                item.detail.push_str(&batch.delta);
                self.view.seq = batch.last_seq;
            }
        }
        changed
    }
}
