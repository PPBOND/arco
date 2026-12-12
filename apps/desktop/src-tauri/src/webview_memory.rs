use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use tauri::{Manager, WebviewWindow, WindowEvent};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED},
    UI::WindowsAndMessaging::{IsIconic, IsWindowVisible},
};
use windows_core::Interface;

const BACKGROUND_DELAY: Duration = Duration::from_secs(8);

#[derive(Default)]
struct WindowMemory {
    background: AtomicBool,
    generation: AtomicU64,
}

pub(super) fn install(window: &WebviewWindow) {
    window.manage(Arc::new(WindowMemory::default()));
    if let Ok(hwnd) = window.hwnd() {
        // Avoid the compositor's window transition on software-rendered Windows desktops.
        let disabled = 1i32;
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(hwnd.0),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&disabled as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
    observe(window);
    let target = window.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(true)) {
            observe(&target);
        }
    });
}

fn observe(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        let hwnd = HWND(hwnd.0);
        let background = unsafe { IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() };
        set_background(window, background);
    }
}

pub(super) fn set_background(window: &WebviewWindow, background: bool) {
    let Some(state) = window.try_state::<Arc<WindowMemory>>() else {
        return;
    };
    if state.background.swap(background, Ordering::AcqRel) == background {
        return;
    }
    // A minimized host window can leave the document visible to WebView2.
    let _ = window.eval(format!(
        r#"if (window.__ARCO_DESKTOP__) {{
            window.__ARCO_DESKTOP__.background = {background};
            window.dispatchEvent(new Event("arco:window-visibility"));
        }}"#
    ));
    let generation = state.generation.fetch_add(1, Ordering::AcqRel) + 1;
    let state = state.inner().clone();
    if background {
        // Keep collection out of the minimize and restore transitions. Quickly restoring the
        // window invalidates the scheduled change before it reaches the WebView thread.
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(BACKGROUND_DELAY).await;
            if state.generation.load(Ordering::Acquire) == generation {
                apply(&window, state, generation, true);
            }
        });
    } else {
        apply(window, state, generation, false);
    }
}

fn apply(window: &WebviewWindow, state: Arc<WindowMemory>, generation: u64, background: bool) {
    let _ = window.with_webview(move |webview| unsafe {
        if state.generation.load(Ordering::Acquire) != generation {
            return;
        }
        let Ok(core) = webview
            .controller()
            .CoreWebView2()
            .and_then(|core| core.cast::<ICoreWebView2_19>())
        else {
            return;
        };
        let target = if background {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        let mut current = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL;
        if core.MemoryUsageTargetLevel(&mut current).is_err() || current != target {
            let _ = core.SetMemoryUsageTargetLevel(target);
        }
    });
}
