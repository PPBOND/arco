//! Paired computers share the main window. Each opened computer is a complete native view with
//! its own relay backend, drafts and panes. The sidebar's device list switches the whole window
//! between the local view and one computer, the way the local core is shown.
use crate::{Conversation, backend::Backend};
use arco_mobile::{Controller, Operation, Vault, View};
use cpui::Ui;
use serde_json::{Map, Value};
use std::{collections::HashMap, fs, io::Write, path::PathBuf, sync::Arc, time::Duration};
use stellar_agent_windows_identity::{
    admits_only_current_user, create_owner_only_directory, dpapi_protect, dpapi_unprotect,
};

mod closing;
mod computers;
mod controls;
mod desktop;
mod groups;
mod guest;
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

fn vault(home: &str) -> PathBuf {
    PathBuf::from(home).join("controllers-v1")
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

/// The local pairing directory: invitations, saved cards, renaming and removal. Opened computers
/// have backends of their own and never go through this controller.
struct Workspace {
    client: Arc<Controller>,
    view: View,
    busy: bool,
    restart: bool,
    input: String,
    rename: Option<(String, String)>,
    confirm: Option<(String, Operation)>,
}

/// A paired computer that a view connects to. Its card stays in the local vault and is only read.
#[derive(Clone)]
pub(crate) struct Computer {
    card: String,
    vault: PathBuf,
    pub(crate) latency: crate::backend::RelayLatency,
}

impl Computer {
    pub(crate) async fn connect(&self) -> Result<arco_mobile::Paired, arco_mobile::Failure> {
        arco_mobile::connect_paired(&LocalVault(self.vault.clone()), &self.card).await
    }
}

/// Window appearance, layout and this PC's terminals. They belong to this PC, so every computer
/// shown in the window follows the local view, and none of them is stored on a computer.
/// Preferences about a computer's own threads stay with that computer.
const SHARED: [&str; 30] = [
    "theme",
    "themeId",
    "customThemes",
    "language",
    "fontSans",
    "fontMono",
    "fontStyle",
    "fontScale",
    "chatFontSize",
    "uiZoom",
    "paperGrain",
    "codeWrap",
    "chatWidth",
    "chatColumnWidth",
    "workspaceChatWidth",
    "sidebarCollapsed",
    "sidebarWidth",
    "fileTreeWidth",
    "drawerWidth",
    "browserWidth",
    "openLinksIn",
    "confirmLinks",
    "linkSites",
    "knownLinkSites",
    "composerShowLimits",
    "composerShowContext",
    "sshRecent",
    "sshSessionList",
    "sshLogins",
    "sshBackground",
];

/// A computer's view writes its preferences document without this PC's window preferences.
pub(crate) fn strip_shared(prefs: &mut Value) {
    if let Some(prefs) = prefs.as_object_mut() {
        for key in SHARED {
            prefs.remove(key);
        }
    }
}

/// What makes a view the view of a paired computer inside the local window.
pub(crate) struct Guest {
    computer: Computer,
    pub(crate) name: String,
    drafts: PathBuf,
    /// Why the computer could not be reached or verified, until it connects again.
    pub(crate) failure: Option<arco_mobile::Failure>,
    /// The local values of [`SHARED`] last copied into this view.
    copied: Map<String, Value>,
    /// Shared preferences edited in this view, for the local view to apply and keep.
    pub(crate) edited: Map<String, Value>,
    /// System notifications for the local window to show.
    pub(crate) alerts: Vec<Value>,
    /// A settings page the local view should open, asked from this view's sidebar.
    pub(crate) local_page: Option<&'static str>,
    pub(crate) revoked: bool,
}

/// What a computer's view asked of the local window during its last frame.
struct Requests {
    edited: Map<String, Value>,
    alerts: Vec<Value>,
    page: Option<&'static str>,
    revoked: bool,
}

impl Requests {
    fn take(view: &mut Conversation) -> Option<Self> {
        let g = view.guest.as_deref_mut()?;
        if g.edited.is_empty() && g.alerts.is_empty() && g.local_page.is_none() && !g.revoked {
            return None;
        }
        Some(Self {
            edited: std::mem::take(&mut g.edited),
            alerts: std::mem::take(&mut g.alerts),
            page: g.local_page.take(),
            revoked: std::mem::take(&mut g.revoked),
        })
    }
}

/// A stable scope for the global widget keys of one computer's view. The local view uses 0.
fn scope(card: &str) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(card) | 1
}

/// Notification targets name the computer and its thread, so a click opens the right view.
const ALERT_PREFIX: &str = "computer:";

fn alert_target(card: &str, thread: &str) -> String {
    format!("{ALERT_PREFIX}{card}:{thread}")
}

pub(crate) fn parse_alert_target(target: &str) -> Option<(&str, &str)> {
    let (card, thread) = target.strip_prefix(ALERT_PREFIX)?.split_once(':')?;
    (!card.is_empty() && !thread.is_empty()).then_some((card, thread))
}

#[cfg(test)]
impl Panel {
    pub(crate) fn sample_directory(&mut self, view: View) {
        self.computers.as_mut().unwrap().sample_directory(view);
    }

    pub(crate) fn sample_computer(&mut self, computer: Box<Conversation>) {
        self.computers.as_mut().unwrap().sample_computer(computer);
    }

    pub(crate) fn sample_disconnect(&mut self, id: &str) {
        self.computers.as_mut().unwrap().disconnect(id);
    }

    pub(crate) fn sample_opened(&self) -> Vec<String> {
        let c = self.computers.as_ref().unwrap();
        c.guests.keys().cloned().collect()
    }

    /// The closed computers whose drafts are not on disk yet.
    pub(crate) fn sample_closing(&self) -> Vec<String> {
        let c = self.computers.as_ref().unwrap();
        c.leaving.keys().cloned().collect()
    }

    pub(crate) fn sample_shown(&mut self) -> Option<&mut Conversation> {
        let c = self.computers.as_mut()?;
        let id = c.active.clone()?;
        c.guests.get_mut(&id).map(|guest| &mut **guest)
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

#[cfg(test)]
#[test]
fn notification_targets_keep_the_computer_with_its_thread() {
    let target = alert_target("card", "codex:019");
    assert_eq!(parse_alert_target(&target), Some(("card", "codex:019")));
    assert_eq!(parse_alert_target("codex:019"), None);
    assert_eq!(parse_alert_target("computer::thread"), None);
    assert_ne!(scope("a"), 0);
    assert_ne!(scope("a"), scope("b"));
}

impl Conversation {
    /// An address and a key that were typed, and codes for new devices, go with their page.
    fn leave_remote_page(&mut self) {
        if self.product.settings_page.as_deref() != Some("remote") {
            if self.relay_setup_pending() {
                self.cancel_relay_setup()
            }
            self.relay.clear_setup();
            self.leave_add_device();
        }
    }

    pub(crate) fn poll_computers(&mut self, ui: &mut Ui<'_>) {
        if self.guest.is_some() {
            return;
        }
        self.leave_remote_page();
        let home = match self
            .product
            .host
            .app_info
            .as_ref()
            .filter(|a| !a.remote_client)
        {
            Some(app)
                if self
                    .relay
                    .computers
                    .as_ref()
                    .is_some_and(|c| c.home == app.data_dir) =>
            {
                None
            }
            Some(app) => Some(Some(app.data_dir.clone())),
            None => Some(None),
        };
        self.poll_closed_computers(ui.waker());
        if let Some(home) = home {
            self.close_computers();
            if self.computers_closing() {
                // The list of the old home stays until the drafts of its computers are saved.
                ui.request_repaint_after(closing::PAUSE);
                return;
            }
            self.relay.computers = home.map(|home| Box::new(Computers::new(home)));
        }
        // Opened computers reconnect once the local view has its conversations, never before.
        let settled = self.product.catalogue.loaded && !self.awaiting_last_thread();
        let Some(c) = self.relay.computers.as_mut() else {
            return;
        };
        c.poll(ui, &self.product.prefs, settled);
        if std::mem::take(&mut c.changed) {
            let ids = serde_json::json!(c.opened_ids());
            if self.product.prefs["openComputers"] != ids {
                self.pref("openComputers", ids);
            }
        }
    }

    pub(crate) fn open_add_computer(&mut self) {
        if let Some(c) = self.relay.computers.as_mut() {
            self.product.settings_page = None;
            c.add();
        }
    }

    /// The pairing form replaces the local view. An opened computer replaces the whole window.
    pub(crate) fn remote_active(&self) -> bool {
        self.guest.is_none()
            && self
                .relay
                .computers
                .as_ref()
                .is_some_and(|c| c.active.is_some())
    }

    /// A switch requested inside a guest frame takes effect before its browser polls for work.
    pub(crate) fn leaving_computer(&self) -> bool {
        self.guest.as_ref().is_some_and(|guest| {
            self.relay
                .computers
                .as_ref()
                .is_some_and(|c| c.active.as_ref() != Some(&guest.computer.card))
        })
    }

    /// Shows the local view again. A computer's view stays on that computer: its own controls
    /// never send the window back.
    pub(crate) fn return_local(&mut self) {
        if self.guest.is_some() {
            return;
        }
        if let Some(c) = self.relay.computers.as_mut() {
            c.active = None;
        }
    }

    /// The shown computer, if the window shows one.
    fn shown_computer(&self) -> Option<&str> {
        let c = self.relay.computers.as_ref()?;
        c.active
            .as_deref()
            .filter(|id| !id.is_empty() && c.guests.contains_key(*id))
    }

    /// Renders the selected computer in place of the local view. False leaves the frame to the
    /// local view. Local settings and local confirmations always belong to this PC.
    pub(crate) fn show_computer(&mut self, ui: &mut Ui<'_>) -> bool {
        if self.guest.is_some() {
            return false;
        }
        self.poll_computers(ui);
        if self.product.settings_page.is_some() || self.product.dialogs.confirm.is_some() {
            self.return_local();
        }
        let shown = self.shown_computer().map(str::to_owned);
        self.conceal_left_view(ui, shown.as_deref());
        if let Some(c) = self.relay.computers.as_mut() {
            for (id, guest) in &mut c.guests {
                if Some(id) != shown.as_ref()
                    && let Some(browser) = &mut guest.browser
                {
                    browser.idle(ui, false);
                }
            }
        }
        let Some(id) = shown else {
            return false;
        };
        let c = self.relay.computers.as_mut().unwrap();
        let mut guest = c.guests.remove(&id).unwrap();
        c.shown = Some(desktop::Shown::of(&id, &guest));
        c.local_browser = self.browser.take();
        self.share_preferences(&mut guest);
        guest.set_computer_visible(self.product.host.visible);
        // The view renders the shared device list in its sidebar and can switch the window. It
        // also shows this PC's terminals, which the local view keeps running.
        std::mem::swap(&mut self.relay.computers, &mut guest.relay.computers);
        std::mem::swap(&mut self.ssh, &mut guest.ssh);
        crate::instance::within(scope(&id), || {
            ui.key(("computer", &id), |ui| guest.computer_frame(ui));
        });
        std::mem::swap(&mut self.ssh, &mut guest.ssh);
        std::mem::swap(&mut self.relay.computers, &mut guest.relay.computers);
        let requests = Requests::take(&mut guest);
        let c = self.relay.computers.as_mut().unwrap();
        c.shown = None;
        self.browser = c.local_browser.take();
        if c.closing.as_deref() == Some(&id) {
            // Disconnected from its own sidebar: its circuit closes now, its drafts stay.
            c.closing = None;
            guest.conceal_computer(ui);
            c.close(id.clone(), guest);
        } else {
            c.guests.insert(id.clone(), guest);
        }
        if c.active.as_deref() != Some(&id) {
            // The view switched the window during its frame. Show the next view at once.
            ui.request_repaint();
        }
        self.apply_computer_requests(&id, requests);
        if !ui.input().down {
            // Shared edits wait for a pane drag to end, as local pane widths do.
            self.flush_prefs();
        }
        if self.browser.is_some() {
            // A local page must never cover the computer shown in its place.
            self.sync_browser(ui);
        }
        true
    }

    /// When the window stops showing a view, its native page and microphone stop with it.
    fn conceal_left_view(&mut self, ui: &mut Ui<'_>, shown: Option<&str>) {
        let Some(c) = self.relay.computers.as_mut() else {
            return;
        };
        if c.last_shown.as_deref() == shown {
            return;
        }
        let left = std::mem::replace(&mut c.last_shown, shown.map(str::to_owned));
        match left {
            Some(left) => {
                if let Some(guest) = c.guests.get_mut(&left) {
                    guest.conceal_computer(ui);
                }
            }
            None => {
                self.hide_browser_pane(ui);
                self.each_pane(Self::cancel_voice);
            }
        }
    }

    /// Keeps opened computers current in the background and tells each whether it is visible.
    pub(crate) fn update_computers(&mut self, waker: cpui::Waker) {
        self.poll_closed_computers(waker.clone());
        let visible = self.product.host.visible;
        let Some(c) = self.relay.computers.as_mut() else {
            return;
        };
        let mut asked = Vec::new();
        for (id, guest) in &mut c.guests {
            guest.set_computer_visible(visible && c.active.as_ref() == Some(id));
            guest.keep_computer_current(waker.clone());
            if let Some(requests) = Requests::take(guest) {
                asked.push((id.clone(), requests));
            }
        }
        for (id, requests) in asked {
            self.apply_computer_requests(&id, Some(requests));
        }
    }

    /// The local count plus every opened computer's, for the window's badge.
    pub(crate) fn computers_badge(&self) -> u32 {
        self.relay.computers.as_ref().map_or(0, |c| {
            c.guests
                .values()
                .map(|guest| guest.product.notices.count())
                .sum()
        })
    }

    /// Opens a clicked notification of a computer's thread in that computer's view.
    pub(crate) fn open_computer_alert(&mut self, target: &str) -> bool {
        let Some((card, thread)) = parse_alert_target(target) else {
            return false;
        };
        let Some(c) = self.relay.computers.as_mut() else {
            return true;
        };
        if let Some(guest) = c.guests.get_mut(card) {
            c.active = Some(card.to_owned());
            self.product.settings_page = None;
            guest.product.settings_page = None;
            guest.open(thread.to_owned());
            guest.locate_session(thread);
        }
        true
    }

    /// Flushes every computer's drafts and closes their circuits, for a quit or a new local home.
    pub(crate) fn close_computers(&mut self) {
        let Some(c) = self.relay.computers.as_mut() else {
            return;
        };
        c.active = None;
        c.last_shown = None;
        for (id, guest) in std::mem::take(&mut c.guests) {
            c.close(id, guest);
        }
        self.detached_windows.append(&mut c.detached_windows);
        if c.removing_cards() {
            c.poll_directory(true);
        }
        self.voice.take_over(&mut c.voice);
    }

    /// Does what a computer's view asked of the local window during its last frame.
    fn apply_computer_requests(&mut self, id: &str, requests: Option<Requests>) {
        let Some(Requests {
            edited,
            alerts,
            page,
            revoked,
        }) = requests
        else {
            return;
        };
        if !edited.is_empty() {
            // As a local edit, except that a pane drag writes once it ends.
            for (key, value) in &edited {
                self.product.resize_prefs.remove(key);
                self.product.prefs[key.as_str()] = value.clone();
            }
            self.product.sidebar.dirty = true;
            self.queue_prefs(edited);
        }
        for alert in alerts {
            self.fetch("app.notify", alert, "ignore");
        }
        if let Some(page) = page {
            self.return_local();
            self.product.settings_page = Some(page.into());
            if page == "remote" {
                self.start_add_device();
            }
        }
        if revoked && let Some(c) = self.relay.computers.as_mut() {
            c.forget(id);
        }
    }

    /// Copies the local appearance into a computer's view when it changed here, after the view's
    /// own preferences were read, or when the view first opens.
    fn share_preferences(&self, guest: &mut Conversation) {
        let Some(g) = guest.guest.as_mut() else {
            return;
        };
        for key in SHARED {
            let local = &self.product.prefs[key];
            if g.copied.get(key) != Some(local) {
                g.copied.insert(key.into(), local.clone());
                guest.product.resize_prefs.remove(key);
                guest.product.prefs[key] = local.clone();
                // Labels such as the sidebar's follow the language and layout like a local edit.
                guest.product.sidebar.dirty = true;
            }
        }
    }
}
