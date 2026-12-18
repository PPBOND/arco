//! The startup view uses the existing catalogue and never opens a provider.
use crate::{Conversation, assets, sidebar::Row, single_line};
use cpui::{Color, Ui};
use std::time::{SystemTime, UNIX_EPOCH};

fn words(lang: &str, returning: bool) -> (&'static str, &'static str, &'static str) {
    let (first, back, recent, restoring) = match lang {
        "zh" => ("欢迎使用 Arco", "欢迎回来", "最近会话", "正在恢复上次会话"),
        "zh-Hant" => (
            "歡迎使用 Arco",
            "歡迎回來",
            "最近的對話",
            "正在還原上次對話",
        ),
        "ja" => (
            "Arco へようこそ",
            "おかえりなさい",
            "最近の会話",
            "前回の会話を復元中",
        ),
        "ko" => (
            "Arco에 오신 것을 환영합니다",
            "다시 오신 것을 환영합니다",
            "최근 대화",
            "이전 대화 복원 중",
        ),
        "de" => (
            "Willkommen bei Arco",
            "Willkommen zurück",
            "Letzte Chats",
            "Letzter Chat wird geladen",
        ),
        "es" => (
            "Bienvenido a Arco",
            "Bienvenido de nuevo",
            "Conversaciones recientes",
            "Restaurando la última conversación",
        ),
        "fr" => (
            "Bienvenue sur Arco",
            "Bon retour",
            "Conversations récentes",
            "Restauration de la dernière conversation",
        ),
        _ => (
            "Welcome to Arco",
            "Welcome back",
            "Recent conversations",
            "Restoring your last conversation",
        ),
    };
    (if returning { back } else { first }, recent, restoring)
}

// One transparent illustration for light and dark palettes, decoded once and
// only if the welcome page is actually needed. Preserve the original app icon.
fn masthead(ui: &mut Ui<'_>, compact: bool) {
    if compact {
        assets::arco_mark(ui, 38.);
        return;
    }
    const ART: &str = r##"<svg viewBox="0 0 360 96" width="360" height="96" xmlns="http://www.w3.org/2000/svg">
    <defs>
    <linearGradient id="line"><stop stop-color="#5CA5FF" stop-opacity="0"/><stop offset=".23" stop-color="#5CA5FF" stop-opacity=".62"/><stop offset=".76" stop-color="#9984FF" stop-opacity=".67"/><stop offset="1" stop-color="#9984FF" stop-opacity="0"/></linearGradient>
    <radialGradient id="halo"><stop stop-color="#8496FF" stop-opacity=".25"/><stop offset="1" stop-color="#8496FF" stop-opacity="0"/></radialGradient>
    </defs>
    <ellipse cx="180" cy="48" rx="135" ry="48" fill="url(#halo)"/>
    <g stroke="url(#line)" fill="none">
    <path d="M2 54C72 94 104 17 177 46S282 86 358 31" opacity=".42"/>
    <path d="M5 60C85 44 92 12 180 47S282 38 355 42" opacity=".45"/>
    <path d="M10 46C62 50 80 83 180 48S297 24 350 61" opacity=".78"/>
    <path d="M22 68C83 94 126 60 180 48S285 12 334 51" opacity=".3"/>
    </g>
    <g fill="#679AF7"><circle cx="94" cy="60" r="2.4"/><circle cx="129" cy="19" r="1.7"/><circle cx="48" cy="41" r="1.4"/>
    <path d="M80 17Q80 24 87 24Q80 24 80 31Q80 24 73 24Q80 24 80 17"/></g>
    <g fill="#9980F5"><circle cx="278" cy="33" r="2.3"/><circle cx="245" cy="72" r="1.7"/><circle cx="309" cy="63" r="1.5"/>
    <path d="M239 10Q239 17 246 17Q239 17 239 24Q239 17 232 17Q239 17 239 10"/></g>
    </svg>"##;
    thread_local! {static WAVE:Option<cpui::Bitmap>=assets::svg_bitmap(ART,720,192);}
    ui.column().w(360).h(96).center().children(|ui| {
        WAVE.with(|wave| {
            if let Some(b) = wave {
                ui.row().absolute().left(0).top(0).children(|ui| {
                    ui.image(b).size(360, 96);
                });
            }
        });
        assets::arco_mark(ui, 54.);
    });
}

fn tile(
    ui: &mut Ui<'_>,
    label: &str,
    icon: &str,
    tint: Color,
    compact: bool,
    search: bool,
) -> bool {
    let t = ui.theme();
    let tint = if t.is_dark() {
        tint.mix(Color::hex(0xffffff), 0.33)
    } else {
        tint
    };
    ui.column().w_fill().children(|ui| {
        ui.action_row(label, None, |ui, r| {
            let over = r.hovered() || r.focused();
            let (surface, border) = tile_colors(t, tint, over);
            if compact {
                ui.row()
                    .w_fill()
                    .h(50)
                    .px(12)
                    .items_center()
                    .gap(12)
                    .rounded(12)
                    .bg(surface)
                    .border(1, border)
                    .children(|ui| {
                        tile_icon(ui, icon, tint, t.is_dark());
                        tile_text(ui, label);
                        if search {
                            ui.kbd(cpui::Shortcut::command('k'));
                        }
                    });
            } else {
                ui.column()
                    .w_fill()
                    .h(98)
                    .px(16)
                    .py(14)
                    .gap(13)
                    .rounded(15)
                    .bg(surface)
                    .border(1, border)
                    .children(|ui| {
                        ui.row().w_fill().items_center().children(|ui| {
                            tile_icon(ui, icon, tint, t.is_dark());
                            ui.spacer();
                            tile_hint(ui, search, over, tint);
                        });
                        tile_text(ui, label);
                    });
            }
        })
        .clicked()
    })
}

fn tile_colors(t: cpui::Theme, tint: Color, over: bool) -> (Color, Color) {
    let surface = t.background.mix(
        tint,
        if over {
            0.085
        } else if t.is_dark() {
            0.043
        } else {
            0.021
        },
    );
    let border = if over {
        tint.alpha(0.54)
    } else {
        t.foreground.alpha(0.12)
    };
    (surface, border)
}

fn tile_hint(ui: &mut Ui<'_>, search: bool, over: bool, tint: Color) {
    if search {
        ui.kbd(cpui::Shortcut::command('k'));
    } else if over {
        let mark = assets::icon_color_at(ui, "arrow-right", false, tint, 15.);
        ui.image(&mark).size(15, 15);
    }
}
fn tile_icon(ui: &mut Ui<'_>, icon: &str, tint: Color, dark: bool) {
    ui.column()
        .size(32, 32)
        .rounded(10)
        .center()
        .bg(tint.alpha(if dark { 0.16 } else { 0.10 }))
        .children(|ui| {
            let image = assets::icon_color_at(ui, icon, false, tint, 18.);
            ui.image(&image).size(18, 18);
        });
}
fn tile_text(ui: &mut Ui<'_>, label: &str) {
    ui.text(label)
        .w_fill()
        .font_medium()
        .text_size(14.)
        .truncate();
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
            words(assets::language(&self.product.prefs), true).2
        } else {
            assets::t("common.loading")
        };
        ui.column().fill().center().px(20).gap(16).children(|ui| {
            assets::arco_mark(ui, 40.);
            ui.row().gap(8).items_center().children(|ui| {
                ui.spinner().size(14);
                ui.text(label).text_size(13.).muted();
            });
            if !self.status.is_empty() {
                ui.text(&self.status)
                    .w_fill()
                    .text_align(cpui::Align::Center)
                    .selectable();
                if !restoring && ui.button(assets::t("common.retry")).clicked() {
                    if self.draft_error().is_some() {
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
        let lang = assets::language(&self.product.prefs);
        let (title, heading, _) = words(lang, !recent.is_empty());
        let width = (ui.available_width() - 48.).clamp(160., 540.);
        let compact = width < 432.;
        let height = ui.window_size().1;
        let short = height < 560.;
        let mut actions = (false, false, false);
        let mut chosen = None;
        ui.column().fill().center().px(12).children(|ui| {
            ui.column()
                .w(width)
                .gap(if short { 14 } else { 24 })
                .children(|ui| {
                    ui.column().w_fill().gap(2).items_center().children(|ui| {
                        masthead(ui, short || width < 360.);
                        ui.text(title)
                            .font_semibold()
                            .text_size(if short { 21. } else { 26. });
                    });
                    actions = Self::welcome_tiles(ui, compact);
                    if !self.status.is_empty() {
                        ui.text(&self.status)
                            .w_fill()
                            .text_sm()
                            .muted()
                            .selectable();
                    }
                    if !recent.is_empty() && height >= 430. {
                        chosen = self.recent_list(ui, &recent, short, compact, heading);
                    }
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

    fn welcome_tiles(ui: &mut Ui<'_>, compact: bool) -> (bool, bool, bool) {
        let mut create = false;
        let mut project = false;
        let mut search = false;
        let actions = |ui: &mut Ui<'_>| {
            create = tile(
                ui,
                assets::t("sidebar.newThread"),
                "square-pen",
                Color::hex(0x3266dc),
                compact,
                false,
            );
            project = tile(
                ui,
                assets::t("sidebar.addProject"),
                "folder-plus",
                Color::hex(0x0c9181),
                compact,
                false,
            );
            search = tile(
                ui,
                assets::t("sidebar.search"),
                "search",
                Color::hex(0x8054d4),
                compact,
                true,
            );
        };
        if compact {
            ui.column().w_fill().gap(8).children(actions);
        } else {
            ui.row().w_fill().gap(12).children(actions);
        }
        (create, project, search)
    }

    fn recent_list(
        &self,
        ui: &mut Ui<'_>,
        recent: &[&arco_proto::ThreadSummary],
        short: bool,
        compact: bool,
        heading: &str,
    ) -> Option<String> {
        let mut chosen = None;
        let t = ui.theme();
        let now = (!compact).then(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
        });
        let limit = if short { 2 } else { 3 };
        ui.column().w_fill().gap(2).children(|ui| {
            ui.row()
                .w_fill()
                .px(9)
                .h(28)
                .gap(7)
                .items_center()
                .children(|ui| {
                    let clock =
                        assets::icon_color_at(ui, "history", false, t.muted_foreground, 14.);
                    ui.image(&clock).size(14, 14);
                    ui.text(heading).text_size(12.).font_medium().muted();
                });
            for thread in recent.iter().take(limit) {
                let r = self.recent_thread(ui, thread, now);
                if r.clicked() {
                    chosen = Some(
                        self.product
                            .continuity
                            .logical
                            .active(&thread.id)
                            .to_owned(),
                    );
                }
            }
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
        let title = single_line(&thread.title);
        let meta = now
            .map(|now| self.search_meta(thread, now))
            .unwrap_or_default();
        ui.key(&thread.id, |ui| {
            ui.action_row(&title, None, |ui, r| {
                let over = r.hovered() || r.focused();
                ui.row()
                    .h(48)
                    .w_fill()
                    .px(10)
                    .gap(11)
                    .items_center()
                    .rounded(11)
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
#[test]
fn startup_progress_skips_fast_opens_but_shows_slow_reads_and_errors() {
    use crate::test_driver::Driver;
    struct Fixture(Conversation);
    impl cpui::App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.launch_progress(ui, true);
        }
    }
    let mut d = Driver::new(Fixture(Conversation::default()));
    let visible = |d: &Driver<Fixture>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
    };
    let label = words(assets::language(&d.app.0.product.prefs), true).2;
    assert!(!visible(&d, label));
    d.app.0.launch_began = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    d.frame();
    assert!(visible(&d, label));
    d.app.0.launch_began = None;
    d.app.0.status = "Fixture failure".into();
    d.frame();
    assert!(visible(&d, "Fixture failure"));
}
