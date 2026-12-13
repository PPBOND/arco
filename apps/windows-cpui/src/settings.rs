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

// Route, localization key, and the glyph shared by navigation and detail.
const CATEGORIES: [(&str, &str, &str, u32); 8] = [
    ("general", "settings.general", "settings", 0x687687),
    ("threads", "settings.threads", "message-square", 0x16a464),
    ("appearance", "settings.appearance", "palette", 0x7561df),
    ("notifications", "settings.notifications", "bell", 0xe34655),
    ("agents", "settings.agents", "bot", 0x237ce6),
    ("voice", "settings.voice", "mic", 0xe18127),
    ("remote", "settings.remote", "broadcast", 0x1594a8),
    ("about", "settings.about", "info", 0x64758d),
];

// The content column survives category switches. Measure it once, before
// entering the per-page key, so a newly opened page need not do a second
// layout pass just to discover the same width for each group.
thread_local! {
    static FORM_WIDTH: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
}

fn content_width(ui: &mut Ui<'_>, inset: f32) -> f32 {
    FORM_WIDTH
        .get()
        .map_or_else(|| ui.available_width(), |w| (w - inset).max(1.))
}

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
        .bg(theme.surface)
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
    let room = content_width(ui, 34.);
    ui.column()
        .max_w(if room >= 480. { room * 0.55 } else { room })
        .children(|ui| {
            ui.text(text)
                .mono()
                .text_size(12.)
                .muted()
                .w_fill()
                .text_align(cpui::Align::End)
                .selectable();
        });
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

/// A full-width divider for popovers, inset to align with the labels in a settings card.
pub(crate) fn divider(ui: &mut Ui<'_>) {
    let color = ui.theme().border.alpha(0.65);
    ui.column().w_fill().h(1).bg(color).children(|_| {});
}
fn row_divider(ui: &mut Ui<'_>) {
    let color = ui.theme().surface.mix(ui.theme().border, 0.69);
    ui.column().w_fill().mx(16).h(1).bg(color).children(|_| {});
}

/// The heading of a settings page, with an optional action at its end.
fn section_title(
    ui: &mut Ui<'_>,
    title: &str,
    icon: &str,
    tint: u32,
    action: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .min_h(32)
        .pb(16)
        .gap(12)
        .flex_wrap()
        .items_center()
        .children(|ui| {
            let badge = assets::settings_icon(ui, icon, tint, 34.);
            ui.image(&badge).size(34, 34);
            ui.text(title)
                .font_semibold()
                .text_size(22.)
                .line_height(28)
                .w_fill();
            let mut theme = control_theme(ui);
            theme.foreground = theme.accent.mix(theme.foreground, 0.2);
            ui.with_theme(theme, action);
        });
}

/// The section heading above a card. `first` drops the space that separates it from a card above.
fn sub_title(ui: &mut Ui<'_>, title: &str, first: bool) {
    ui.column()
        .w_fill()
        .pt(if first { 0. } else { 4. })
        .pl(4)
        .pb(8)
        .children(|ui| {
            ui.text(title)
                .text_size(13.)
                .line_height(19)
                .font_semibold()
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

/// A compact native segmented control, with an opaque selected surface.
fn choice_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut t = ui.theme();
    let dark = t.is_dark();
    let ink = t.foreground;
    t.muted = t.surface.mix(ink, if dark { 0.09 } else { 0.082 });
    t.muted_foreground = t.muted_foreground.mix(ink, 0.18);
    t.surface = if dark {
        t.surface.mix(ink, 0.235)
    } else {
        t.surface
    };
    t.foreground = if dark { ink } else { t.accent.mix(ink, 0.24) };
    t.font_size = 12.5;
    t.font_size_sm = 12.5;
    t.control_height = 30.;
    t.control_height_sm = 30.;
    t.radius = 9.;
    t.radius_sm = 7.;
    t.shadow = t.shadow.alpha(0.);
    t
}

/// Short choices line up in a common control column. Let a long translation
/// grow the column, and collapse the minimum for small windows.
fn choice_strip(ui: &mut Ui<'_>, control: impl FnOnce(&mut Ui<'_>) -> bool) -> bool {
    let width = ui.available_width().clamp(0., 192.);
    let theme = choice_theme(ui);
    ui.column()
        .min_w(width)
        .children(|ui| ui.with_theme(theme, control))
}

fn control_theme(ui: &Ui<'_>) -> cpui::Theme {
    let mut theme = ui.theme();
    let narrow = ui.window_size().0 < 640.;
    theme.font_size = if narrow { 14. } else { 13. };
    theme.font_size_sm = theme.font_size;
    theme.control_height_sm = if narrow { 32. } else { 28. };
    theme.radius_sm = 7.;
    theme.border_strong = theme.border_strong.mix(theme.border, 0.35);
    theme
}

fn toggle(ui: &mut Ui<'_>, value: &mut bool, label: impl std::fmt::Display) -> bool {
    let (width, height) = if ui.window_size().0 < 640. {
        (38., 22.)
    } else {
        (34., 20.)
    };
    ui.switch(value, "")
        .size(width, height)
        .aria_label(label)
        .changed()
}

fn caption(key: &str) -> String {
    assets::localized(key).to_owned()
}

fn row(ui: &mut Ui<'_>, label: &str, hint: Option<&str>, control: impl FnOnce(&mut Ui<'_>)) {
    labelled_row(ui, label, hint, false, control);
}

/// A row whose switch stays beside its text at any width: the switch never needs a line of its own.
fn switch_row(ui: &mut Ui<'_>, label: &str, hint: Option<&str>, value: &mut bool) -> bool {
    let mut changed = false;
    labelled_row(ui, label, hint, true, |ui| {
        changed = toggle(ui, value, assets::localized(label));
    });
    changed
}

// Small, monochrome row glyphs distinguish controls without competing with
// the colored category badge. Custom rows supply their own leading content.
fn setting_glyph(key: &str) -> Option<&'static str> {
    Some(match key {
        "settings.language" | "voice.language" => "globe",
        "settings.externalEditor" => "code",
        "settings.idleRelease" | "settings.activityWindow" => "history",
        "settings.keepRunning" | "settings.notificationsBackgroundOnly" => "layers",
        "settings.launchAtLogin" => "zap",
        "settings.runningSend" => "arrow-up",
        "settings.composerShowLimits" => "sliders-horizontal",
        "settings.composerShowContext" => "brain",
        "settings.sidebarOrder" => "panel-left-open",
        "settings.hideDisabledHistory" => "archive",
        "settings.bypassMemory" => "lock",
        "settings.theme" => "palette",
        "settings.paperGrain" => "file-text",
        "ssh.background" => "square-terminal",
        "native.uiZoom" => "zoom-in",
        "settings.fontStyle" | "settings.fontScale" | "settings.chatWidth" => "align-left",
        "settings.codeFont" | "settings.codeWrap" => "code",
        "settings.interfaceFont" => "paintbrush",
        "settings.notificationsMode" | "settings.notificationsBadge" => "bell",
        "settings.notificationsBadgeScope" => "list-filter",
        "settings.notificationsBadgeClear" => "rotate-ccw",
        "settings.notificationsOnComplete" => "circle-check",
        "settings.notificationsOnError" => "triangle-alert",
        "settings.notificationsOnInput" => "message-square-text",
        "settings.tailscale" | "settings.lan" => "broadcast",
        "settings.version" => "info",
        "settings.dataDir" => "folder",
        "settings.host" => "monitor",
        "settings.protocol" => "server",
        _ => return None,
    })
}

fn labelled_row(
    ui: &mut Ui<'_>,
    label: &str,
    hint: Option<&str>,
    inline: bool,
    control: impl FnOnce(&mut Ui<'_>),
) {
    let hint = hint
        .map(|key| (key, assets::localized(key)))
        .filter(|(key, text)| text != key)
        .map(|(_, text)| text);
    let glyph = setting_glyph(label);
    let label = assets::localized(label);
    row_layout(
        ui,
        inline,
        glyph,
        |ui| {
            ui.text(label).font_medium().line_height(20).w_fill();
        },
        hint,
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
    row_layout(ui, false, None, label, hint, control);
}

/// [`row_with`], where an `inline` control keeps its place beside the text at any width.
fn row_layout(
    ui: &mut Ui<'_>,
    inline: bool,
    glyph: Option<&str>,
    label: impl FnOnce(&mut Ui<'_>),
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    let width = content_width(ui, 2.);
    let narrow = !inline && width < 512. * ui.theme().text_scale;
    let glyph = glyph.filter(|_| width >= 390.);
    let body = if narrow {
        ui.column()
    } else {
        ui.row().items_center()
    };
    body.w_fill()
        .px(16)
        .py(11)
        .gap(if narrow { 8. } else { 18. })
        .children(|ui| {
            ui.column()
                .w_fill()
                .pl(if glyph.is_some() { 27. } else { 0. })
                .gap(2)
                .children(|ui| {
                    if let Some(name) = glyph {
                        let theme = ui.theme();
                        let ink = theme.muted_foreground.mix(theme.accent, 0.32);
                        let icon = assets::icon_color_at(ui, name, false, ink, 17.);
                        ui.column().absolute().left(0).top(1.5).children(|ui| {
                            ui.image(&icon).size(17, 17);
                        });
                    }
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
        let category = CATEGORIES
            .iter()
            .find(|item| Some(item.0) == self.product.settings_page.as_deref())
            .unwrap_or(&CATEGORIES[0]);
        let current = category.0;

        let theme = ui.theme();
        let width = ui.available_width();
        let compact = width < 720.;
        let gutter = if width < 500. { 14. } else { 26. };
        let nav_width = (width * 0.21).clamp(192., 228.);
        let rail = assets::color(&assets::current_palette()["sidebar"])
            .mix(theme.accent, if theme.is_dark() { 0.035 } else { 0.028 });
        let base = if theme.is_dark() {
            theme.background
        } else {
            theme.surface.mix(theme.foreground, 0.043)
        };
        let line = theme.border.alpha(0.75);
        self.status_toast(ui);
        let body = if compact { ui.column() } else { ui.row() };
        body.fill().gap(0).bg(base).children(|ui| {
            let nav = if compact {
                ui.column().w_fill()
            } else {
                ui.column().w(nav_width).h_fill()
            };
            nav.bg(rail).gap(0).children(|ui| {
                ui.row()
                    .w_fill()
                    .h(50)
                    .pl(12)
                    .pr(if compact {
                        crate::chrome::CAPTION_WIDTH
                    } else {
                        8.
                    })
                    .gap(6)
                    .items_center()
                    .drag_window()
                    .children(|ui| {
                        if assets::button(ui, "arrow-left", assets::t("git.back")) {
                            self.product.settings_page = None;
                        }
                        ui.text(assets::t("settings.title"))
                            .font_semibold()
                            .text_size(16.)
                            .w_fill()
                            .truncate();
                    });
                if compact {
                    let columns = if width < 432. { 2 } else { 4 };
                    ui.grid_cols(columns)
                        .w_fill()
                        .px(10)
                        .pb(8)
                        .gap(3)
                        .children(|ui| {
                            self.settings_navigation(ui, current, true);
                        });
                } else {
                    ui.scroll()
                        .fill()
                        .px(12)
                        .pt(8)
                        .pb(16)
                        .gap(3)
                        .children(|ui| {
                            self.settings_navigation(ui, current, false);
                        });
                }
            });
            if compact {
                ui.column().w_fill().h(1).bg(line).children(|_| {});
            } else {
                ui.column().w(1).h_fill().bg(line).children(|_| {});
            }
            ui.column().fill().gap(0).children(|ui| {
                if !compact {
                    ui.row().w_fill().h(32).drag_window().children(|_| {});
                }
                let room = ui.available_width().min(756.) - gutter * 2.;
                let previous = FORM_WIDTH.replace(Some(room));
                // Each page owns its scroll offset and focusable controls.
                ui.key(current, |ui| {
                    ui.scroll().fill().children(|ui| {
                        ui.column()
                            .w_fill()
                            .max_w(756)
                            .self_center()
                            .px(gutter)
                            .pt(if compact { 16. } else { 10. })
                            .pb(48)
                            .gap(0)
                            .children(|ui| self.settings_detail(ui, current));
                    });
                });
                FORM_WIDTH.set(previous);
            });
        });
    }

    fn settings_navigation(&mut self, ui: &mut Ui<'_>, current: &str, compact: bool) {
        let mut theme = ui.theme();
        theme.row_height = if compact { 32. } else { 36. };
        theme.radius_sm = 9.;
        theme.spacing = if compact { 6. } else { 10. };
        if compact {
            theme.font_size = 13.;
        }
        let accent = theme.accent;
        let hover =
            assets::color(&assets::current_palette()["sidebar"]).mix(theme.foreground, 0.12);
        let changed_page = ui.local_mut("visible-page", String::new, |last| {
            let changed = last != current;
            if changed {
                current.clone_into(last);
            }
            changed
        });
        for &(page, key, icon, tint) in &CATEGORIES {
            if !compact && matches!(page, "agents" | "about") {
                ui.column().w_fill().px(10).py(8).children(|ui| {
                    ui.column().w_fill().h(1).bg(theme.border).children(|_| {});
                });
            }
            let active = current == page;
            let mut item = theme;
            item.muted = if active {
                theme
                    .background
                    .mix(accent, if theme.is_dark() { 0.33 } else { 0.14 })
            } else {
                hover
            };
            if active && !theme.is_dark() {
                item.foreground = accent.mix(theme.foreground, 0.26);
            }
            let label = assets::t(key);
            let icon = assets::settings_icon(ui, icon, tint, item.font_size + 2.);
            let mut selected = current;
            let response = ui.column().w_fill().children(|ui| {
                ui.with_theme(item, |ui| {
                    ui.sidebar_item(&mut selected, page, &label)
                        .icon(&icon)
                        .response()
                })
            });
            if !compact && ((active && changed_page) || response.changed()) {
                ui.scroll_into_view(&response);
            }
            if compact {
                let font = cpui::Font::ui(item.font_size * item.text_scale);
                let room = response.rect().w - item.spacing * 4. - item.font_size - 2.;
                assets::tooltip_if_clipped(ui, &response, &label, font, room);
            }
            if response.changed() || response.clicked() {
                self.product.settings_page = Some(page.into());
                match page {
                    "remote" => self.fetch("remote.status", json!({}), "remote"),
                    "voice" => self.fetch("voice.status", json!({}), "voice"),
                    "general" => self.product.autostart = None,
                    _ => {}
                }
            }
        }
    }

    fn settings_detail(&mut self, ui: &mut Ui<'_>, current: &str) {
        let &(_, key, icon, tint) = CATEGORIES
            .iter()
            .find(|item| item.0 == current)
            .unwrap_or(&CATEGORIES[0]);
        let title = assets::t(key);
        let mut test = false;
        let mut refresh = false;
        let read_only = self
            .product
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client);
        section_title(ui, title, icon, tint, |ui| match current {
            "notifications" => {
                let icon = assets::icon_color_at(ui, "bell", false, ui.theme().foreground, 14.);
                test = ui
                    .button(assets::t("settings.notificationsTest"))
                    .icon(&icon)
                    .icon_size(14.)
                    .outline()
                    .small()
                    .clicked();
            }
            "agents" => {
                let icon =
                    assets::icon_color_at(ui, "refresh-cw", false, ui.theme().foreground, 14.);
                refresh = ui
                    .button(assets::t("settings.refreshAgents"))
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
        match current {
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
    }
    fn bool_pref(&mut self, ui: &mut Ui<'_>, key: &str, label: &str, default: bool) {
        let mut value = self.product.prefs[key].as_bool().unwrap_or(default);

        if switch_row(ui, label, Some(&format!("{label}Hint")), &mut value) {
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

        let choices: Vec<_> = choices
            .iter()
            .map(|(id, name)| {
                (
                    id.to_string(),
                    if assets::product()["locales"]["en"].get(*name).is_some() {
                        caption(name)
                    } else {
                        name.to_string()
                    },
                )
            })
            .collect();
        row(ui, label, Some(&format!("{label}Hint")), |ui| {
            if ui
                .select(&mut value, &choices)
                .small()
                .w(CONTROL_WIDTH)
                .aria_label(caption(label))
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
        let mut value = choices
            .iter()
            .find(|(id, _)| self.product.prefs[key].as_str() == Some(*id))
            .map_or(default, |c| c.0);
        row(ui, label, Some(&format!("{label}Hint")), |ui| {
            if choice_strip(ui, |ui| {
                ui.segmented(&mut value)
                    .w_fill()
                    .inset(2.)
                    .aria_label(caption(label))
                    .children(|group| {
                        for (id, name) in choices {
                            group.item(*id, assets::localized(name));
                        }
                    })
            }) {
                self.pref(key, json!(value));
            }
        });
    }
    fn font_size_control(&mut self, ui: &mut Ui<'_>) {
        let mut size = assets::chat_size(&self.product.prefs) as f64;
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
        row(ui, "settings.fontScale", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui.with_theme(choice_theme(ui), |ui| {
                        ui.segmented(&mut scale)
                            .inset(2.)
                            .aria_label(assets::t("settings.fontScale"))
                            .children(|group| {
                                for id in ["compact", "default", "large", "xlarge"] {
                                    group.item(id, caption(&format!("settings.fontScale.{id}")));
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
                            .aria_label(assets::t("settings.fontScale"))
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

        let label = assets::t("native.uiZoom");
        row(ui, "native.uiZoom", None, |ui| {
            if number_control(ui, &mut value, 0.8..=1.5, Some((0.05, 2)), &label) {
                self.pref("uiZoom", json!(value));
            }
        });
    }
    /// Preset spans as in the original, and a day count once "Custom" is chosen.
    fn activity_window(&mut self, ui: &mut Ui<'_>) {
        const PRESETS: [u64; 4] = [7, 14, 30, 0];

        let mut days = crate::sidebar::model::activity_days(&self.product.prefs) as u64;
        let custom =
            self.product.fields.contains_key("activity:custom") || !PRESETS.contains(&days);
        let mut choice = if custom {
            "custom".to_owned()
        } else {
            days.to_string()
        };
        let label = assets::t("settings.activityWindow");
        row(
            ui,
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
                            let days_label = assets::t("settings.activityCustomDays");
                            if ui.with_theme(theme, |ui| {
                                ui.number_input(&mut days, 1..=3650)
                                    .small()
                                    .w(44)
                                    .aria_label(days_label)
                                    .changed()
                            }) {
                                self.pref("sidebarActivityDays", json!(days));
                            }
                            ui.text(assets::t("settings.activityDaysUnit"))
                                .text_size(12.)
                                .muted();
                        }
                        if ui.with_theme(choice_theme(ui), |ui| {
                            ui.segmented(&mut choice)
                                .inset(2.)
                                .aria_label(&label)
                                .children(|group| {
                                    for days in PRESETS {
                                        let name = if days == 0 {
                                            assets::t("settings.activityAll").to_owned()
                                        } else {
                                            assets::t("settings.activityDays")
                                                .replace("{n}", &days.to_string())
                                        };
                                        group.item(days.to_string(), name);
                                    }
                                    group.item(
                                        "custom".to_owned(),
                                        assets::t("settings.activityCustom"),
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

        if switch_row(ui, label, Some(&format!("{label}Hint")), &mut value) {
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
            row_divider(ui);

            let mut editor = self.product.settings["externalEditor"]
                .as_str()
                .unwrap_or("auto")
                .to_string();
            row(
                ui,
                "settings.externalEditor",
                Some("settings.externalEditorHint"),
                |ui| {
                    if ui
                        .select(
                            &mut editor,
                            &[
                                ("auto".into(), assets::t("settings.editor.auto").to_owned()),
                                ("code".into(), assets::t("settings.editor.code").to_owned()),
                                (
                                    "cursor".into(),
                                    assets::t("settings.editor.cursor").to_owned(),
                                ),
                                ("zed".into(), assets::t("settings.editor.zed").to_owned()),
                                (
                                    "system".into(),
                                    assets::t("settings.editor.system").to_owned(),
                                ),
                            ],
                        )
                        .small()
                        .w(CONTROL_WIDTH)
                        .aria_label(assets::t("settings.externalEditor"))
                        .changed()
                    {
                        self.setting("externalEditor", json!(editor));
                    }
                },
            );
            row_divider(ui);
            let mut minutes = self.product.settings["idleReleaseMinutes"]
                .as_u64()
                .unwrap_or(30) as u32;
            row(
                ui,
                "settings.idleRelease",
                Some("settings.idleReleaseHint"),
                |ui| {
                    let label = assets::t("settings.idleRelease");
                    if number_control(ui, &mut minutes, 0..=1440, None, &label) {
                        self.setting("idleReleaseMinutes", json!(minutes));
                    }
                },
            );
        });
        sub_title(ui, assets::t("settings.background"), false);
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

                let hint = Some("settings.launchAtLoginHint");
                if switch_row(ui, "settings.launchAtLogin", hint, &mut enabled) {
                    match crate::autostart::set_enabled(enabled) {
                        Ok(now) => self.product.autostart = Some(now),
                        Err(error) => self.report(error),
                    }
                }
                row_divider(ui);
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
        sub_title(ui, assets::t("settings.usageLimits"), false);
        group(ui, |ui| {
            let mut mode = if self.product.prefs["composerShowLimits"] == false {
                "off"
            } else if self.product.prefs["usageDisplay"] == "used" {
                "used"
            } else {
                "remaining"
            };
            row(
                ui,
                "settings.composerShowLimits",
                Some("settings.composerShowLimitsHint"),
                |ui| {
                    if choice_strip(ui, |ui| {
                        ui.segmented(&mut mode)
                            .w_fill()
                            .inset(2.)
                            .aria_label(assets::t("settings.composerShowLimits"))
                            .children(|group| {
                                for id in ["off", "remaining", "used"] {
                                    group.item(
                                        id,
                                        caption(&format!("settings.usageDisplay.{id}"))
                                            .trim_end_matches('%')
                                            .trim_end()
                                            .to_owned(),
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
            row_divider(ui);
            self.bool_pref(
                ui,
                "composerShowContext",
                "settings.composerShowContext",
                true,
            );
        });
        sub_title(ui, assets::t("settings.sidebarHistory"), false);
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
            row_divider(ui);
            self.activity_window(ui);
            row_divider(ui);
            self.bool_pref(
                ui,
                "hideDisabledAgentHistory",
                "settings.hideDisabledHistory",
                true,
            );
        });
        sub_title(ui, assets::t("settings.permissions"), false);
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
                row_divider(ui);
                self.ssh_background_setting(ui);
            }
        });
        self.theme_gallery(ui);
        group(ui, |ui| {
            self.bool_pref(ui, "paperGrain", "settings.paperGrain", false);
        });
        sub_title(ui, assets::t("settings.readingLayout"), false);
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
            row_divider(ui);
            self.font_size_control(ui);
            row_divider(ui);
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
            row_divider(ui);
            self.ui_zoom_control(ui);
        });
        sub_title(ui, assets::t("settings.typographyCode"), false);
        group(ui, |ui| {
            #[cfg(windows)]
            {
                let mut picker = std::mem::take(&mut self.product.font_picker);
                picker.poll(ui);
                for (key, label) in [
                    ("fontSans", "settings.interfaceFont"),
                    ("fontMono", "settings.codeFont"),
                ] {
                    row(ui, label, Some(&format!("{label}Hint")), |ui| {
                        ui.column().gap(4).items_end().children(|ui| {
                            if let Some(value) =
                                picker.control(ui, &self.product.prefs, key, key == "fontMono")
                            {
                                self.pref(key, json!(value));
                            }
                        });
                    });
                    row_divider(ui);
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
        let background = crate::appearance::ssh_background(&self.product.prefs);
        let mut color = cpui::Color::hex(background);
        // The picker shows the hex code and edits it in its panel, so no second field repeats it.
        row(ui, "ssh.background", None, |ui| {
            ui.row()
                .gap(8)
                .flex_wrap()
                .justify_end()
                .items_center()
                .children(|ui| {
                    if ui
                        .color_picker(&mut color)
                        .aria_label(assets::t("ssh.background"))
                        .changed()
                    {
                        self.pref("sshBackground", json!(crate::colors::string(color)));
                    }
                    if ui
                        .button(assets::t("ssh.followTheme"))
                        .small()
                        .outline()
                        .disabled(self.product.prefs["sshBackground"].is_null())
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
                            caption(&format!("settings.notificationsMode.{mode}")),
                        )
                    })
                    .collect();
                row(
                    ui,
                    "settings.notificationsMode",
                    Some("settings.notificationsHint"),
                    |ui| {
                        if ui
                            .select(&mut mode, &modes)
                            .small()
                            .w(160)
                            .aria_label(assets::t("settings.notificationsMode"))
                            .changed()
                        {
                            value["mode"] = json!(mode);
                        }
                    },
                );
                if value["mode"] != "off" {
                    row_divider(ui);
                    let mut enabled = value["backgroundOnly"].as_bool().unwrap_or(true);
                    let label = "settings.notificationsBackgroundOnly";
                    let hint = Some("settings.notificationsBackgroundOnlyHint");
                    if switch_row(ui, label, hint, &mut enabled) {
                        value["backgroundOnly"] = json!(enabled);
                    }
                }
            });
            if value["mode"] != "off" {
                sub_title(ui, assets::t("settings.notificationsEvents"), false);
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
                            row_divider(ui);
                        }
                        let mut enabled = value[key].as_bool().unwrap_or(true);
                        if switch_row(ui, label, None, &mut enabled) {
                            value[key] = json!(enabled);
                        }
                    }
                });
            }
            sub_title(ui, assets::t("settings.notificationsBadgeGroup"), false);
            group(ui, |ui| {
                let label = "settings.notificationsBadge";
                let mut enabled = value["badgeEnabled"].as_bool().unwrap_or(true);
                let hint = Some("settings.notificationsBadgeHint");
                if switch_row(ui, label, hint, &mut enabled) {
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
                    row_divider(ui);
                    let mut selected = value[key].as_str().unwrap_or(choices[0]).to_owned();
                    row(ui, label, None, |ui| {
                        if choice_strip(ui, |ui| {
                            ui.segmented(&mut selected)
                                .w_fill()
                                .inset(2.)
                                .aria_label(caption(label))
                                .children(|group| {
                                    for choice in choices {
                                        group.item(
                                            choice.to_owned(),
                                            caption(&format!("{label}.{choice}")),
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

        sub_title(ui, assets::t("voice.models"), true);
        group(ui, |ui| {
            if status["mode"] == "endpoint" {
                row_with(
                    ui,
                    |ui| {
                        ui.text(assets::t("voice.endpointActive"))
                            .muted()
                            .line_height(20)
                            .w_fill();
                    },
                    None,
                    |_| {},
                );
                row_divider(ui);
            }
            let models = status["models"].as_array().cloned().unwrap_or_default();
            for (index, model) in models.iter().enumerate() {
                if index > 0 {
                    row_divider(ui);
                }
                let id = model["id"].as_str().unwrap_or("");
                let installed = model["installed"] == true;
                let active = model["active"] == true;
                let name = caption(&format!("voice.model.{id}"));
                let name = if name.starts_with("voice.model.") {
                    model["name"].as_str().unwrap_or("").to_owned()
                } else {
                    name
                };
                let description = caption(&format!("voice.model.{id}.desc"));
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
                let size = caption(if installed {
                    "voice.diskUsage"
                } else {
                    "voice.downloadSize"
                })
                .replace("{size}", &size);
                let hint = format!("{description} · {size}");
                ui.key(id, |ui| {
                    row_layout(
                        ui,
                        false,
                        Some("mic"),
                        |ui| {
                            ui.row()
                                .w_fill()
                                .gap(8)
                                .flex_wrap()
                                .items_center()
                                .children(|ui| {
                                    ui.text(&name)
                                        .font_medium()
                                        .line_height(20)
                                        .truncate()
                                        .tooltip(&name);
                                    let badge = caption(if active && installed {
                                        "voice.active"
                                    } else if installed {
                                        "voice.installed"
                                    } else {
                                        "voice.notInstalled"
                                    });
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
                                            .button(assets::t("voice.use"))
                                            .outline()
                                            .small()
                                            .disabled(installing)
                                            .clicked()
                                    {
                                        voice["modelId"] = model["id"].clone();
                                    }
                                    #[cfg(windows)]
                                    if ui.row().disabled(installing).children(|ui| {
                                        danger_outline(ui, assets::t("voice.uninstall"))
                                    }) {
                                        self.voice_model(id, false);
                                    }
                                } else {
                                    #[cfg(windows)]
                                    if ui
                                        .button(assets::t("voice.download"))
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
                row_divider(ui);
                ui.column().w_fill().px(16).py(12).gap(6).children(|ui| {
                    if total > 0 {
                        ui.progress((done as f64 / total as f64).clamp(0., 1.))
                            .w_fill();
                    }
                    ui.text(format!(
                        "{} · {} / {} MB",
                        assets::t("voice.installing"),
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
                row_divider(ui);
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
        sub_title(ui, assets::t("voice.recognition"), false);
        group(ui, |ui| {
            if status["languageHint"] == true {
                let mut language = voice["language"].as_str().unwrap_or("").to_owned();
                let languages = [
                    ("".to_owned(), assets::t("voice.languageAuto").to_owned()),
                    ("zh".into(), "中文".into()),
                    ("en".into(), "English".into()),
                    ("ja".into(), "日本語".into()),
                    ("ko".into(), "한국어".into()),
                    ("yue".into(), "粵語".into()),
                ];
                row(ui, "voice.language", None, |ui| {
                    if ui
                        .select(&mut language, &languages)
                        .small()
                        .w(CONTROL_WIDTH)
                        .aria_label(assets::t("voice.language"))
                        .changed()
                    {
                        voice["language"] = voice_optional(&language, false).unwrap();
                    }
                });
                row_divider(ui);
            }
            for (index, (key, label, default)) in [
                ("developerTerms", "voice.developerTerms", true),
                ("removeFillers", "voice.removeFillers", false),
            ]
            .into_iter()
            .enumerate()
            {
                if index > 0 {
                    row_divider(ui);
                }
                let mut value = voice[key].as_bool().unwrap_or(default);
                if switch_row(ui, label, Some(&format!("{label}Hint")), &mut value) {
                    voice[key] = json!(value);
                }
            }
        });
        sub_title(ui, assets::t("voice.terms"), false);
        group(ui, |ui| {
            let hint = assets::t("voice.termsHint");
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
                    .aria_label(assets::t("voice.terms"))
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
            sub_title(ui, &caption(heading), false);
            group(ui, |ui| {
                for (index, (key, label, multiline)) in fields.into_iter().enumerate() {
                    if index > 0 {
                        row_divider(ui);
                    }
                    let name = caption(label);
                    let hint_key = format!("voice.{key}Hint");
                    let hint = caption(&hint_key);
                    let hint = (hint != hint_key).then_some(hint);
                    let placeholder = match key {
                        "cleanupUrl" => "http://127.0.0.1:11434/v1/chat/completions".to_owned(),
                        "cleanupModel" => "qwen2.5:3b".to_owned(),
                        "cleanupInstructions" => {
                            assets::t("voice.cleanupInstructionsPlaceholder").to_owned()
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
                    let label = assets::t("settings.remoteActive");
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
                                ui.text(assets::t("settings.lanActiveHint"))
                                    .text_size(12.)
                                    .line_height(16)
                                    .text_color(warning)
                                    .w_fill();
                            }
                        },
                        None,
                        |ui| {
                            if ui
                                .button(assets::t("settings.remoteStop"))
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
                        "settings.tailscale",
                        Some("settings.remoteEnableHint"),
                        |ui| {
                            if ui
                                .button(assets::t("settings.tailscaleServe"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                request = Some(json!({"enabled":true,"tailscaleServe":true}));
                            }
                        },
                    );
                    row_divider(ui);
                    row(ui, "settings.lan", Some("settings.lanHint"), |ui| {
                        if ui
                            .button(assets::t("settings.remoteStart"))
                            .outline()
                            .small()
                            .clicked()
                        {
                            request = Some(json!({"enabled":true,"lan":true}));
                        }
                    });
                    row_divider(ui);
                    let name = assets::t("settings.remoteProxy");
                    let port = remote["port"].as_u64().unwrap_or(4180);
                    let hint = assets::t("settings.remoteProxyTarget")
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
                                .aria_label(assets::t("settings.remoteProxyUrl"))
                                .w_fill()
                                .submitted();
                            let start = ui
                                .button(assets::t("settings.remoteStart"))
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
                    let text = assets::t("settings.remoteResumeFailed").replace("{error}", error);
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
            sub_title(ui, assets::t("settings.pairDevice"), false);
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
                            ui.text(assets::t("settings.pairDevice"))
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
                                    .button(assets::t("settings.remoteCopyLink"))
                                    .outline()
                                    .small()
                                    .clicked()
                            {
                                ui.copy_text(url);
                            }
                            pair = ui
                                .button(caption(if code.is_some() {
                                    "settings.newCode"
                                } else {
                                    "settings.pairDevice"
                                }))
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
        sub_title(ui, assets::t("settings.devices"), false);
        let devices = remote["devices"].as_array().cloned().unwrap_or_default();
        let mut revoke = None;
        group(ui, |ui| {
            if devices.is_empty() {
                row_with(
                    ui,
                    |ui| {
                        ui.text(assets::t("settings.noDevices"))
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
                    row_divider(ui);
                }
                let name = device["name"].as_str().unwrap_or("").to_owned();
                ui.key(device["id"].as_str().unwrap_or(""), |ui| {
                    row_layout(
                        ui,
                        false,
                        Some("monitor"),
                        |ui| {
                            ui.text(&name).font_medium().line_height(20).w_fill();
                        },
                        None,
                        |ui| {
                            if danger_outline(ui, assets::t("settings.revoke")) {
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
                format!("{} · {name}", assets::t("settings.revoke")),
            ));
        }
    }
    fn about_settings(&mut self, ui: &mut Ui<'_>) {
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
        let status = update_status(&update, &self.product.prefs, busy);
        let app = self.product.app_info.clone();
        group(ui, |ui| {
            ui.row()
                .w_fill()
                .px(16)
                .py(16)
                .gap(12)
                .items_center()
                .children(|ui| {
                    assets::arco_mark(ui, 32.);
                    ui.text("Arco").text_size(19.).font_semibold().w_fill();
                    let version = app
                        .as_ref()
                        .map(|app| app.version.as_str())
                        .unwrap_or(env!("CARGO_PKG_VERSION"));
                    ui.text(format!("{}  {version}", assets::t("settings.version")))
                        .text_sm()
                        .muted()
                        .selectable();
                });
            row_divider(ui);
            let title = assets::t("update.title");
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
                                .button(caption(if checking {
                                    "update.checking"
                                } else {
                                    "update.check"
                                }))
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
                                    .button(caption(if auto {
                                        "update.installRestart"
                                    } else {
                                        "update.downloadPage"
                                    }))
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
                row_divider(ui);
                ui.column().w_fill().px(16).py(12).gap(8).children(|ui| {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.text(
                            assets::t("update.whatsNew")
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
                                ui.button(assets::t("update.viewRelease"))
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
        });
        if let Some(app) = &app {
            group(ui, |ui| {
                row(ui, "settings.dataDir", None, |ui| {
                    ui.text(&app.data_dir)
                        .mono()
                        .text_size(12.)
                        .muted()
                        .truncate()
                        .text_align(cpui::Align::End)
                        .w_fill()
                        .tooltip(&app.data_dir);
                });
                row_divider(ui);
                row(ui, "settings.host", None, |ui| {
                    value_text(ui, &format!("{} · {}", app.hostname, app.platform));
                });
                row_divider(ui);
                row(ui, "settings.protocol", None, |ui| {
                    value_text(ui, &format!("v{}", app.protocol_version));
                });
            });
        }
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
