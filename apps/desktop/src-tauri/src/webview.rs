mod autostart;
mod core;
mod desktop_state;
#[cfg(test)]
use desktop_state::instance_tag;
use desktop_state::{instance_title, normalize_desktop_lang, side_by_side_tag, tray_labels};
mod host_runtime {
    pub use tauri::{Url, async_runtime::spawn};
}
mod fonts;
#[cfg(target_os = "windows")]
mod ssh_terminal;
mod updater;
#[cfg(target_os = "windows")]
mod webview_memory;

use std::error::Error;
#[cfg(test)]
use std::ffi::OsStr;
#[cfg(not(target_os = "macos"))]
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use arco_core::{Core, WindowTheme};
#[cfg(any(target_os = "windows", test))]
use tauri::image::Image;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::NewWindowResponse;
use tauri::window::Color;
use tauri::{
    AppHandle, Manager, RunEvent, Theme, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent, Wry,
};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::broadcast::error::RecvError;

use crate::core::{CoreHandle, ShutdownHandle};

const MAIN_WINDOW: &str = "main";

pub(crate) struct CoreShutdown(pub(crate) Mutex<Option<ShutdownHandle>>);

struct LocalOrigin(String);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn require_local_window(window: &WebviewWindow) -> std::result::Result<(), String> {
    let url = window.url().map_err(|error| error.to_string())?;
    let allowed = window.try_state::<LocalOrigin>();
    if window.label() != MAIN_WINDOW
        || !allowed.is_some_and(|origin| origin.0 == url.origin().ascii_serialization())
    {
        return Err("Only available in the local Arco window".into());
    }
    Ok(())
}

#[tauri::command]
async fn list_font_families(window: WebviewWindow) -> std::result::Result<Vec<String>, String> {
    require_local_window(&window)?;
    tauri::async_runtime::spawn_blocking(fonts::family_names)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn launch_at_login(window: WebviewWindow) -> std::result::Result<bool, String> {
    require_local_window(&window)?;
    tauri::async_runtime::spawn_blocking(autostart::is_enabled)
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn set_launch_at_login(
    window: WebviewWindow,
    enabled: bool,
) -> std::result::Result<bool, String> {
    require_local_window(&window)?;
    tauri::async_runtime::spawn_blocking(move || autostart::set_enabled(enabled))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() -> Result<()> {
    let tag = side_by_side_tag();
    let mut builder = tauri::Builder::default();
    if tag.is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args.iter().any(|arg| arg == autostart::LOGIN_ARG) {
                show_main_window(app);
            }
        }));
    }
    let app = builder
        .invoke_handler(tauri::generate_handler![
            list_font_families,
            launch_at_login,
            set_launch_at_login,
            #[cfg(target_os = "windows")]
            ssh_terminal::ssh_terminal
        ])
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin({
            let mut updater = tauri_plugin_updater::Builder::new();
            if let Some(pubkey) = option_env!("ARCO_UPDATER_PUBKEY")
                .map(str::trim)
                .filter(|key| !key.is_empty())
            {
                updater = updater.pubkey(pubkey);
            }
            updater.build()
        })
        .setup(move |app| setup_desktop(app, tag.as_deref()))
        .build(tauri::generate_context!())?;
    app.run(handle_app_event);
    Ok(())
}

fn handle_app_event(app: &AppHandle, event: RunEvent) {
    match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } => show_main_window(app),
        RunEvent::ExitRequested { api, code, .. } => {
            #[cfg(target_os = "windows")]
            app.state::<ssh_terminal::Terminal>().reset(true);
            if let Some(state) = app.try_state::<CoreShutdown>()
                && let Some(shutdown) = state.0.lock().unwrap().take()
            {
                api.prevent_exit();
                let exit_app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(3), shutdown.stop()).await;
                    exit_app.exit(code.unwrap_or(0));
                });
            }
        }
        _ => {}
    }
}

fn setup_desktop(app: &mut tauri::App<Wry>, tag: Option<&str>) -> Result<()> {
    #[cfg(target_os = "windows")]
    app.manage(ssh_terminal::Terminal::default());

    let handle_app = app.handle().clone();
    let core = tauri::async_runtime::block_on(crate::core::start());
    let (language_rx, lang) = match core {
        Ok(mut handle) => {
            if let Some(core_arc) = handle.embedded_core.upgrade() {
                core_arc.set_updater(Arc::new(crate::updater::DesktopUpdater::new(
                    handle_app.clone(),
                    Arc::downgrade(&core_arc),
                )));
            }
            app.manage(CoreShutdown(Mutex::new(handle.shutdown.take())));
            let language_rx = handle.language_rx.clone();
            let initial_lang = language_rx.as_ref().and_then(|rx| rx.borrow().clone());
            let lang = resolve_desktop_lang(initial_lang.as_deref());
            core_window(&handle_app, handle, tag)?;
            (language_rx, lang)
        }
        Err(err) => {
            let saved_lang = saved_desktop_lang(&handle_app);
            let explicit = explicit_desktop_lang(saved_lang.as_deref());
            let lang = resolve_desktop_lang(saved_lang.as_deref());
            error_window(&handle_app, &format!("{err:#}"), tag, explicit, lang)?;
            (None, lang)
        }
    };
    let (open_item, quit_item) = build_tray(&handle_app, tag, lang)?;
    if let Some(mut language_rx) = language_rx {
        let tag = tag.map(str::to_owned);
        tauri::async_runtime::spawn(async move {
            while language_rx.changed().await.is_ok() {
                let pref = language_rx.borrow_and_update().clone();
                let lang = resolve_desktop_lang(pref.as_deref());
                let (open_text, quit_text) = tray_labels(lang, tag.as_deref());
                let _ = open_item.set_text(open_text);
                let _ = quit_item.set_text(quit_text);
            }
        });
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn allow_loopback_microphone(window: &WebviewWindow, allowed_origin: String) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION,
        COREWEBVIEW2_PERMISSION_STATE_ALLOW,
    };
    use webview2_com::{PermissionRequestedEventHandler, take_pwstr};
    use windows_core::PWSTR;

    let _ = window.with_webview(move |webview| unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else {
            return;
        };
        let mut token = 0i64;
        let handler = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
            if args.PermissionKind(&mut kind).is_ok()
                && kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
            {
                let mut raw_uri = PWSTR::null();
                if args.Uri(&mut raw_uri).is_ok() {
                    let uri = take_pwstr(raw_uri);
                    if Url::parse(&uri)
                        .is_ok_and(|parsed| parsed.origin().ascii_serialization() == allowed_origin)
                    {
                        let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW);
                    }
                }
            }
            Ok(())
        }));
        let _ = core.add_PermissionRequested(&handler, &mut token);
    });
}

#[cfg(target_os = "windows")]
fn watch_window_maximized(window: &WebviewWindow) {
    let maximized = AtomicBool::new(false);
    let target = window.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Resized(_) | WindowEvent::Moved(_)) {
            let current = target.is_maximized().unwrap_or(false);
            if maximized.swap(current, Ordering::Relaxed) != current {
                let _ = target.eval(format!(
                    r#"if (window.__ARCO_DESKTOP__) {{ window.__ARCO_DESKTOP__.maximized = {current}; }}
window.dispatchEvent(new CustomEvent("arco:window-state", {{ detail: {{ maximized: {current} }} }}));"#
                ));
            }
        }
    });
}

fn explicit_desktop_lang(pref: Option<&str>) -> Option<&'static str> {
    pref.filter(|value| !value.trim().eq_ignore_ascii_case("system"))
        .and_then(normalize_desktop_lang)
}

fn saved_desktop_lang(app: &AppHandle) -> Option<String> {
    let root = std::env::var_os("ARCO_HOME")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| app.path().home_dir().ok().map(|home| home.join(".arco")))?;
    let bytes = std::fs::read(root.join("state.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get("prefs")
        .and_then(|prefs| prefs.get("local"))
        .and_then(|local| local.get("language"))
        .and_then(|lang| lang.as_str())
        .map(str::to_owned)
}

fn resolve_desktop_lang(pref: Option<&str>) -> &'static str {
    explicit_desktop_lang(pref).unwrap_or_else(system_lang)
}

#[cfg(target_os = "windows")]
fn system_lang() -> &'static str {
    const MUI_LANGUAGE_NAME: u32 = 0x08;
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(
            dw_flags: u32,
            pul_num_languages: *mut u32,
            pwsz_languages_buffer: *mut u16,
            pcch_languages_buffer: *mut u32,
        ) -> i32;
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }
    let mut num_languages = 0u32;
    let mut cch_buffer = 0u32;
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut num_languages,
            std::ptr::null_mut(),
            &mut cch_buffer,
        )
    } != 0
        && cch_buffer > 0
    {
        let mut buf = vec![0u16; cch_buffer as usize];
        if unsafe {
            GetUserPreferredUILanguages(
                MUI_LANGUAGE_NAME,
                &mut num_languages,
                buf.as_mut_ptr(),
                &mut cch_buffer,
            )
        } != 0
        {
            for entry in buf.split(|&ch| ch == 0) {
                if entry.is_empty() {
                    continue;
                }
                let locale = String::from_utf16_lossy(entry);
                if let Some(matched) = normalize_desktop_lang(&locale) {
                    return matched;
                }
            }
        }
    }
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len > 1 {
        let locale = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
        if let Some(matched) = normalize_desktop_lang(&locale) {
            return matched;
        }
    }
    "en"
}
#[cfg(not(target_os = "windows"))]
fn system_lang() -> &'static str {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key)
            && !value.is_empty()
        {
            return normalize_desktop_lang(&value).unwrap_or("en");
        }
    }
    "en"
}

fn update_window_badge(window: &WebviewWindow, count: u32) {
    #[cfg(target_os = "windows")]
    {
        let _ = window.set_overlay_icon(render_badge_icon(count));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window.set_badge_count((count > 0).then(|| i64::from(count)));
    }
}

#[cfg(any(target_os = "windows", test))]
fn render_badge_icon(count: u32) -> Option<Image<'static>> {
    if count == 0 {
        return None;
    }
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let center = (SIZE as f32 - 1.0) / 2.0;
    let radius = 14.5_f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius + 0.5 {
                let alpha = (radius + 0.5 - dist).clamp(0.0, 1.0);
                let border = dist > radius - 1.0;
                let (r, g, b) = if border { (164, 34, 40) } else { (229, 72, 77) };
                let idx = (y * SIZE + x) * 4;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = (alpha * 255.0).round() as u8;
            }
        }
    }
    let paint = |rgba: &mut [u8], px: usize, py: usize| {
        if px < SIZE && py < SIZE {
            let idx = (py * SIZE + px) * 4;
            rgba[idx] = 255;
            rgba[idx + 1] = 255;
            rgba[idx + 2] = 255;
            rgba[idx + 3] = 255;
        }
    };
    let draw_glyph = |rgba: &mut [u8], ch: char, ox: usize, oy: usize| {
        let rows = digit_rows(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            paint(rgba, ox + rx * 2 + dx, oy + ry * 2 + dy);
                        }
                    }
                }
            }
        }
    };
    if count > 9 {
        draw_glyph(&mut rgba, '9', 6, 9);
        draw_glyph(&mut rgba, '+', 17, 9);
    } else {
        let ch = char::from_digit(count, 10).unwrap_or('9');
        draw_glyph(&mut rgba, ch, 11, 9);
    }
    Some(Image::new_owned(rgba, SIZE as u32, SIZE as u32))
}

#[cfg(any(target_os = "windows", test))]
fn digit_rows(ch: char) -> [u8; 7] {
    match ch {
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        _ => [0; 7],
    }
}

fn build_tray(
    app: &AppHandle,
    tag: Option<&str>,
    lang: &str,
) -> Result<(MenuItem<Wry>, MenuItem<Wry>)> {
    let (open_text, quit_text) = tray_labels(lang, tag);
    let open = MenuItemBuilder::with_id("open", open_text).build(app)?;
    let quit = MenuItemBuilder::with_id("quit", quit_text).build(app)?;
    let menu = MenuBuilder::new(app).items(&[&open, &quit]).build()?;

    let mut builder = TrayIconBuilder::with_id("tray")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok((open, quit))
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        #[cfg(target_os = "windows")]
        webview_memory::set_background(&window, false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn open_external(app: &AppHandle, url: &Url) {
    if matches!(url.scheme(), "javascript" | "data" | "vbscript" | "file") {
        return;
    }
    let _ = app.opener().open_url(url.as_str(), None::<&str>);
}

#[path = "webview/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "webview/windows.rs"]
mod windows;
use windows::*;
