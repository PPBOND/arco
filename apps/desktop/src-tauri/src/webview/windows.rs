use super::*;

pub(super) fn core_window(
    app: &AppHandle,
    mut handle: CoreHandle,
    tag: Option<&str>,
) -> Result<WebviewWindow> {
    let url = Url::parse(&handle.url)?;
    let origin = url.origin();
    if url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost")) {
        app.manage(LocalOrigin(origin.ascii_serialization()));
    }
    #[cfg(target_os = "windows")]
    let allowed_mic_origin = origin.ascii_serialization();
    let initial_theme = handle
        .theme_rx
        .as_mut()
        .map(|theme| theme.borrow_and_update().clone())
        .unwrap_or_default();
    let (builder, platform, chrome) = themed_window(app, url, tag, &initial_theme);

    let embedded_core = handle.embedded_core.strong_count() > 0;
    #[cfg(target_os = "windows")]
    let builder = builder.on_page_load(|window, payload| {
        if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
            window.state::<ssh_terminal::Terminal>().reset(false);
        }
    });
    let window = builder
        .initialization_script(format!(
            r#"window.__ARCO_DESKTOP__ = {{ platform: "{platform}", chrome: "{chrome}", maximized: false, embeddedCore: {embedded_core} }};"#
        ))
        .on_navigation({
            let app = app.clone();
            let origin = origin.clone();
            move |target| {
                if target.origin() == origin || target.as_str() == "about:blank" {
                    return true;
                }
                open_external(&app, target);
                false
            }
        })
        .on_new_window({
            let app = app.clone();
            move |target, _features| {
                if target.origin() != origin {
                    open_external(&app, &target);
                }
                NewWindowResponse::Deny
            }
        })
        .build()?;
    watch_window_close(&window, handle.embedded_core.clone());
    #[cfg(target_os = "windows")]
    watch_windows_services(app, &window, allowed_mic_origin);
    watch_appearance(&window, &mut handle);
    watch_notifications(app, handle);
    Ok(window)
}

#[cfg(target_os = "windows")]
fn watch_windows_services(app: &AppHandle, window: &WebviewWindow, allowed_mic_origin: String) {
    let app = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            app.state::<ssh_terminal::Terminal>().reset(true);
        }
    });
    watch_window_maximized(window);
    allow_loopback_microphone(window, allowed_mic_origin);
    webview_memory::install(window);
}

fn themed_window<'a>(
    app: &'a AppHandle,
    url: Url,
    tag: Option<&str>,
    initial_theme: &WindowTheme,
) -> (
    WebviewWindowBuilder<'a, Wry, AppHandle>,
    &'static str,
    &'static str,
) {
    let builder = window_builder(app, WebviewUrl::External(url), tag)
        .visible(!autostart::launched_at_login())
        .theme(native_theme(initial_theme.theme.as_deref()));
    let builder = if let Some(background) = window_background(initial_theme) {
        builder.background_color(background)
    } else {
        builder
    };
    #[cfg(target_os = "windows")]
    let (builder, platform, chrome) = (
        builder.decorations(false).shadow(true).transparent(false),
        "windows",
        "custom",
    );
    #[cfg(target_os = "macos")]
    let (builder, platform, chrome) = (
        builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true),
        "macos",
        "overlay",
    );
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let (platform, chrome) = (std::env::consts::OS, "native");
    (builder, platform, chrome)
}

fn watch_appearance(window: &WebviewWindow, handle: &mut CoreHandle) {
    if let Some(mut theme) = handle.theme_rx.take() {
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            while theme.changed().await.is_ok() {
                let (mapped, background) = {
                    let theme = theme.borrow_and_update();
                    (
                        native_theme(theme.theme.as_deref()),
                        window_background(&theme),
                    )
                };
                let _ = window.set_theme(mapped);
                let _ = window.set_background_color(background);
            }
        });
    }
    if let Some(mut badge) = handle.badge_rx.take() {
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            while badge.changed().await.is_ok() {
                let count = *badge.borrow_and_update();
                update_window_badge(&window, count);
            }
        });
    }
}

fn watch_notifications(app: &AppHandle, handle: CoreHandle) {
    if let Some(mut notifications) = handle.notify_rx {
        let app_for_action = app.clone();
        let core_for_action = handle.embedded_core;
        let _ = app.notification().on_action(move |performed| {
            show_main_window(&app_for_action);
            if let Some(thread_id) = performed
                .notification()
                .and_then(|data| data.extra().get("threadId"))
                .and_then(|value| value.as_str())
                && let Some(core) = core_for_action.upgrade()
            {
                core.emit_navigate(thread_id.to_owned());
            }
        });
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                match notifications.recv().await {
                    Ok(params) => {
                        let mut builder = app
                            .notification()
                            .builder()
                            .title(params.title)
                            .body(params.body);
                        if let Some(thread_id) = params.thread_id {
                            builder = builder.extra("threadId", thread_id);
                        }
                        if let Err(error) = builder.show() {
                            eprintln!("Could not show desktop notification: {error}");
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }
}

pub(super) fn parse_hex_color(hex: &str) -> Option<Color> {
    let hex = hex.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let [_, red, green, blue] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some(Color(red, green, blue, 255))
}

pub(super) fn window_background(theme: &WindowTheme) -> Option<Color> {
    theme
        .background
        .as_deref()
        .and_then(parse_hex_color)
        .or(match theme.theme.as_deref() {
            Some("dark") => Some(Color(10, 10, 10, 255)),
            Some("light") => Some(Color(252, 252, 252, 255)),
            _ => None,
        })
}

pub(super) fn native_theme(pref: Option<&str>) -> Option<Theme> {
    match pref {
        Some("dark") => Some(Theme::Dark),
        Some("light") => Some(Theme::Light),
        _ => None,
    }
}

pub(super) fn error_window(
    app: &AppHandle,
    message: &str,
    tag: Option<&str>,
    explicit_lang: Option<&str>,
    fallback_lang: &str,
) -> Result<WebviewWindow> {
    let script = format!(
        "window.__ARCO_ERROR__ = {}; window.__ARCO_LANG__ = {}; window.__ARCO_FALLBACK_LANG__ = {};",
        serde_json::to_string(message)?,
        serde_json::to_string(&explicit_lang)?,
        serde_json::to_string(fallback_lang)?,
    );
    let window = window_builder(app, WebviewUrl::App("error.html".into()), tag)
        .initialization_script(script)
        .build()?;
    Ok(window)
}

pub(super) fn window_builder<'app>(
    app: &'app AppHandle,
    url: WebviewUrl,
    tag: Option<&str>,
) -> WebviewWindowBuilder<'app, Wry, AppHandle> {
    let builder = WebviewWindowBuilder::new(app, MAIN_WINDOW, url)
        .title(instance_title("Arco", tag))
        .inner_size(1280.0, 820.0)
        .min_inner_size(900.0, 600.0)
        .center();
    #[cfg(target_os = "macos")]
    {
        builder.incognito(true)
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(dir) = arco_home(app) {
            let data = match tag {
                Some(tag) => dir.join("webview-instances").join(tag),
                None => dir.join("webview"),
            };
            return builder.data_directory(data);
        }
        builder
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn arco_home(app: &AppHandle) -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ARCO_HOME")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    app.path().home_dir().ok().map(|home| home.join(".arco"))
}

pub(super) fn watch_window_close(window: &WebviewWindow, core: Weak<Core>) {
    let w = window.clone();
    window.clone().on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event
            && core.upgrade().is_some_and(|core| core.home.close_to_tray())
        {
            api.prevent_close();
            if w.hide().is_ok() {
                #[cfg(target_os = "windows")]
                webview_memory::set_background(&w, true);
            }
        }
    });
}
