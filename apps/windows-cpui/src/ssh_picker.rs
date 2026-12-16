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
            Event::Forgotten(epoch, Err(error)) if epoch == self.picker.epoch => {
                self.picker.error = error
            }
            _ => {}
        }
    }
    fn form(&mut self, target: String) {
        let login = self
            .picker
            .book
            .login(&target)
            .cloned()
            .unwrap_or(Login::Key(None));
        self.password_auth = matches!(login, Login::Password(_));
        self.remember = login.remember();
        self.identity = login.identity().unwrap_or("").into();
        self.password.clear();
        self.picker.error.clear();
        self.picker.form = Some(target);
        self.picker.focus = true;
    }
    pub(super) fn choose(&mut self, ui: &mut Ui<'_>, target: String, edit: bool) {
        if self.pending.is_some() || self.picker.native_pending {
            return;
        }
        if let Some(login) = self
            .picker
            .book
            .login(&target)
            .filter(|login| login.direct() && !edit)
            .cloned()
        {
            // A failed saved-key start must reopen the same choices for correction.
            self.form(target.clone());
            self.start(ui, target, login, None);
        } else {
            self.form(target);
        }
    }
    fn start(&mut self, ui: &mut Ui<'_>, target: String, login: Login, password: Option<String>) {
        if self.pending.is_some() || self.tabs.len() >= 8 {
            return;
        }
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        let bg = self.background;
        self.tabs.push(Tab {
            id,
            title: target.clone(),
            login: Some(login.clone()),
            ordinal: self.free_ordinal(&target),
            ..Default::default()
        });
        self.selected = self.tabs.len() - 1;
        self.pending = Some(id);
        self.picker.error.clear();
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
            let _ = tx.send(Event::Connected(id, result));
            waker.wake();
        });
    }
    fn forget(&mut self, ui: &mut Ui<'_>, target: String) {
        self.picker.book.forget(&target);
        self.preferences.extend(self.picker.book.patch());
        let tx = self.tx.clone();
        let epoch = self.picker.epoch;
        let waker = ui.waker();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Forgotten(
                epoch,
                arco_ssh_terminal::forget_passwords(&target).map_err(|error| error.to_string()),
            ));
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
