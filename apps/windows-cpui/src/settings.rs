use crate::{Conversation, assets};
use cpui::Ui;
use serde_json::{Value, json};
#[path = "settings_agents.rs"]
pub(crate) mod agents;
#[cfg(test)]
#[path = "settings_gallery_tests.rs"]
mod gallery_tests;
#[path = "theme_gallery.rs"]
mod theme_gallery;

fn remote_url(status: &Value) -> Option<&str> {
    status["externalUrl"]
        .as_str()
        .or_else(|| status["tailscale"]["serveUrl"].as_str())
        .or_else(|| status["lanUrl"].as_str())
}

/// Width of every select and number field in a settings row, so that their edges line up.
pub(crate) const CONTROL_WIDTH: f32 = 160.;

/// A card of setting rows. Each card keeps 16 px below it, so stacked cards and the titles
/// between them share one rhythm without the page adding its own gaps.
fn group(ui: &mut Ui<'_>, content: impl FnOnce(&mut Ui<'_>)) {
    let theme = ui.theme();
    ui.column()
        .w_fill()
        .gap(0)
        .p(1)
        .mb(16)
        .rounded(12)
        .clip_children()
        .border(1, theme.border.alpha(0.6))
        .bg(theme.surface.alpha(0.4))
        .shadow(1, 1, theme.shadow.alpha(0.05))
        .children(content);
}

/// An outlined button in the danger color, the original's `destructive-outline`, for actions
/// that remove something but sit among ordinary controls.
fn danger_outline(ui: &mut Ui<'_>, text: &str) -> bool {
    let mut theme = ui.theme();
    let danger = assets::color(&assets::current_palette()["errorForeground"]);
    theme.foreground = danger;
    theme.border_strong = danger.alpha(0.32);
    ui.with_theme(theme, |ui| ui.button(text).outline().small().clicked())
}

/// A read-only value at the end of a row, as the original's muted monospace span.
fn value_text(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).mono().text_size(12.).muted().selectable();
}

/// Width of a small form or confirmation dialog, the original's `max-w-md`.
pub(crate) const DIALOG_WIDTH: f32 = 448.;

/// The buttons along the bottom of a dialog, at its end: dismissing first, the action last.
pub(crate) fn dialog_footer<R>(ui: &mut Ui<'_>, buttons: impl FnOnce(&mut Ui<'_>) -> R) -> R {
    ui.row()
        .w_fill()
        .gap(8)
        .flex_wrap()
        .justify_end()
        .items_center()
        .children(buttons)
}

/// The line between rows of a card: lighter than the card's own border, as in the original.
pub(crate) fn divider(ui: &mut Ui<'_>) {
    let color = ui.theme().border.alpha(0.5);
    ui.column().w_fill().h(1).bg(color).children(|_| {});
}

/// The heading of a settings page, with an optional action at its end.
fn section_title(ui: &mut Ui<'_>, title: &str, action: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .min_h(28)
        .pb(12)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.text(title)
                .font_semibold()
                .text_size(16.)
                .line_height(24)
                .w_fill();
            let theme = control_theme(ui);
            ui.with_theme(theme, action);
        });
}

/// The muted heading above a card. `first` drops the space that separates it from a card above.
fn sub_title(ui: &mut Ui<'_>, title: &str, first: bool) {
    ui.column()
        .w_fill()
        .pt(if first { 0. } else { 8. })
        .pb(8)
        .children(|ui| {
            let muted = ui.theme().muted_foreground;
            ui.text(title)
                .text_size(14.)
                .line_height(20)
                .font_medium()
                .text_color(muted)
                .w_fill();
        });
}

/// A number field with its − and + buttons, as wide and as tall as a select.
fn number_control<N: cpui::Num>(
    ui: &mut Ui<'_>,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: Option<(N, usize)>,
    label: &str,
) -> bool {
    let mut changed = false;
    ui.column().w(CONTROL_WIDTH).children(|ui| {
        let mut theme = ui.theme();
        // Half of this is the gap between the field and each button.
        theme.spacing = 8.;
        ui.with_theme(theme, |ui| {
            let input = ui.number_input(value, range).small().w_fill();
            let input = match step {
                Some((step, decimals)) => input.step(step).decimals(decimals),
                None => input,
            };
            changed = input.aria_label(label).changed();
        });
    });
    changed
}

pub(crate) fn segmented_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut theme = ui.theme();
    let input = theme.border_strong;
    theme.font_size = 12.;
    theme.muted = input.mix(theme.background, 0.6);
    theme.surface = if theme.is_dark() {
        input.mix(theme.background, 0.28)
    } else {
        theme.background
    };
    theme
}

fn control_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut theme = ui.theme();
    let narrow = ui.window_size().0 < 640.;
    theme.font_size = if narrow { 16. } else { 14. };
    theme.font_size_sm = theme.font_size;
    theme.control_height_sm = if narrow { 32. } else { 28. };
    theme
}

fn toggle(ui: &mut Ui<'_>, value: &mut bool, label: impl std::fmt::Display) -> bool {
    let (width, height) = if ui.window_size().0 < 640. {
        (38., 22.)
    } else {
        (30., 18.)
    };
    ui.switch(value, "")
        .size(width, height)
        .aria_label(label)
        .changed()
}

fn row(
    ui: &mut Ui<'_>,
    prefs: &Value,
    label: &str,
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    labelled_row(ui, prefs, label, hint, false, control);
}

/// A row whose switch stays beside its text at any width: a 30 px switch never needs a line.
fn switch_row(
    ui: &mut Ui<'_>,
    prefs: &Value,
    label: &str,
    hint: Option<&str>,
    value: &mut bool,
) -> bool {
    let mut changed = false;
    labelled_row(ui, prefs, label, hint, true, |ui| {
        changed = toggle(ui, value, assets::text(prefs, label));
    });
    changed
}

fn labelled_row(
    ui: &mut Ui<'_>,
    prefs: &Value,
    label: &str,
    hint: Option<&str>,
    inline: bool,
    control: impl FnOnce(&mut Ui<'_>),
) {
    let hint = hint
        .map(|key| (key, assets::text(prefs, key)))
        .filter(|(key, text)| text != key)
        .map(|(_, text)| text);
    let label = assets::text(prefs, label);
    row_layout(
        ui,
        inline,
        |ui| {
            ui.text(label).font_medium().line_height(20).w_fill();
        },
        hint.as_deref(),
        control,
    );
}

fn unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
/// The pairing code still worth showing: unexpired and the one the core holds now, which it
/// drops once a device uses it or the remote address changes.
fn live_pairing(pairing: &Value, remote: &Value, now: i64) -> Value {
    let expires = pairing["expiresAt"].as_i64();
    let live =
        expires.is_some_and(|at| at > now && remote["pairingExpiresAt"].as_i64() == Some(at));
    if live { pairing.clone() } else { Value::Null }
}
/// A setting row: what it is on the left, with an optional muted line under it, and its control
/// on the right, centred on the row. Below 512 px the control moves under the text, to the end.
fn row_with(
    ui: &mut Ui<'_>,
    label: impl FnOnce(&mut Ui<'_>),
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    row_layout(ui, false, label, hint, control);
}

/// [`row_with`], where an `inline` control keeps its place beside the text at any width.
fn row_layout(
    ui: &mut Ui<'_>,
    inline: bool,
    label: impl FnOnce(&mut Ui<'_>),
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    let narrow = !inline && ui.available_width() < 512.;
    let body = if narrow {
        ui.column()
    } else {
        ui.row().items_center()
    };
    body.w_fill()
        .px(16)
        .py(12)
        .gap(if narrow { 12. } else { 32. })
        .children(|ui| {
            ui.column().w_fill().gap(2).children(|ui| {
                label(ui);
                if let Some(hint) = hint {
                    ui.text(hint)
                        .text_size(12.)
                        .line_height(16)
                        .muted()
                        .w_fill();
                }
            });
            let theme = control_theme(ui);
            if narrow {
                ui.row()
                    .w_fill()
                    .justify_end()
                    .children(|ui| ui.with_theme(theme, control));
            } else {
                ui.with_theme(theme, control);
            }
        });
}

/// A labelled text field across a card, as the original's `Field`: label, input, hint.
fn field(
    ui: &mut Ui<'_>,
    label: Option<&str>,
    hint: Option<&str>,
    input: impl FnOnce(&mut Ui<'_>),
) {
    ui.column().w_fill().px(16).py(12).gap(6).children(|ui| {
        if let Some(label) = label {
            ui.text(label).font_medium().line_height(20).w_fill();
        }
        let theme = control_theme(ui);
        ui.with_theme(theme, input);
        if let Some(hint) = hint {
            ui.text(hint)
                .text_size(12.)
                .line_height(16)
                .muted()
                .w_fill();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_fields_reject_credentials_and_bound_terms() {
        assert_eq!(voice_optional("  ", true).unwrap(), Value::Null);
        assert_eq!(
            voice_optional(" https://localhost/v1/audio/transcriptions ", true).unwrap(),
            json!("https://localhost/v1/audio/transcriptions")
        );
        for url in [
            "file:///tmp/a",
            "https://name:secret@host/v1",
            "https://name@host/v1",
            "relative",
        ] {
            assert!(voice_optional(url, true).is_err());
        }
        assert_eq!(
            voice_terms(" a \n\n spoken = written ").unwrap(),
            vec!["a", "spoken = written"]
        );
        assert!(voice_terms(&vec!["term"; 501].join("\n")).is_err());
    }
    #[test]
    fn remote_urls_cover_tailscale_proxy_and_lan() {
        assert_eq!(
            remote_url(&json!({"tailscale":{"serveUrl":"https://tail"}})),
            Some("https://tail")
        );
        assert_eq!(
            remote_url(
                &json!({"externalUrl":"https://proxy","tailscale":{"serveUrl":"https://tail"},"lanUrl":"http://lan"})
            ),
            Some("https://proxy")
        );
        assert_eq!(
            remote_url(&json!({"lanUrl":"http://lan"})),
            Some("http://lan")
        );
        assert_eq!(remote_url(&json!({})), None);
    }
    #[test]
    fn pairing_codes_hide_once_expired_used_or_replaced() {
        let pairing = json!({"code":"1234","url":"https://tail/#pair=1234","expiresAt":2000});
        let remote = json!({"pairingExpiresAt":2000});
        assert_eq!(live_pairing(&pairing, &remote, 1000), pairing);
        assert!(live_pairing(&pairing, &remote, 2000).is_null());
        assert!(live_pairing(&pairing, &json!({}), 1000).is_null());
        assert!(live_pairing(&pairing, &json!({"pairingExpiresAt":3000}), 1000).is_null());
        assert!(live_pairing(&Value::Null, &remote, 1000).is_null());
    }
    #[cfg(windows)]
    #[test]
    fn a_failure_reported_again_shows_its_toast_again() {
        use cpui::App;
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.status_toast(ui);
            }
        }
        let mut d = crate::test_driver::Driver::new(Page(Conversation::default()));
        d.app.0.report("Bad argument".into());
        d.frame();
        assert_eq!(d.app.0.toasted_status, ("Bad argument".to_owned(), 1));
        d.app.0.status = "Bad argument".into();
        d.frame();
        assert_eq!(d.app.0.toasted_status.1, 1);
        d.app.0.report("Bad argument".into());
        d.frame();
        assert_eq!(d.app.0.toasted_status, ("Bad argument".to_owned(), 2));
    }
    #[cfg(windows)]
    #[test]
    fn keyboard_activation_switches_the_settings_page() {
        use cpui::accesskit::{Action, ActionRequest, Role, TreeId};
        use cpui::{App, Key};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.product.settings_page = Some("general".into());
        let about = assets::text(&app.product.prefs, "settings.about");
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        let link = d.id(Role::Link, &about);
        assert!(d.ctx.accessibility_action(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: link,
            data: None
        }));
        d.frame();
        d.key(Key::Enter);
        assert_eq!(d.app.0.product.settings_page.as_deref(), Some("about"));
        d.ctx.input.shortcuts.push(cpui::Shortcut::new(Key::Escape));
        d.key(Key::Escape);
        assert_eq!(d.app.0.product.settings_page, None);
        d.app.0.product.settings_page = Some("general".into());
        d.frame();
        let back = assets::text(&d.app.0.product.prefs, "git.back");
        d.click(Role::Button, &back);
        assert_eq!(d.app.0.product.settings_page, None);
    }
    #[cfg(windows)]
    #[test]
    fn ssh_background_controls_reset_the_saved_override_without_dropping_other_preferences() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, false);
                self.0.ssh_background_setting(ui);
            }
        }
        let mut app = Conversation::default();
        app.product.ready = true;
        app.product.prefs =
            json!({"language":"en","sshBackground":"#123456","sshRecent":["saved"]});
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 600., 200.);
        driver.frame();
        assert!(
            !driver
                .nodes()
                .iter()
                .any(|(_, node)| node.role() == Role::TextInput)
        );
        driver.click(Role::Button, assets::t("ssh.followTheme"));
        assert_eq!(driver.app.0.product.prefs["sshBackground"], Value::Null);
        assert_eq!(driver.app.0.product.prefs["sshRecent"], json!(["saved"]));
        driver.frame();
        assert!(
            driver
                .node(Role::Button, assets::t("ssh.followTheme"))
                .is_disabled()
        );
    }
}
impl Conversation {
    pub(crate) fn settings_ui(&mut self, ui: &mut Ui<'_>) {
        let current = self
            .product
            .settings_page
            .clone()
            .unwrap_or_else(|| "general".into());
        let prefs = self.product.prefs.clone();
        let gutter = if ui.window_size().0 < 640. { 12. } else { 20. };
        ui.row()
            .w_fill()
            .h(48)
            .pl(gutter - 6.)
            .pr(crate::chrome::CAPTION_WIDTH)
            .gap(4)
            .items_center()
            .drag_window()
            .children(|ui| {
                if assets::button(ui, "arrow-left", assets::text(&prefs, "git.back")) {
                    self.product.settings_page = None;
                }
                ui.text(assets::text(&prefs, "settings.title"))
                    .font_medium()
                    .w_fill();
            });
        self.status_toast(ui);
        let horizontal = ui.window_size().0 < 768.;
        let body = if horizontal { ui.column() } else { ui.row() };
        body.fill().gap(0).children(|ui| {
            let nav = if horizontal {
                ui.scroll()
                    .flex_row()
                    .w_fill()
                    .h(40)
                    .px(gutter)
                    .gap(4)
                    .scrollbar(cpui::Scrollbar::Never)
            } else {
                ui.column().w(208).h_fill().px(12).gap(4)
            };
            nav.children(|ui| {
                let mut theme = ui.theme();
                theme.row_height = 32.;
                theme.spacing = 10.;
                theme.muted = assets::color(&assets::current_palette()["accent"]);
                ui.with_theme(theme, |ui| {
                    for (page, icon) in [
                        ("general", "settings"),
                        ("threads", "message-square"),
                        ("appearance", "palette"),
                        ("notifications", "bell"),
                        ("agents", "bot"),
                        ("voice", "mic"),
                        ("remote", "broadcast"),
                        ("about", "info"),
                    ] {
                        let label = assets::text(&prefs, &format!("settings.{page}"));
                        let mut selected = current.as_str();
                        let icon = assets::icon(ui, icon, false);
                        ui.column()
                            .w(if horizontal {
                                cpui::Sizing::Fit
                            } else {
                                cpui::Sizing::FILL
                            })
                            .children(|ui| {
                                let response = ui
                                    .sidebar_item(&mut selected, page, label)
                                    .icon(&icon)
                                    .response();
                                if response.clicked() || response.changed() {
                                    self.product.settings_page = Some(page.into());
                                    match page {
                                        "remote" => {
                                            self.fetch("remote.status", json!({}), "remote")
                                        }
                                        "voice" => self.fetch("voice.status", json!({}), "voice"),
                                        "general" => self.product.autostart = None,
                                        _ => {}
                                    }
                                }
                            });
                    }
                });
            });
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(672)
                    .self_center()
                    .px(gutter)
                    .pb(64)
                    .gap(0)
                    .children(|ui| {
                        let title = assets::text(&prefs, &format!("settings.{current}"));
                        let mut test = false;
                        let mut refresh = false;
                        let read_only = self
                            .product
                            .app_info
                            .as_ref()
                            .is_some_and(|info| info.remote_client);
                        section_title(ui, &title, |ui| match current.as_str() {
                            "notifications" => {
                                let icon = assets::icon_color_at(
                                    ui,
                                    "bell",
                                    false,
                                    ui.theme().foreground,
                                    14.,
                                );
                                test = ui
                                    .button(assets::text(&prefs, "settings.notificationsTest"))
                                    .icon(&icon)
                                    .icon_size(14.)
                                    .outline()
                                    .small()
                                    .clicked();
                            }
                            "agents" => {
                                let icon = assets::icon_color_at(
                                    ui,
                                    "refresh-cw",
                                    false,
                                    ui.theme().foreground,
                                    14.,
                                );
                                refresh = ui
                                    .button(assets::text(&prefs, "settings.refreshAgents"))
                                    .icon(&icon)
                                    .icon_size(14.)
                                    .outline()
                                    .small()
                                    .disabled(read_only)
                                    .clicked();
                            }
                            _ => {}
                        });
                        if test {
                            self.test_alert(ui);
                        }
                        if refresh {
                            self.product.codex_profiles = Default::default();
                            self.fetch("agents.refresh", json!({}), "agents");
                        }
                        match current.as_str() {
                            "general" => self.general_settings(ui),
                            "threads" => self.thread_settings(ui),
                            "appearance" => self.appearance_settings(ui),
                            "notifications" => self.notification_settings(ui),
                            "agents" => self.agent_settings(ui),
                            "voice" => self.voice_settings(ui),
                            "remote" => self.remote_settings(ui),
                            "about" => self.about_settings(ui),
                            _ => {}
                        }
                    });
            });
        });
    }
    fn bool_pref(&mut self, ui: &mut Ui<'_>, key: &str, label: &str, default: bool) {
        let mut value = self.product.prefs[key].as_bool().unwrap_or(default);
        let prefs = self.product.prefs.clone();
        if switch_row(ui, &prefs, label, Some(&format!("{label}Hint")), &mut value) {
            self.pref(key, json!(value));
        }
    }
    fn select_pref(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        default: &str,
        choices: &[(&str, &str)],
    ) {
        let mut value = self.product.prefs[key]
            .as_str()
            .filter(|value| choices.iter().any(|(id, _)| id == value))
            .unwrap_or(default)
            .to_owned();
        let prefs = self.product.prefs.clone();
        let choices: Vec<_> = choices
            .iter()
            .map(|(id, name)| {
                (
                    id.to_string(),
                    if assets::product()["locales"]["en"].get(*name).is_some() {
                        assets::text(&prefs, name)
                    } else {
                        name.to_string()
                    },
                )
            })
            .collect();
        row(ui, &prefs, label, Some(&format!("{label}Hint")), |ui| {
            if ui
                .select(&mut value, &choices)
                .small()
                .w(CONTROL_WIDTH)
                .aria_label(assets::text(&prefs, label))
                .changed()
            {
                self.pref(key, json!(value));
            }
        });
    }
    fn segmented_pref(
        &mut self,
        ui: &mut Ui<'_>,
        key: &str,
        label: &str,
        default: &str,
        choices: &[(&str, &str)],
    ) {
        let prefs = self.product.prefs.clone();
        let mut value = prefs[key]
            .as_str()
            .filter(|value| choices.iter().any(|(id, _)| id == value))
            .unwrap_or(default)
            .to_owned();
        row(ui, &prefs, label, Some(&format!("{label}Hint")), |ui| {
            if ui.with_theme(segmented_theme(ui), |ui| {
                ui.segmented(&mut value)
                    .aria_label(assets::text(&prefs, label))
                    .children(|group| {
                        for (id, name) in choices {
                            group.item((*id).to_owned(), assets::text(&prefs, name));
                        }
                    })
            }) {
                self.pref(key, json!(value));
            }
        });
    }
    fn font_size_control(&mut self, ui: &mut Ui<'_>) {
        let prefs = self.product.prefs.clone();
        let mut size = assets::chat_size(&prefs) as f64;
        let mut scale = if (size - 13.).abs() < 0.05 {
            "compact"
        } else if (size - 14.).abs() < 0.05 {
            "default"
        } else if (size - 15.5).abs() < 0.05 {
            "large"
        } else if (size - 17.).abs() < 0.05 {
            "xlarge"
        } else {
            ""
        };
        row(ui, &prefs, "settings.fontScale", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui.with_theme(segmented_theme(ui), |ui| {
                        ui.segmented(&mut scale)
                            .aria_label(assets::text(&prefs, "settings.fontScale"))
                            .children(|group| {
                                for id in ["compact", "default", "large", "xlarge"] {
                                    group.item(
                                        id,
                                        assets::text(&prefs, &format!("settings.fontScale.{id}")),
                                    );
                                }
                            })
                    }) {
                        self.pref("fontScale", json!(scale));
                        size = assets::chat_size(&self.product.prefs) as f64;
                    }
                    let mut theme = ui.theme();
                    theme.spacing = 8.;
                    if ui.with_theme(theme, |ui| {
                        ui.number_input(&mut size, 11.0..=24.0)
                            .step(0.5)
                            .decimals(1)
                            .small()
                            .w(52)
                            .aria_label(assets::text(&prefs, "settings.fontScale"))
                            .changed()
                    }) {
                        self.pref("chatFontSize", json!(size));
                    }
                    ui.text("px").text_size(12.).muted();
                });
        });
    }
    fn ui_zoom_control(&mut self, ui: &mut Ui<'_>) {
        let mut value = self.product.prefs["uiZoom"].as_f64().unwrap_or(1.);
        let prefs = self.product.prefs.clone();
        let label = assets::text(&prefs, "native.uiZoom");
        row(ui, &prefs, "native.uiZoom", None, |ui| {
            if number_control(ui, &mut value, 0.8..=1.5, Some((0.05, 2)), &label) {
                self.pref("uiZoom", json!(value));
            }
        });
    }
    /// Preset spans as in the original, and a day count once "Custom" is chosen.
    fn activity_window(&mut self, ui: &mut Ui<'_>) {
        const PRESETS: [u64; 4] = [7, 14, 30, 0];
        let prefs = self.product.prefs.clone();
        let mut days = crate::sidebar::model::activity_days(&prefs) as u64;
        let custom =
            self.product.fields.contains_key("activity:custom") || !PRESETS.contains(&days);
        let mut choice = if custom {
            "custom".to_owned()
        } else {
            days.to_string()
        };
        let label = assets::text(&prefs, "settings.activityWindow");
        row(
            ui,
            &prefs,
            "settings.activityWindow",
            Some("settings.activityWindowHint"),
            |ui| {
                ui.row()
                    .gap(8)
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .children(|ui| {
                        if custom {
                            let mut theme = ui.theme();
                            theme.spacing = 8.;
                            let days_label = assets::text(&prefs, "settings.activityCustomDays");
                            if ui.with_theme(theme, |ui| {
                                ui.number_input(&mut days, 1..=3650)
                                    .small()
                                    .w(44)
                                    .aria_label(days_label)
                                    .changed()
                            }) {
                                self.pref("sidebarActivityDays", json!(days));
                            }
                            ui.text(assets::text(&prefs, "settings.activityDaysUnit"))
                                .text_size(12.)
                                .muted();
                        }
                        if ui.with_theme(segmented_theme(ui), |ui| {
                            ui.segmented(&mut choice)
                                .aria_label(&label)
                                .children(|group| {
                                    for days in PRESETS {
                                        let name = if days == 0 {
                                            assets::text(&prefs, "settings.activityAll")
                                        } else {
                                            assets::text(&prefs, "settings.activityDays")
                                                .replace("{n}", &days.to_string())
                                        };
                                        group.item(days.to_string(), name);
                                    }
                                    group.item(
                                        "custom".to_owned(),
                                        assets::text(&prefs, "settings.activityCustom"),
                                    );
                                })
                        }) {
                            if choice == "custom" {
                                self.product
                                    .fields
                                    .insert("activity:custom".into(), String::new());
                            } else if let Ok(days) = choice.parse::<u64>() {
                                self.product.fields.remove("activity:custom");
                                self.pref("sidebarActivityDays", json!(days));
                            }
                        }
                    });
            },
        );
    }
    fn bool_setting(&mut self, ui: &mut Ui<'_>, key: &str, label: &str) {
        let mut value = self.product.settings[key].as_bool().unwrap_or(false);
        let prefs = self.product.prefs.clone();
        if switch_row(ui, &prefs, label, Some(&format!("{label}Hint")), &mut value) {
            self.setting(key, json!(value));
        }
    }
    fn general_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.select_pref(
                ui,
                "language",
                "settings.language",
                "system",
                &[
                    ("system", "settings.languageSystem"),
                    ("zh", "简体中文"),
                    ("zh-Hant", "繁體中文"),
                    ("en", "English"),
                    ("ja", "日本語"),
                    ("ko", "한국어"),
                    ("es", "Español"),
                    ("de", "Deutsch"),
                    ("fr", "Français"),
                ],
            );
        });
        group(ui, |ui| {
            let prefs = self.product.prefs.clone();
            let mut editor = self.product.settings["externalEditor"]
                .as_str()
                .unwrap_or("auto")
                .to_string();
            row(
                ui,
                &prefs,
                "settings.externalEditor",
                Some("settings.externalEditorHint"),
                |ui| {
                    if ui
                        .select(
                            &mut editor,
                            &[
                                ("auto".into(), assets::text(&prefs, "settings.editor.auto")),
                                ("code".into(), assets::text(&prefs, "settings.editor.code")),
                                (
                                    "cursor".into(),
                                    assets::text(&prefs, "settings.editor.cursor"),
                                ),
                                ("zed".into(), assets::text(&prefs, "settings.editor.zed")),
                                (
                                    "system".into(),
                                    assets::text(&prefs, "settings.editor.system"),
                                ),
                            ],
                        )
                        .small()
                        .w(CONTROL_WIDTH)
                        .aria_label(assets::text(&prefs, "settings.externalEditor"))
                        .changed()
                    {
                        self.setting("externalEditor", json!(editor));
                    }
                },
            );
            divider(ui);
            let mut minutes = self.product.settings["idleReleaseMinutes"]
                .as_u64()
                .unwrap_or(30) as u32;
            row(
                ui,
                &prefs,
                "settings.idleRelease",
                Some("settings.idleReleaseHint"),
                |ui| {
                    let label = assets::text(&prefs, "settings.idleRelease");
                    if number_control(ui, &mut minutes, 0..=1440, None, &label) {
                        self.setting("idleReleaseMinutes", json!(minutes));
                    }
                },
            );
        });
        sub_title(ui, &assets::t("settings.background"), false);
        group(ui, |ui| {
            #[cfg(windows)]
            {
                let mut enabled = match self.product.autostart {
                    Some(enabled) => enabled,
                    None => {
                        let enabled = crate::autostart::is_enabled().unwrap_or(false);
                        self.product.autostart = Some(enabled);
                        enabled
                    }
                };
                let prefs = self.product.prefs.clone();
                let hint = Some("settings.launchAtLoginHint");
                if switch_row(ui, &prefs, "settings.launchAtLogin", hint, &mut enabled) {
                    match crate::autostart::set_enabled(enabled) {
                        Ok(now) => self.product.autostart = Some(now),
                        Err(error) => self.report(error),
                    }
                }
                divider(ui);
            }
            self.bool_setting(ui, "closeToTray", "settings.keepRunning");
        });
    }
    fn thread_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "runningSendMode",
                "settings.runningSend",
                "queue",
                &[("queue", "composer.queue"), ("steer", "composer.steer")],
            );
        });
        sub_title(ui, &assets::t("settings.usageLimits"), false);
        group(ui, |ui| {
            let prefs = self.product.prefs.clone();
            let mut mode = if prefs["composerShowLimits"] == false {
                "off"
            } else if prefs["usageDisplay"] == "used" {
                "used"
            } else {
                "remaining"
            };
            row(
                ui,
                &prefs,
                "settings.composerShowLimits",
                Some("settings.composerShowLimitsHint"),
                |ui| {
                    if ui.with_theme(segmented_theme(ui), |ui| {
                        ui.segmented(&mut mode)
                            .aria_label(assets::text(&prefs, "settings.composerShowLimits"))
                            .children(|group| {
                                for id in ["off", "remaining", "used"] {
                                    group.item(
                                        id,
                                        assets::text(
                                            &prefs,
                                            &format!("settings.usageDisplay.{id}"),
                                        ),
                                    );
                                }
                            })
                    }) {
                        self.pref("composerShowLimits", json!(mode != "off"));
                        if mode != "off" {
                            self.pref("usageDisplay", json!(mode));
                        }
                    }
                },
            );
            divider(ui);
            self.bool_pref(
                ui,
                "composerShowContext",
                "settings.composerShowContext",
                true,
            );
        });
        sub_title(ui, &assets::t("settings.sidebarHistory"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "sidebarOrder",
                "settings.sidebarOrder",
                "projects",
                &[
                    ("projects", "settings.sidebarOrder.projects"),
                    ("quickChats", "settings.sidebarOrder.quickChats"),
                ],
            );
            divider(ui);
            self.activity_window(ui);
            divider(ui);
            self.bool_pref(
                ui,
                "hideDisabledAgentHistory",
                "settings.hideDisabledHistory",
                true,
            );
        });
        sub_title(ui, &assets::t("settings.permissions"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "bypassMemoryScope",
                "settings.bypassMemory",
                "project",
                &[
                    ("project", "settings.bypassMemory.project"),
                    ("global", "settings.bypassMemory.global"),
                ],
            );
        });
    }
    fn appearance_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.appearance_mode(ui);
            #[cfg(windows)]
            {
                divider(ui);
                self.ssh_background_setting(ui);
            }
        });
        self.theme_gallery(ui);
        group(ui, |ui| {
            self.bool_pref(ui, "paperGrain", "settings.paperGrain", false);
        });
        sub_title(ui, &assets::t("settings.readingLayout"), false);
        group(ui, |ui| {
            self.segmented_pref(
                ui,
                "fontStyle",
                "settings.fontStyle",
                "sans",
                &[
                    ("sans", "settings.font.sans"),
                    ("serif", "settings.font.serif"),
                    ("mono", "settings.font.mono"),
                ],
            );
            divider(ui);
            self.font_size_control(ui);
            divider(ui);
            self.segmented_pref(
                ui,
                "chatWidth",
                "settings.chatWidth",
                "standard",
                &[
                    ("standard", "settings.chatWidth.standard"),
                    ("wide", "settings.chatWidth.wide"),
                    ("full", "settings.chatWidth.full"),
                ],
            );
            divider(ui);
            self.ui_zoom_control(ui);
        });
        sub_title(ui, &assets::t("settings.typographyCode"), false);
        group(ui, |ui| {
            #[cfg(windows)]
            {
                let mut picker = std::mem::take(&mut self.product.font_picker);
                picker.poll(ui);
                for (key, label) in [
                    ("fontSans", "settings.interfaceFont"),
                    ("fontMono", "settings.codeFont"),
                ] {
                    let prefs = self.product.prefs.clone();
                    row(ui, &prefs, label, Some(&format!("{label}Hint")), |ui| {
                        ui.column().gap(4).items_end().children(|ui| {
                            if let Some(value) = picker.control(ui, &prefs, key, key == "fontMono")
                            {
                                self.pref(key, json!(value));
                            }
                        });
                    });
                    divider(ui);
                }
                self.product.font_picker = picker;
            }
            self.bool_pref(ui, "codeWrap", "settings.codeWrap", true);
        });
    }
    #[cfg(windows)]
    fn import_theme_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Theme", &["json"])
            .pick_file()
        {
            use std::io::Read;
            let result = (|| {
                let mut text = String::new();
                std::fs::File::open(path)
                    .map_err(|e| e.to_string())?
                    .take(256 * 1024 + 1)
                    .read_to_string(&mut text)
                    .map_err(|e| e.to_string())?;
                crate::colors::import(&text)
            })();
            match result {
                Ok(theme) => {
                    let id = theme["id"].clone();
                    let mut themes = self.product.prefs["customThemes"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    themes.push(theme);
                    self.pref("customThemes", json!(themes));
                    self.pref("themeId", id);
                }
                Err(error) => self.report(error),
            }
        }
    }
    #[cfg(windows)]
    fn ssh_background_setting(&mut self, ui: &mut Ui<'_>) {
        let prefs = self.product.prefs.clone();
        let background = crate::appearance::ssh_background(&prefs);
        let mut color = cpui::Color::hex(background);
        // The picker shows the hex code and edits it in its panel, so no second field repeats it.
        row(ui, &prefs, "ssh.background", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui
                        .color_picker(&mut color)
                        .aria_label(assets::text(&prefs, "ssh.background"))
                        .changed()
                    {
                        self.pref("sshBackground", json!(crate::colors::string(color)));
                    }
                    if ui
                        .button(assets::text(&prefs, "ssh.followTheme"))
                        .small()
                        .outline()
                        .disabled(prefs["sshBackground"].is_null())
                        .clicked()
                    {
                        self.pref("sshBackground", Value::Null);
                    }
                });
        });
    }
    fn notification_settings(&mut self, ui: &mut Ui<'_>) {
        let mut value =
            serde_json::to_value(crate::notices::resolved(&self.product.settings)).unwrap();
        let before = value.clone();
        let prefs = self.product.prefs.clone();
        ui.column().w_fill().gap(0).children(|ui| {
            group(ui, |ui| {
                let mut mode = value["mode"]
                    .as_str()
                    .unwrap_or("notifications")
                    .to_string();
                let modes: Vec<_> = ["off", "notifications", "sound", "notifications_and_sound"]
                    .into_iter()
                    .map(|mode| {
                        (
                            mode.to_owned(),
                            assets::text(&prefs, &format!("settings.notificationsMode.{mode}")),
                        )
                    })
                    .collect();
                row(
                    ui,
                    &prefs,
                    "settings.notificationsMode",
                    Some("settings.notificationsHint"),
                    |ui| {
                        if ui
                            .select(&mut mode, &modes)
                            .small()
                            .w(160)
                            .aria_label(assets::text(&prefs, "settings.notificationsMode"))
                            .changed()
                        {
                            value["mode"] = json!(mode);
                        }
                    },
                );
                if value["mode"] != "off" {
                    divider(ui);
                    let mut enabled = value["backgroundOnly"].as_bool().unwrap_or(true);
                    let label = "settings.notificationsBackgroundOnly";
                    let hint = Some("settings.notificationsBackgroundOnlyHint");
                    if switch_row(ui, &prefs, label, hint, &mut enabled) {
                        value["backgroundOnly"] = json!(enabled);
                    }
                }
            });
            if value["mode"] != "off" {
                sub_title(
                    ui,
                    &assets::text(&prefs, "settings.notificationsEvents"),
                    false,
                );
                group(ui, |ui| {
                    for (i, (key, label)) in [
                        ("onComplete", "settings.notificationsOnComplete"),
                        ("onInput", "settings.notificationsOnInput"),
                        ("onError", "settings.notificationsOnError"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i > 0 {
                            divider(ui);
                        }
                        let mut enabled = value[key].as_bool().unwrap_or(true);
                        if switch_row(ui, &prefs, label, None, &mut enabled) {
                            value[key] = json!(enabled);
                        }
                    }
                });
            }
            sub_title(
                ui,
                &assets::text(&prefs, "settings.notificationsBadgeGroup"),
                false,
            );
            group(ui, |ui| {
                let label = "settings.notificationsBadge";
                let mut enabled = value["badgeEnabled"].as_bool().unwrap_or(true);
                let hint = Some("settings.notificationsBadgeHint");
                if switch_row(ui, &prefs, label, hint, &mut enabled) {
                    value["badgeEnabled"] = json!(enabled);
                }
                if !enabled {
                    return;
                }
                for (key, label, choices) in [
                    (
                        "badgeScope",
                        "settings.notificationsBadgeScope",
                        ["attention", "needs_input"],
                    ),
                    (
                        "badgeClear",
                        "settings.notificationsBadgeClear",
                        ["on_thread_open", "on_window_focus"],
                    ),
                ] {
                    divider(ui);
                    let mut selected = value[key].as_str().unwrap_or(choices[0]).to_owned();
                    row(ui, &prefs, label, None, |ui| {
                        if ui.with_theme(segmented_theme(ui), |ui| {
                            ui.segmented(&mut selected)
                                .aria_label(assets::text(&prefs, label))
                                .children(|group| {
                                    for choice in choices {
                                        group.item(
                                            choice.to_owned(),
                                            assets::text(&prefs, &format!("{label}.{choice}")),
                                        );
                                    }
                                })
                        }) {
                            value[key] = json!(selected);
                        }
                    });
                }
            });
        });
        if value != before {
            self.setting("notifications", value);
        }
    }
    fn agent_settings(&mut self, ui: &mut Ui<'_>) {
        self.native_agent_settings(ui);
    }
    fn voice_settings(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if self.product.voice.is_null() {
            self.refresh_voice();
        }
        let mut voice = self.product.settings["voice"].clone();
        if !voice.is_object() {
            voice = json!({});
        }
        let before = voice.clone();
        let status = self.product.voice.clone();
        #[cfg(windows)]
        let installing = status["installing"] == true
            || self
                .product
                .pending
                .values()
                .any(|p| matches!(p, crate::application::Pending::VoiceModel { .. }));
        #[cfg(not(windows))]
        let installing = status["installing"] == true;
        let prefs = self.product.prefs.clone();
        sub_title(ui, &assets::text(&prefs, "voice.models"), true);
        group(ui, |ui| {
            if status["mode"] == "endpoint" {
                row_with(
                    ui,
                    |ui| {
                        ui.text(assets::text(&prefs, "voice.endpointActive"))
                            .muted()
                            .line_height(20)
                            .w_fill();
                    },
                    None,
                    |_| {},
                );
                divider(ui);
            }
            let models = status["models"].as_array().cloned().unwrap_or_default();
            for (index, model) in models.iter().enumerate() {
                if index > 0 {
                    divider(ui);
                }
                let id = model["id"].as_str().unwrap_or("");
                let installed = model["installed"] == true;
                let active = model["active"] == true;
                let name = assets::text(&prefs, &format!("voice.model.{id}"));
                let name = if name.starts_with("voice.model.") {
                    model["name"].as_str().unwrap_or("").to_owned()
                } else {
                    name
                };
                let description = assets::text(&prefs, &format!("voice.model.{id}.desc"));
                let description = if description.starts_with("voice.model.") {
                    model["description"].as_str().unwrap_or("").to_owned()
                } else {
                    description
                };
                let bytes = model[if installed {
                    "installedBytes"
                } else {
                    "downloadBytes"
                }]
                .as_u64()
                .unwrap_or(0);
                let size = format!("{} MB", ((bytes + 524288) / 1048576).max(1));
                let size = assets::text(
                    &prefs,
                    if installed {
                        "voice.diskUsage"
                    } else {
                        "voice.downloadSize"
                    },
                )
                .replace("{size}", &size);
                let hint = format!("{description} · {size}");
                ui.key(id, |ui| {
                    row_with(
                        ui,
                        |ui| {
                            ui.row()
                                .w_fill()
                                .gap(8)
                                .flex_wrap()
                                .items_center()
                                .children(|ui| {
                                    ui.text(&name).font_medium().line_height(20);
                                    let badge = assets::text(
                                        &prefs,
                                        if active && installed {
                                            "voice.active"
                                        } else if installed {
                                            "voice.installed"
                                        } else {
                                            "voice.notInstalled"
                                        },
                                    );
                                    let badge = ui.badge(badge);
                                    if active && installed {
                                        badge.success();
                                    }
                                });
                        },
                        Some(&hint),
                        |ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                if installed {
                                    if !active
                                        && ui
                                            .button(assets::text(&prefs, "voice.use"))
                                            .outline()
                                            .small()
                                            .disabled(installing)
                                            .clicked()
                                    {
                                        voice["modelId"] = model["id"].clone();
                                    }
                                    #[cfg(windows)]
                                    if ui.row().disabled(installing).children(|ui| {
                                        danger_outline(ui, &assets::text(&prefs, "voice.uninstall"))
                                    }) {
                                        self.voice_model(id, false);
                                    }
                                } else {
                                    #[cfg(windows)]
                                    if ui
                                        .button(assets::text(&prefs, "voice.download"))
                                        .outline()
                                        .small()
                                        .disabled(installing || status["supported"] != true)
                                        .clicked()
                                    {
                                        self.voice_model(id, true);
                                    }
                                }
                            });
                        },
                    );
                });
            }
            #[cfg(windows)]
            if installing {
                let progress = &self.voice.progress;
                let done = progress["downloadedBytes"].as_u64().unwrap_or(0);
                let total = progress["totalBytes"].as_u64().unwrap_or(0);
                divider(ui);
                ui.column().w_fill().px(16).py(12).gap(6).children(|ui| {
                    if total > 0 {
                        ui.progress((done as f64 / total as f64).clamp(0., 1.))
                            .w_fill();
                    }
                    ui.text(format!(
                        "{} · {} / {} MB",
                        assets::text(&prefs, "voice.installing"),
                        done / 1048576,
                        total / 1048576
                    ))
                    .text_size(12.)
                    .muted()
                    .w_fill();
                });
            }
            #[cfg(windows)]
            let progress_error = self.voice.progress["error"].as_str().map(str::to_owned);
            #[cfg(not(windows))]
            let progress_error: Option<String> = None;
            let danger = assets::color(&assets::current_palette()["errorForeground"]);
            for error in [status["error"].as_str().map(str::to_owned), progress_error]
                .into_iter()
                .flatten()
            {
                divider(ui);
                ui.column().w_fill().px(16).py(10).children(|ui| {
                    ui.text(error)
                        .text_size(12.)
                        .line_height(16)
                        .text_color(danger)
                        .w_fill()
                        .selectable();
                });
            }
        });
        sub_title(ui, &assets::text(&prefs, "voice.recognition"), false);
        group(ui, |ui| {
            if status["languageHint"] == true {
                let mut language = voice["language"].as_str().unwrap_or("").to_owned();
                let languages = [
                    (
                        "".to_owned(),
                        assets::text(&prefs, "voice.languageAuto").to_owned(),
                    ),
                    ("zh".into(), "中文".into()),
                    ("en".into(), "English".into()),
                    ("ja".into(), "日本語".into()),
                    ("ko".into(), "한국어".into()),
                    ("yue".into(), "粵語".into()),
                ];
                row(ui, &prefs, "voice.language", None, |ui| {
                    if ui
                        .select(&mut language, &languages)
                        .small()
                        .w(CONTROL_WIDTH)
                        .aria_label(assets::text(&prefs, "voice.language"))
                        .changed()
                    {
                        voice["language"] = voice_optional(&language, false).unwrap();
                    }
                });
                divider(ui);
            }
            for (index, (key, label, default)) in [
                ("developerTerms", "voice.developerTerms", true),
                ("removeFillers", "voice.removeFillers", false),
            ]
            .into_iter()
            .enumerate()
            {
                if index > 0 {
                    divider(ui);
                }
                let mut value = voice[key].as_bool().unwrap_or(default);
                if switch_row(ui, &prefs, label, Some(&format!("{label}Hint")), &mut value) {
                    voice[key] = json!(value);
                }
            }
        });
        sub_title(ui, &assets::text(&prefs, "voice.terms"), false);
        group(ui, |ui| {
            let hint = assets::text(&prefs, "voice.termsHint");
            field(ui, None, Some(&hint), |ui| {
                let terms = self
                    .product
                    .fields
                    .entry("voice:terms".into())
                    .or_insert_with(|| {
                        voice["terms"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default()
                    });
                let response = ui
                    .text_input(terms)
                    .multiline(5)
                    .max_rows(8)
                    .w_fill()
                    .placeholder("Tailscale\n克劳德 = Claude")
                    .aria_label(assets::text(&prefs, "voice.terms"))
                    .response();
                if response.lost_focus() {
                    match voice_terms(terms) {
                        Ok(terms) => voice["terms"] = json!(terms),
                        Err(error) => self.report(error),
                    }
                }
            });
        });
        for (heading, fields) in [
            (
                "voice.cleanup",
                vec![
                    ("cleanupUrl", "voice.cleanupUrl", false),
                    ("cleanupModel", "voice.modelName", false),
                    ("cleanupInstructions", "voice.cleanupInstructions", true),
                ],
            ),
            (
                "voice.endpointSection",
                vec![
                    ("endpointUrl", "voice.endpointUrl", false),
                    ("endpointModel", "voice.modelName", false),
                ],
            ),
        ] {
            sub_title(ui, &assets::text(&prefs, heading), false);
            group(ui, |ui| {
                for (index, (key, label, multiline)) in fields.into_iter().enumerate() {
                    if index > 0 {
                        divider(ui);
                    }
                    let name = assets::text(&prefs, label);
                    let hint_key = format!("voice.{key}Hint");
                    let hint = assets::text(&prefs, &hint_key);
                    let hint = (hint != hint_key).then_some(hint);
                    let placeholder = match key {
                        "cleanupUrl" => "http://127.0.0.1:11434/v1/chat/completions".to_owned(),
                        "cleanupModel" => "qwen2.5:3b".to_owned(),
                        "cleanupInstructions" => {
                            assets::text(&prefs, "voice.cleanupInstructionsPlaceholder")
                        }
                        "endpointUrl" => "http://127.0.0.1:8080/v1/audio/transcriptions".to_owned(),
                        _ => "whisper-1".to_owned(),
                    };
                    field(ui, Some(&name), hint.as_deref(), |ui| {
                        let text = self
                            .product
                            .fields
                            .entry(format!("voice:{key}"))
                            .or_insert_with(|| voice[key].as_str().unwrap_or("").into());
                        let input = ui
                            .text_input(text)
                            .w_fill()
                            .placeholder(&placeholder)
                            .aria_label(&name);
                        let input = if multiline {
                            input.multiline(2).max_rows(8)
                        } else {
                            input
                        };
                        let response = input.response();
                        if response.submitted() || response.lost_focus() {
                            match voice_optional(text, key.ends_with("Url")) {
                                Ok(value) => voice[key] = value,
                                Err(error) => self.report(error),
                            }
                        }
                    });
                }
            });
        }
        if voice != before {
            self.setting("voice", voice);
        }
    }
    fn remote_settings(&mut self, ui: &mut Ui<'_>) {
        let prefs = self.product.prefs.clone();
        let remote = self.product.remote.clone();
        let address = remote_url(&remote).map(str::to_owned);
        let read_only = self
            .product
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client);
        let mut request = None;
        if !read_only {
            group(ui, |ui| {
                if let Some(address) = &address {
                    let label = assets::text(&prefs, "settings.remoteActive");
                    row_with(
                        ui,
                        |ui| {
                            ui.text(label).font_medium().line_height(20).w_fill();
                            ui.text(address)
                                .mono()
                                .text_size(12.)
                                .line_height(16)
                                .muted()
                                .w_fill()
                                .selectable();
                            if remote["lanUrl"].is_string() {
                                let warning =
                                    assets::color(&assets::current_palette()["warningForeground"]);
                                ui.text(assets::text(&prefs, "settings.lanActiveHint"))
                                    .text_size(12.)
                                    .line_height(16)
                                    .text_color(warning)
                                    .w_fill();
                            }
                        },
                        None,
                        |ui| {
                            if ui
                                .button(assets::text(&prefs, "settings.remoteStop"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                request = Some(
                                    json!({"enabled":false,"tailscaleServe":false,"lan":false}),
                                );
                            }
                        },
                    );
                } else {
                    row(
                        ui,
                        &prefs,
                        "settings.tailscale",
                        Some("settings.remoteEnableHint"),
                        |ui| {
                            if ui
                                .button(assets::text(&prefs, "settings.tailscaleServe"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                request = Some(json!({"enabled":true,"tailscaleServe":true}));
                            }
                        },
                    );
                    divider(ui);
                    row(ui, &prefs, "settings.lan", Some("settings.lanHint"), |ui| {
                        if ui
                            .button(assets::text(&prefs, "settings.remoteStart"))
                            .outline()
                            .small()
                            .clicked()
                        {
                            request = Some(json!({"enabled":true,"lan":true}));
                        }
                    });
                    divider(ui);
                    let name = assets::text(&prefs, "settings.remoteProxy");
                    let port = remote["port"].as_u64().unwrap_or(4180);
                    let hint = assets::text(&prefs, "settings.remoteProxyTarget")
                        .replace("{target}", &format!("http://127.0.0.1:{port}"));
                    field(ui, Some(&name), Some(&hint), |ui| {
                        let proxy = self
                            .product
                            .fields
                            .entry("remote:proxy".into())
                            .or_default();
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            let submitted = ui
                                .text_input(proxy)
                                .placeholder("https://arco.example.com")
                                .aria_label(assets::text(&prefs, "settings.remoteProxyUrl"))
                                .w_fill()
                                .submitted();
                            let start = ui
                                .button(assets::text(&prefs, "settings.remoteStart"))
                                .outline()
                                .small()
                                .disabled(proxy.trim().is_empty())
                                .clicked();
                            if (submitted || start) && !proxy.trim().is_empty() {
                                request = Some(json!({"enabled":true,"externalUrl":proxy.trim()}));
                            }
                        });
                    });
                }
            });
            group(ui, |ui| {
                self.bool_setting(ui, "remoteResume", "settings.remoteResume");
                if let Some(error) = remote["resumeError"].as_str().filter(|e| !e.is_empty()) {
                    let color = assets::color(&assets::current_palette()["errorForeground"]);
                    let text = assets::text(&prefs, "settings.remoteResumeFailed")
                        .replace("{error}", error);
                    ui.column().w_fill().px(16).pb(12).children(|ui| {
                        ui.text(text)
                            .text_size(12.)
                            .line_height(16)
                            .text_color(color)
                            .w_fill()
                            .selectable();
                    });
                }
            });
        }
        if let Some(params) = request {
            self.fetch("remote.set", params, "remote");
        }
        if !read_only && address.is_some() {
            sub_title(ui, &assets::text(&prefs, "settings.pairDevice"), false);
            let pairing = live_pairing(&self.product.pairing, &remote, unix_millis());
            if let Some(expires) = pairing["expiresAt"].as_i64() {
                let left = expires.saturating_sub(unix_millis()).max(0) as u64;
                ui.request_repaint_after(std::time::Duration::from_millis(left + 1));
            }
            let mut pair = false;
            group(ui, |ui| {
                let code = pairing["code"].as_str();
                row_with(
                    ui,
                    |ui| {
                        if let Some(code) = code {
                            ui.text(code)
                                .mono()
                                .font_semibold()
                                .text_size(28.)
                                .line_height(36)
                                .selectable();
                        } else {
                            ui.text(assets::text(&prefs, "settings.pairDevice"))
                                .font_medium()
                                .line_height(20)
                                .w_fill();
                        }
                    },
                    pairing["url"].as_str(),
                    |ui| {
                        ui.row().gap(8).items_center().children(|ui| {
                            if let Some(url) = pairing["url"].as_str()
                                && ui
                                    .button(assets::text(&prefs, "settings.remoteCopyLink"))
                                    .outline()
                                    .small()
                                    .clicked()
                            {
                                ui.copy_text(url);
                            }
                            pair = ui
                                .button(assets::text(
                                    &prefs,
                                    if code.is_some() {
                                        "settings.newCode"
                                    } else {
                                        "settings.pairDevice"
                                    },
                                ))
                                .outline()
                                .small()
                                .clicked();
                        });
                    },
                );
            });
            if pair {
                self.fetch("remote.createPairing", json!({}), "pairing");
            }
        }
        sub_title(ui, &assets::text(&prefs, "settings.devices"), false);
        let devices = remote["devices"].as_array().cloned().unwrap_or_default();
        let mut revoke = None;
        group(ui, |ui| {
            if devices.is_empty() {
                row_with(
                    ui,
                    |ui| {
                        ui.text(assets::text(&prefs, "settings.noDevices"))
                            .muted()
                            .line_height(20)
                            .w_fill();
                    },
                    None,
                    |_| {},
                );
            }
            for (index, device) in devices.iter().enumerate() {
                if index > 0 {
                    divider(ui);
                }
                let name = device["name"].as_str().unwrap_or("").to_owned();
                ui.key(device["id"].as_str().unwrap_or(""), |ui| {
                    row_with(
                        ui,
                        |ui| {
                            ui.text(&name).font_medium().line_height(20).w_fill();
                        },
                        None,
                        |ui| {
                            if danger_outline(ui, &assets::text(&prefs, "settings.revoke")) {
                                revoke = Some((device["id"].clone(), name.clone()));
                            }
                        },
                    );
                });
            }
        });
        if let Some((id, name)) = revoke {
            self.product.confirm = Some((
                "remote.revokeDevice",
                json!({"deviceId":id}),
                format!("{} · {name}", assets::text(&prefs, "settings.revoke")),
            ));
        }
    }
    fn about_settings(&mut self, ui: &mut Ui<'_>) {
        let prefs = self.product.prefs.clone();
        let checking =
            self.product.pending.values().any(|pending| {
                matches!(pending, crate::application::Pending::Data("update", _, _))
            });
        let installing = self.product.pending.values().any(|pending| {
            matches!(
                pending,
                crate::application::Pending::Action {
                    method: "app.installUpdate",
                    ..
                }
            )
        });
        let update = self.product.update.clone();
        let progress = &update["progress"];
        let busy = installing || progress.is_object() && progress["done"] != true;
        let available = update["available"] == true;
        let auto = update["canAutoInstall"] == true;
        let latest = update["latestVersion"].as_str().unwrap_or("");
        let status = update_status(&update, &prefs, busy);
        let app = self.product.app_info.clone();
        group(ui, |ui| {
            row(ui, &prefs, "settings.version", None, |ui| {
                value_text(
                    ui,
                    app.as_ref().map(|app| app.version.as_str()).unwrap_or("—"),
                );
            });
            divider(ui);
            let title = assets::text(&prefs, "update.title");
            row_with(
                ui,
                |ui| {
                    ui.text(title).font_medium().line_height(20).w_fill();
                },
                Some(&status),
                |ui| {
                    ui.row()
                        .gap(8)
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .children(|ui| {
                            if checking {
                                ui.spinner().size(14);
                            }
                            if ui
                                .button(assets::text(
                                    &prefs,
                                    if checking {
                                        "update.checking"
                                    } else {
                                        "update.check"
                                    },
                                ))
                                .outline()
                                .small()
                                .disabled(checking || busy)
                                .clicked()
                            {
                                self.fetch("app.checkUpdate", json!({}), "update");
                            }
                            if available
                                && !app.as_ref().is_some_and(|app| app.remote_client)
                                && ui
                                    .button(assets::text(
                                        &prefs,
                                        if auto {
                                            "update.installRestart"
                                        } else {
                                            "update.downloadPage"
                                        },
                                    ))
                                    .primary()
                                    .small()
                                    .disabled(busy)
                                    .clicked()
                            {
                                self.action("app.installUpdate", json!({}));
                            }
                        });
                },
            );
            if busy && progress["stage"] == "downloading" {
                let total = progress["totalBytes"].as_u64().unwrap_or(0);
                let downloaded = progress["downloadedBytes"].as_u64().unwrap_or(0);
                if total > 0 {
                    ui.column().w_fill().px(16).pb(12).children(|ui| {
                        ui.progress((downloaded as f64 / total as f64).clamp(0., 1.))
                            .w_fill();
                    });
                }
            }
            if available && (update["notes"].is_string() || update["releaseUrl"].is_string()) {
                divider(ui);
                ui.column().w_fill().px(16).py(12).gap(8).children(|ui| {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.text(
                            assets::text(&prefs, "update.whatsNew")
                                .replace("{version}", &format!("v{latest}")),
                        )
                        .font_medium()
                        .line_height(20)
                        .w_fill();
                        let mut theme = ui.theme();
                        theme.control_height_sm = 24.;
                        theme.font_size_sm = 12.;
                        if let Some(url) = update["releaseUrl"].as_str()
                            && ui.with_theme(theme, |ui| {
                                ui.button(assets::text(&prefs, "update.viewRelease"))
                                    .ghost()
                                    .small()
                                    .clicked()
                            })
                        {
                            self.open_link(url);
                        }
                    });
                    if let Some(notes) = update["notes"].as_str() {
                        ui.scroll().w_fill().max_h(288).children(|ui| {
                            ui.text(notes).w_fill().selectable();
                        });
                    }
                });
            }
            if let Some(app) = &app {
                divider(ui);
                row(ui, &prefs, "settings.dataDir", None, |ui| {
                    ui.text(&app.data_dir)
                        .mono()
                        .text_size(12.)
                        .muted()
                        .truncate()
                        .text_align(cpui::Align::End)
                        .w_fill()
                        .tooltip(&app.data_dir);
                });
                divider(ui);
                row(ui, &prefs, "settings.host", None, |ui| {
                    value_text(ui, &format!("{} · {}", app.hostname, app.platform));
                });
                divider(ui);
                row(ui, &prefs, "settings.protocol", None, |ui| {
                    value_text(ui, &format!("v{}", app.protocol_version));
                });
            }
        });
    }
}

fn update_status(update: &Value, prefs: &Value, busy: bool) -> String {
    let progress = &update["progress"];
    if let Some(error) = progress["error"].as_str() {
        return error.into();
    }
    if busy {
        return match progress["stage"].as_str() {
            Some("installing") => assets::text(prefs, "update.installing"),
            Some("restarting") => assets::text(prefs, "update.restarting"),
            _ => {
                let downloaded = progress["downloadedBytes"].as_u64().unwrap_or(0) as u128;
                let total = progress["totalBytes"].as_u64().unwrap_or(0) as u128;
                let percent = if total > 0 {
                    (downloaded * 100 / total).min(100)
                } else {
                    0
                };
                assets::text(prefs, "update.downloading").replace("{percent}", &percent.to_string())
            }
        };
    }
    if progress["stage"] == "restarting" {
        assets::text(prefs, "update.restarting")
    } else if update["available"] == true {
        assets::text(prefs, "update.available")
            .replace("{version}", update["latestVersion"].as_str().unwrap_or(""))
    } else {
        assets::text(
            prefs,
            if update.get("available").is_some() {
                "update.upToDate"
            } else {
                "update.notChecked"
            },
        )
    }
}

fn voice_optional(text: &str, url: bool) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Value::Null);
    }
    if url {
        let parsed = reqwest::Url::parse(text)
            .map_err(|_| "请输入完整的 HTTP 或 HTTPS 接口地址".to_owned())?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err("接口地址须使用 HTTP 或 HTTPS，且不能包含用户名或密码".into());
        }
    }
    Ok(json!(text))
}
fn voice_terms(text: &str) -> Result<Vec<String>, String> {
    let terms: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if terms.len() > 500 {
        return Err("语音术语最多为 500 行".into());
    }
    Ok(terms)
}

#[cfg(test)]
mod voice_tests {
    use super::*;
    #[test]
    fn voice_endpoints_reject_credentials_and_optional_values_are_trimmed() {
        for text in [
            "http://127.0.0.1:8000/v1/audio/transcriptions",
            "https://localhost/v1/chat/completions",
            "",
        ] {
            assert!(voice_optional(text, true).is_ok());
        }
        for text in [
            "file:///C:/tmp",
            "http://user:secret@localhost/v1",
            "javascript:alert(1)",
            "localhost:8000",
        ] {
            assert!(voice_optional(text, true).is_err());
        }
        assert_eq!(voice_optional("  model ", false).unwrap(), json!("model"));
        assert_eq!(voice_optional("  ", false).unwrap(), Value::Null);
    }
    #[test]
    fn update_status_uses_progress_errors_and_clamps_large_download_counters() {
        let prefs = json!({"language":"en"});
        assert_eq!(
            update_status(&Value::Null, &prefs, false),
            assets::text(&prefs, "update.notChecked")
        );
        assert_eq!(
            update_status(
                &json!({"progress":{"error":"download failed","stage":"error","done":true}}),
                &prefs,
                false
            ),
            "download failed"
        );
        assert!(update_status(&json!({"progress":{"stage":"downloading","downloadedBytes":u64::MAX,"totalBytes":1,"done":false}}),&prefs,true).contains("100%"));
        assert_eq!(
            update_status(
                &json!({"progress":{"stage":"installing","done":false}}),
                &prefs,
                true
            ),
            assets::text(&prefs, "update.installing")
        );
    }
}
