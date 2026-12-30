use crate::{Conversation, assets};
use cpui::Ui;
use serde_json::{Value, json};
#[cfg(all(test, windows))]
mod account_tests;
pub(crate) mod agents;
#[cfg(test)]
#[path = "settings_gallery_tests.rs"]
mod gallery_tests;
pub(crate) mod harnesses;
mod item;
pub(crate) mod mcp;
#[path = "theme_gallery.rs"]
mod theme_gallery;
pub(crate) use theme_gallery::PreviewCache;

fn remote_url(status: &Value) -> Option<&str> {
    status["externalUrl"]
        .as_str()
        .or_else(|| status["tailscale"]["serveUrl"].as_str())
        .or_else(|| status["lanUrl"].as_str())
}

/// Width of every select and number field in a settings row, so that their edges line up.
pub(crate) const CONTROL_WIDTH: f32 = 160.;

// Route, localization key, and the glyph shared by navigation and detail.
const CATEGORIES: [(&str, &str, &str, u32); 10] = [
    ("general", "settings.general", "settings", 0x687687),
    ("threads", "settings.threads", "message-square", 0x16a464),
    ("appearance", "settings.appearance", "palette", 0x7561df),
    ("notifications", "settings.notifications", "bell", 0xe34655),
    ("agents", "settings.agents", "bot", 0x237ce6),
    ("harnesses", "harness.title", "square-terminal", 0x4b5bd6),
    ("mcp", "MCP", "plug", 0x087f78),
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
    // The form already owns this measurement. Asking a newly mounted row for
    // its width schedules another pass even when the 192 px cap never changes.
    let width = content_width(ui, 34.).clamp(0., 192.);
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

fn hint_key(label: &str) -> Option<&'static str> {
    use std::{collections::HashMap, sync::OnceLock};
    static HINTS: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    HINTS
        .get_or_init(|| {
            assets::product()["locales"]["en"]
                .as_object()
                .unwrap()
                .keys()
                .filter_map(|key| key.strip_suffix("Hint").map(|label| (label, key.as_str())))
                .collect()
        })
        .get(label)
        .copied()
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
        "settings.language" | "voice.language" | "links.confirm" => "globe",
        "settings.externalEditor" | "voice.developerTerms" => "code",
        "links.mode" => "external-link",
        "links.sites" => "history",
        "voice.removeFillers" => "sparkles",
        "settings.idleRelease" | "settings.activityWindow" => "history",
        "settings.keepRunning"
        | "settings.notificationsBackgroundOnly"
        | "settings.childSessions" => "layers",
        "settings.childWorking" => "bot",
        "settings.childWakes" => "bell",
        "settings.childOpen" => "archive",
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

#[path = "settings/tests.rs"]
#[cfg(test)]
mod tests;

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
                let percent = (downloaded * 100).checked_div(total).unwrap_or(0).min(100);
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

#[path = "settings/voice_tests.rs"]
#[cfg(test)]
mod voice_tests;

#[path = "settings/about.rs"]
mod about;
pub(crate) use about::ReleaseNotes;
#[path = "settings/controls.rs"]
mod controls;
#[path = "settings/general.rs"]
mod general;
#[path = "settings/navigation.rs"]
mod navigation;
#[path = "settings/notifications.rs"]
mod notifications;
#[path = "settings/remote.rs"]
mod remote;
#[path = "settings/voice.rs"]
mod voice;
