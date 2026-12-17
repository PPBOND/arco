//! A real WebView2 with an isolated profile and no visible window.
use std::{
    cell::Cell,
    num::NonZeroIsize,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{Win32::UI::WindowsAndMessaging::*, core::w};
use wry::raw_window_handle::{Win32WindowHandle, WindowHandle};

#[track_caller]
pub(super) fn pump(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "WebView2 did not respond"
        );
        // SAFETY: process only this test thread's messages.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn with_view(test: impl FnOnce(wry::WebView, Arc<AtomicU64>)) {
    with_configured_view(|builder| builder, test);
}

pub(super) fn with_configured_view(
    configure: impl for<'a> FnOnce(wry::WebViewBuilder<'a>) -> wry::WebViewBuilder<'a>,
    test: impl FnOnce(wry::WebView, Arc<AtomicU64>),
) {
    // SAFETY: this test thread owns the hidden window until the view drops.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("Arco test"),
            WS_POPUP,
            0,
            0,
            640,
            480,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    let raw = Win32WindowHandle::new(NonZeroIsize::new(hwnd.0 as isize).unwrap());
    // SAFETY: hwnd remains valid for the entire borrow.
    let handle = unsafe { WindowHandle::borrow_raw(raw.into()) };
    let mut context = wry::WebContext::new(Some(
        std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
    ));
    let loaded = Rc::new(Cell::new(false));
    let ready = loaded.clone();
    let epoch = Arc::new(AtomicU64::new(0));
    let nav = epoch.clone();
    let view = configure(wry::WebViewBuilder::new_with_web_context(&mut context))
        .with_html("<title>Fixture</title><p>test</p>")
        .with_navigation_handler(move |_| {
            nav.fetch_add(1, Ordering::Release);
            true
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                ready.set(true)
            }
        })
        .build_as_child(&handle)
        .unwrap();
    pump(|| loaded.get());
    test(view, epoch);
    // SAFETY: no WebView2 child still borrows this test window.
    unsafe { DestroyWindow(hwnd) }.unwrap();
}
