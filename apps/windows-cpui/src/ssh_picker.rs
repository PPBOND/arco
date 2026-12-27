use super::*;
use crate::ssh_hosts::rows;

impl Terminals {
    pub(super) fn open_picker(&mut self, ui: &mut Ui<'_>, prefs: &serde_json::Value) {
        if self.pending.is_some() || self.picker.native_pending {
            return;
        }
        self.picker.epoch = self.picker.epoch.wrapping_add(1);
        self.menu_open = false;
        self.host_menu_open = false;
        self.picker.open = true;
        self.picker.opening = true;
        self.picker.form = None;
        self.picker.query.clear();
        self.picker.active = 0;
        self.picker.loaded = false;
        self.picker.hosts.clear();
        self.picker.error.clear();
        self.picker.focus = true;
        self.picker.book = Book::read(prefs);
        self.host_rows = None;
        self.password.clear();
        let epoch = self.picker.epoch;
        let tx = self.tx.clone();
        let waker = ui.waker();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Hosts(epoch, arco_ssh_terminal::config_hosts()));
            waker.wake();
        });
    }
    pub(super) fn picker_event(&mut self, event: Event) {
        match event {
            Event::Hosts(epoch, hosts) if epoch == self.picker.epoch => {
                self.picker.hosts = hosts;
                self.picker.loaded = true;
                if let Some(previous) = self.host_rows.take() {
                    let found = self.matching_hosts();
                    // Config details can insert matches above a keyboard selection.
                    if let Some(active) = previous.get(self.picker.active)
                        && let Some(index) =
                            found.iter().position(|row| row.target == active.target)
                    {
                        self.picker.active = index;
                    }
                    self.host_rows = Some(found);
                }
            }
            Event::Identity(epoch, identity) if epoch == self.picker.epoch => {
                self.picker.native_pending = false;
                if let Some(identity) = identity {
                    self.identity = identity;
                }
                self.picker.focus = true;
            }
            Event::Config(epoch, result) if epoch == self.picker.epoch => {
                self.picker.native_pending = false;
                match result {
                    Ok(()) => self.picker.open = false,
                    Err(error) => self.picker.error = error,
                }
            }
            Event::Forgotten(epoch, target, result) if epoch == self.picker.epoch => {
                self.picker.native_pending = false;
                self.picker.focus = true;
                match result {
                    Ok(()) => {
                        self.picker.book.forget(&target);
                        self.host_rows = None;
                        self.preferences.extend(self.picker.book.patch());
                    }
                    Err(error) => self.picker.error = error,
                }
            }
            _ => {}
        }
    }
    pub(super) fn choose(&mut self, ui: &mut Ui<'_>, target: String, edit: bool) {
        if self.pending.is_some() || self.picker.native_pending {
            return;
        }
        // Keep the same form available for correction if a direct start fails.
        let saved = self.picker.book.login(&target);
        self.password_auth = matches!(saved, Some(Login::Password(_)));
        self.remember = saved.is_some_and(Login::remember);
        self.identity = saved.and_then(Login::identity).unwrap_or("").into();
        self.password.clear();
        self.picker.error.clear();
        self.picker.focus = true;
        if let Some(login) = saved.filter(|login| login.direct() && !edit) {
            self.picker.form = Some(target.clone());
            self.start(ui, target, login.clone(), None);
        } else {
            self.picker.form = Some(target);
        }
    }
    fn begin_connection(&mut self, target: &str) -> Option<u64> {
        if self.pending.is_some() || self.picker.native_pending || self.tabs.len() >= 8 {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        self.tabs.push(Tab {
            id,
            title: target.to_owned(),
            return_to: self.tabs.get(self.selected).map(|tab| tab.id),
            ordinal: self.free_ordinal(target),
            ..Default::default()
        });
        self.selected = self.tabs.len() - 1;
        self.pending = Some(id);
        self.picker.error.clear();
        Some(id)
    }
    fn start(&mut self, ui: &mut Ui<'_>, target: String, login: Login, password: Option<String>) {
        let Some(id) = self.begin_connection(&target) else {
            return;
        };
        let bg = self.background;
        let tx = self.tx.clone();
        let waker = ui.waker();
        std::thread::spawn(move || {
            let result = Session::connect(
                &target,
                login.identity(),
                login.authentication(),
                password,
                login.remember(),
                Size::new(80, 12),
                bg,
            )
            .map_err(|error| error.to_string());
            if let Ok(session) = &result {
                let wake = waker.clone();
                session.on_output(Arc::new(move || wake.wake()));
            }
            let _ = tx.send(Event::Connected(id, result.map(|session| (session, login))));
            waker.wake();
        });
    }
    fn forget(&mut self, ui: &mut Ui<'_>, target: String) {
        // Keep the row available for retry until Windows confirms removal.
        self.picker.native_pending = true;
        self.picker.error.clear();
        let tx = self.tx.clone();
        let epoch = self.picker.epoch;
        let waker = ui.waker();
        std::thread::spawn(move || {
            let result = arco_ssh_terminal::forget_passwords(&target).map_err(|e| e.to_string());
            let _ = tx.send(Event::Forgotten(epoch, target, result));
            waker.wake();
        });
    }
    pub(super) fn show_picker(
        &mut self,
        ui: &mut Ui<'_>,
        trigger: &cpui::Response,
        main_width: f32,
    ) {
        let busy = self.pending.is_some() || self.picker.native_pending;
        let mut back = false;
        let form_back = self.picker.form.is_some() && !busy && ui.input().preedit.is_empty();
        let mut open = self.open && self.picker.open;
        let (window_width, window_height) = ui.window_size();
        let width = (main_width - 24.).clamp(0., 576.);
        let x = window_width - main_width + (main_width - width) / 2.;
        let mut popover = ui
            .popover(trigger)
            .open(&mut open)
            .at(x, 48.)
            .w(width)
            .compact()
            .dialog(assets::t("ssh.title"))
            .dismissible(!busy && !std::mem::take(&mut self.picker.opening));
        if form_back {
            popover = popover.escape_back(&mut back);
        }
        popover.children(|ui| {
            let mut theme = ui.theme();
            theme.control_height_sm = 24.;
            theme.font_size_sm = 12.;
            let palette = assets::current_palette();
            theme.surface = assets::color(&palette["popover"]);
            theme.foreground = assets::color(&palette["popoverForeground"]);
            ui.with_theme(theme, |ui| {
                if let Some(target) = self.picker.form.clone() {
                    self.login_form(ui, target, busy);
                } else {
                    self.host_list(ui, window_height, busy);
                }
            });
        });
        if back {
            self.picker.form = None;
            self.password.clear();
            self.picker.error.clear();
            self.picker.focus = true;
        }
        self.picker.open = open;
        if !open {
            self.password.clear();
            self.host_rows = None;
        }
    }
}

#[path = "ssh_picker/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "ssh_picker/hosts.rs"]
mod hosts;
#[path = "ssh_picker/login.rs"]
mod login;
pub(super) use login::terminal_background;
