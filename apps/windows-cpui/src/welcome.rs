//! The startup view uses the existing catalogue and never opens a provider.
use crate::{Conversation, assets, sidebar::Row, single_line};
use cpui::{Color, Ui};

fn greeting() -> &'static str {
    #[cfg(windows)]
    if let Some(local) = crate::tool_log::local_time(crate::wall_time::now_ms()) {
        return assets::t(match local.wHour {
            5..=10 => "empty.morning",
            11..=12 => "empty.noon",
            13..=17 => "empty.afternoon",
            _ => "empty.evening",
        });
    }
    assets::t("empty.welcome")
}

/// The start of a new conversation: it looks like the message card, and opens one. So the page
/// starts no agent by itself.
fn ask_card(ui: &mut Ui<'_>, ask: &str) -> bool {
    let theme = ui.theme();
    let dark = theme.is_dark();
    let label = assets::t("sidebar.newThread");
    let row = ui.action_row(label, None, |ui, response| {
        let hot = response.hovered() || response.focused();
        let edge = if hot {
            theme.surface.mix(theme.accent, 0.62)
        } else {
            let share = if dark { 0.14 } else { 0.1 };
            theme.surface.mix(theme.foreground, share)
        };
        let shade = Color::hex(0x14182b).alpha(if dark { 0.34 } else { 0.1 });
        ui.column()
            .w_fill()
            .p(1)
            .rounded(24)
            .bg(edge)
            .shadow(26, 9, shade)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(62)
                    .pl(20)
                    .pr(12)
                    .gap(12)
                    .items_center()
                    .rounded(23)
                    .bg(theme.surface)
                    .children(|ui| {
                        ui.text(ask).text_size(15.).muted().w_fill().truncate();
                        ui.row()
                            .w(36)
                            .h(36)
                            .rounded(18)
                            .center()
                            .bg(theme.accent)
                            .children(|ui| {
                                let ink = theme.accent_foreground;
                                let up =
                                    assets::icon_color_at(ui, "composer-send", false, ink, 18.);
                                ui.image(&up).size(18, 18);
                            });
                    });
            });
    });
    row.clicked()
}

/// A smaller thing to start with.
fn pill(ui: &mut Ui<'_>, icon: &str, label: &str, folder: bool) -> bool {
    let theme = ui.theme();
    ui.row()
        .children(|ui| {
            ui.action_row(label, None, |ui, response| {
                let hot = response.hovered() || response.focused();
                let share = if hot { 0.075 } else { 0.035 };
                ui.row()
                    .h(34)
                    .px(14)
                    .gap(8)
                    .items_center()
                    .rounded(17)
                    .border(1, theme.foreground.alpha(0.07))
                    .bg(theme.surface.mix(theme.foreground, share).alpha(0.8))
                    .children(|ui| {
                        if folder {
                            assets::project_folder(ui, 15.);
                        } else {
                            let ink = theme.muted_foreground.mix(theme.foreground, 0.25);
                            let icon = assets::icon_color_at(ui, icon, false, ink, 15.);
                            ui.image(&icon).size(15, 15);
                        }
                        ui.text(label).text_size(13.);
                    });
            })
        })
        .clicked()
}

impl Conversation {
    pub(crate) fn launch_progress(&mut self, ui: &mut Ui<'_>, restoring: bool) {
        // This is a paint deadline only. History and input never wait for it.
        // Keep chrome and the composer stable during a normal one-frame open.
        let since = *self
            .launch_began
            .get_or_insert_with(std::time::Instant::now);
        let remaining = std::time::Duration::from_millis(180).saturating_sub(since.elapsed());
        if !remaining.is_zero() && self.status.is_empty() {
            ui.request_repaint_after(remaining);
            ui.column().fill().center().children(|ui| {
                if !restoring {
                    assets::arco_mark(ui, 40.);
                } else if let Some(preview) = self.opening_preview() {
                    ui.text(preview)
                        .w_fill()
                        .line_clamp(2)
                        .muted()
                        .text_align(cpui::Align::Center);
                }
            });
            return;
        }
        if crate::startup_trace::enabled() {
            static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                crate::startup_trace::process_mark("launch-progress-shown");
            }
        }
        let label = if restoring {
            assets::t("native.restoring")
        } else {
            assets::t("common.loading")
        };
        ui.column().fill().center().px(20).gap(16).children(|ui| {
            assets::arco_mark(ui, 40.);
            ui.row().gap(8).items_center().children(|ui| {
                crate::activity::loading(ui, 14.);
                ui.text(label).text_size(13.).muted();
            });
            if !self.status.is_empty() {
                ui.text(&self.status)
                    .w_fill()
                    .text_align(cpui::Align::Center)
                    .selectable();
                // The saved thread can be known before the preferences needed to open it.
                let needs_prefs = self.product.connected && !self.product.ready;
                if (needs_prefs || !restoring)
                    && !self.awaits(&["prefs"])
                    && ui.button(assets::t("common.retry")).clicked()
                {
                    if needs_prefs {
                        self.status = self.draft_error().unwrap_or_default().to_owned();
                        self.fetch("prefs.get", serde_json::json!({}), "prefs");
                    } else if self.draft_error().is_some() {
                        self.retry_drafts();
                    } else {
                        self.initialize();
                    }
                }
            }
        });
    }

    pub(crate) fn welcome(&mut self, ui: &mut Ui<'_>) {
        let recent = self.recent_threads();
        let width = (ui.available_width() - 48.).clamp(160., 620.);
        let height = self.conversation_height(ui);
        let short = height < 560.;
        let title = if recent.is_empty() {
            assets::t("empty.welcome")
        } else {
            greeting()
        };
        let mut actions = (false, false, false);
        let mut retry_drafts = false;
        let mut chosen = None;
        let theme = ui.theme();
        ui.column().fill().children(|ui| {
            ui.column().fill().center().px(12).children(|ui| {
                let column = ui.column().w(width).gap(if short { 14 } else { 20 });
                column.items_center().children(|ui| {
                    assets::arco_mark(ui, if short { 40. } else { 56. });
                    ui.text(title)
                        .font_semibold()
                        .text_size(if short { 22. } else { 30. })
                        .text_align(cpui::Align::Center);
                    actions.0 = ui
                        .column()
                        .w_fill()
                        .pt(if short { 0 } else { 8 })
                        .children(|ui| ask_card(ui, assets::t("empty.ask")));
                    let row = ui.row().w_fill().gap(8).flex_wrap().justify_center();
                    row.children(|ui| {
                        actions.1 = pill(ui, "", assets::t("sidebar.addProject"), true);
                        actions.2 = pill(ui, "search", assets::t("sidebar.search"), false);
                    });
                    if !self.status.is_empty() {
                        ui.text(&self.status)
                            .w_fill()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .selectable();
                        if self.draft_error() == Some(self.status.as_str()) {
                            retry_drafts = ui.button(assets::t("common.retry")).small().clicked();
                        }
                    }
                    if !recent.is_empty() && height >= 430. {
                        chosen = self.recent_list(ui, &recent, short, assets::t("empty.recent"));
                    }
                });
            });
        });
        let (create, project, search) = actions;
        if create {
            self.new_thread(None);
        } else if project {
            #[cfg(windows)]
            self.choose_project(ui, "sidebar-add-project");
            #[cfg(not(windows))]
            ui.show_file_dialog("sidebar-add-project", cpui::FileDialog::open_folder());
        } else if search {
            ui.open_dialog("search");
        } else if retry_drafts {
            self.retry_drafts();
        } else if let Some(id) = chosen {
            self.open(id);
        }
    }

    fn recent_threads(&self) -> Vec<&arco_proto::ThreadSummary> {
        // Reuse filtered, visible rows. Keep one entry per logical conversation.
        let mut recent = Vec::with_capacity(4);
        for row in self.product.sidebar.rows.iter().take(128) {
            let Row::Thread(t, 0, ..) = row else { continue };
            if t.archived
                || t.internal
                || t.parent.is_some()
                || recent
                    .iter()
                    .any(|old: &&arco_proto::ThreadSummary| old.id == t.id)
            {
                continue;
            }
            let at = recent.partition_point(|old| old.updated_at >= t.updated_at);
            if at < 3 {
                recent.insert(at, t);
                recent.truncate(3);
            }
        }
        recent
    }

    /// The conversations that moved last, on one card.
    fn recent_list(
        &self,
        ui: &mut Ui<'_>,
        recent: &[&arco_proto::ThreadSummary],
        short: bool,
        heading: &str,
    ) -> Option<String> {
        let mut chosen = None;
        let theme = ui.theme();
        let now = (ui.available_width() >= 432.).then(crate::wall_time::now_ms);
        let limit = if short { 2 } else { 3 };
        let line = theme.foreground.alpha(0.07);
        ui.column().w_fill().pt(6).gap(8).children(|ui| {
            ui.row().px(14).children(|ui| {
                ui.text(heading).text_size(12.).font_medium().muted();
            });
            ui.column()
                .w_fill()
                .gap(0)
                .p(5)
                .rounded(18)
                .border(1, line)
                .bg(theme.surface.alpha(0.72))
                .children(|ui| {
                    for thread in recent.iter().take(limit) {
                        if self.recent_thread(ui, thread, now).clicked() {
                            let logical = &self.product.continuity.logical;
                            chosen = Some(logical.active(&thread.id).to_owned());
                        }
                    }
                });
        });
        chosen
    }

    fn recent_thread(
        &self,
        ui: &mut Ui<'_>,
        thread: &arco_proto::ThreadSummary,
        now: Option<i64>,
    ) -> cpui::Response {
        let t = ui.theme();
        let title = single_line(&self.title_owner(thread).title);
        let meta = now
            .map(|now| self.search_meta(thread, now))
            .unwrap_or_default();
        ui.key(&thread.id, |ui| {
            ui.action_row(&title, None, |ui, r| {
                let over = r.hovered() || r.focused();
                ui.row()
                    .h(46)
                    .w_fill()
                    .px(12)
                    .gap(12)
                    .items_center()
                    .rounded(13)
                    .bg(t.foreground.alpha(if over { 0.055 } else { 0. }))
                    .children(|ui| {
                        let mark =
                            assets::icon_color_at(ui, &thread.agent_id, true, t.foreground, 18.);
                        ui.image(&mark).size(18, 18);
                        ui.text(&title).w_fill().text_size(14.).truncate();
                        if !meta.is_empty() {
                            ui.row().max_w(162).children(|ui| {
                                ui.text(&meta).text_size(12.).muted().truncate();
                            });
                        }
                        let arrow = assets::icon_color_at(
                            ui,
                            "chevron-right",
                            false,
                            if over {
                                t.accent
                            } else {
                                t.muted_foreground.alpha(0.65)
                            },
                            13.,
                        );
                        ui.image(&arrow).size(13, 13);
                    });
            })
        })
    }
}

#[cfg(all(test, windows))]
struct Startup(Conversation);

#[cfg(all(test, windows))]
impl cpui::App for Startup {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.0.product.ready {
            self.0.welcome(ui);
        } else {
            self.0.launch_progress(ui, true);
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn startup_progress_skips_fast_opens_but_shows_slow_reads_and_errors() {
    use crate::test_driver::Driver;
    let mut d = Driver::new(Startup(Conversation::default()));
    let visible = |d: &Driver<Startup>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
    };
    let label = assets::t("native.restoring");
    assert!(!visible(&d, label));
    d.app.0.launch_began = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    d.frame();
    assert!(visible(&d, label));
    d.app.0.launch_began = None;
    d.app.0.status = "Fixture failure".into();
    d.frame();
    assert!(visible(&d, "Fixture failure"));
}

#[cfg(all(test, windows))]
#[test]
fn restoring_can_retry_failed_preferences_without_restarting_other_reads() {
    use crate::backend::{Backend, Command};
    use crate::test_driver::Driver;
    let mut app = Conversation::default();
    app.product.connected = true;
    app.fetch("prefs.get", serde_json::json!({}), "prefs");
    app.reject_reply(app.product.next, "busy".into(), "Try again".into());
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    let mut d = Driver::new(Startup(app));
    d.click(cpui::accesskit::Role::Button, assets::t("common.retry"));
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::Rpc(_, "prefs.get", _))
    ));
    assert!(commands.try_recv().is_err());
    assert!(d.app.0.awaits(&["prefs"]));
}

#[cfg(all(test, windows))]
#[test]
fn recent_session_uses_the_root_title_and_opens_the_active_member_when_it_fits() {
    use crate::test_driver::Driver;
    use arco_proto::conversation::Binding;
    use cpui::accesskit::Role;
    let mut app = crate::render_tests::conversation_fixture();
    let active = std::mem::take(&mut app.selected);
    let member = app.product.thread.take().unwrap();
    let mut root = member.clone();
    root.id = "codex:original".into();
    root.title = "Original topic".into();
    app.product.continuity.logical.apply(Binding {
        root: root.id.clone(),
        active: member.id.clone(),
        members: vec![root.id.clone(), member.id.clone()],
        revision: 1,
    });
    app.upsert(vec![root]);
    app.product.sidebar.rows = vec![Row::Thread(Box::new(member), 0, 0, None, false)];
    app.split.room = Some(320.);
    let mut d = Driver::with_size(Startup(app), 640., 680.);
    let recent = assets::t("empty.recent");
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, n)| n.label() == Some(recent) || n.value() == Some(recent))
    );
    d.app.0.split.room = None;
    d.frame();
    d.click(Role::Button, "Original topic");
    assert_eq!(d.app.0.selected, active);
}
