//! Only tabs put away by the user can go to sleep or release their controller.
use super::{Tab, WebViewExtWindows, allowed, preview};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use webview2_com::{
    IsDocumentPlayingAudioChangedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2_8,
    TrySuspendCompletedHandler,
};
use windows::core::{BOOL, Interface};
use wry::MemoryUsageLevel;

const GRACE: Duration = Duration::from_secs(5);
const RELEASE_AFTER: Duration = Duration::from_secs(60);

thread_local! {
    // WebView2 callbacks and App::update run on the same UI thread, even without a paint.
    static TRAY_AUDIO_CHANGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn audio_changed(wake: &cpui::Waker) {
    if !TRAY_AUDIO_CHANGED.replace(true) {
        wake.wake();
    }
}

impl super::Conversation {
    pub(crate) fn poll_tray_audio(&mut self) {
        if TRAY_AUDIO_CHANGED.replace(false) && !self.product.host.visible {
            self.park_browsers_for_tray();
        }
    }
}

// Record one bit per document. Never read field values or expose a page-to-host bridge.
// A focused frame may contain an editor we cannot inspect.
pub(super) const TRACK_EDITS: &str = r#"(() => {
    if (window !== top) return;
    let edited = false;
    const mark = () => { edited = true; };
    Object.defineProperty(window, "__arcoEdited", { get: () => edited });
    for (const type of ["input", "change", "compositionstart"])
        addEventListener(type, mark, { capture: true, once: true });
    addEventListener("blur", () => {
        if (document.activeElement instanceof HTMLIFrameElement) mark();
    });
})()"#;

#[derive(Clone, Copy)]
pub(super) enum Hidden {
    Overlay,
    Waiting(Instant),
    Reduced,
}

impl Tab {
    pub(super) fn hide(&mut self, background: bool) {
        if background {
            self.confirm_close = None;
            self.freeze = Default::default();
            self.comment.take();
        }
        self.picking = None;
        let Some(view) = &self.view else { return };
        if self.hidden.is_none() {
            let _ = view.focus_parent();
            if view.set_visible(false).is_err() {
                return;
            }
            self.hidden = Some(Hidden::Overlay);
        }
        if background
            && (self.grant.is_none() || self.external.is_some())
            && matches!(self.hidden, Some(Hidden::Overlay))
        {
            let now = Instant::now();
            self.hidden = Some(Hidden::Waiting(now + GRACE));
            self.release_at = Some((now + RELEASE_AFTER, self.navigated.load(Ordering::Acquire)));
            // One probe per transition. Late replies belong only to this hidden interval.
            let clean = Arc::new(AtomicBool::new(false));
            self.clean = Some(clean.clone());
            let _ = view.evaluate_script_with_callback(
                "window.__arcoEdited === false && !(document.activeElement instanceof HTMLIFrameElement)",
                move |result| clean.store(result == "true", Ordering::Release),
            );
        }
    }

    pub(super) fn discard_url(&self) -> Option<String> {
        if self.grant.is_some()
            || self.external.is_some()
            || self.editing
            || self.picking.is_some()
            || self.pending.is_some()
            || self.navigation.as_ref().is_some_and(|nav| nav.busy())
            || !self.clean.as_ref()?.load(Ordering::Acquire)
        {
            return None;
        }
        let view = self.view.as_ref()?;
        let page = view.webview().cast::<ICoreWebView2_8>().ok()?;
        if playing(&page)? {
            return None;
        }
        // The address field may contain an unsubmitted edit or a preview's display path.
        view.url().ok().filter(|url| allowed(url))
    }

    pub(super) fn close_view(&mut self, previews: &mut preview::Previews) {
        self.stop_watching_audio();
        self.release_at = None;
        self.stop_pairing();
        self.picking = None;
        self.freeze = Default::default();
        self.cdp = Default::default();
        self.view = None;
        previews.close_tab(self.id);
    }

    pub(super) fn reduce_for_tray(&mut self, wake: Option<&cpui::Waker>) {
        let Some(Hidden::Waiting(at)) = &mut self.hidden else {
            return;
        };
        *at = Instant::now();
        // Subscribe before sampling so playback cannot end between the check and the hook.
        if self.tray_audio_token.is_none()
            && let Some(wake) = wake
        {
            self.tray_audio_token = self.watch_tray_audio(wake.clone());
        }
        let _ = self.reduce_if_idle();
    }

    fn audio_page(&self) -> Option<ICoreWebView2_8> {
        let view = self.view.as_ref()?;
        view.webview().cast().ok()
    }

    fn watch_tray_audio(&self, wake: cpui::Waker) -> Option<i64> {
        let page = self.audio_page()?;
        let handler = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |_, _| {
            audio_changed(&wake);
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the controller owns the callback, which only wakes the UI thread.
        unsafe { page.add_IsDocumentPlayingAudioChanged(&handler, &mut token) }.ok()?;
        Some(token)
    }

    fn stop_watching_audio(&mut self) {
        if let Some(token) = self.tray_audio_token.take()
            && let Some(page) = self.audio_page()
        {
            // SAFETY: this token belongs to the same live controller on its UI thread.
            let _ = unsafe { page.remove_IsDocumentPlayingAudioChanged(token) };
        }
    }

    pub(super) fn reduce_if_idle(&mut self) -> Option<Duration> {
        if self.grant.is_some() && self.external.is_none() {
            return None;
        }
        let Some(Hidden::Waiting(deadline)) = self.hidden else {
            return None;
        };
        let now = Instant::now();
        if now < deadline {
            return Some(deadline - now);
        }
        self.hidden = Some(Hidden::Reduced);
        let page = self.audio_page()?;
        if playing(&page)? {
            let retry = Duration::from_secs(30);
            self.hidden = Some(Hidden::Waiting(now + retry));
            if let Some((at, _)) = &mut self.release_at {
                *at = now + RELEASE_AFTER;
            }
            return Some(retry);
        }
        self.stop_watching_audio();
        let view = self.view.as_ref()?;
        // SAFETY: WebView2 lives on this UI thread. Do not block the message
        // loop waiting for suspension. A visible controller cancels a pending
        // TrySuspend and automatically resumes a suspended document.
        unsafe {
            let _ = view.set_memory_usage_level(MemoryUsageLevel::Low);
            let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = page.TrySuspend(&done);
        }
        None
    }

    pub(super) fn idle_url(&self) -> Option<String> {
        let (_, epoch) = self.release_at?;
        if !matches!(self.hidden, Some(Hidden::Reduced))
            || self.navigated.load(Ordering::Acquire) != epoch
        {
            return None;
        }
        // TrySuspend is asynchronous and can be refused. A live page could
        // still be changing since the edit probe, so fail closed.
        let page = self.audio_page()?;
        let mut suspended = BOOL::default();
        // SAFETY: queried on the owning UI thread while the controller is alive.
        unsafe { page.IsSuspended(&mut suspended).ok()? };
        suspended.as_bool().then(|| self.discard_url())?
    }

    pub(super) fn restore_visibility(&mut self) -> Result<(), String> {
        if let Some(state) = self.hidden
            && let Some(view) = &self.view
        {
            if matches!(state, Hidden::Reduced) {
                let _ = view.set_memory_usage_level(MemoryUsageLevel::Normal);
            }
            view.set_visible(true).map_err(|e| e.to_string())?;
            self.stop_watching_audio();
            self.hidden = None;
            self.release_at = None;
            self.clean = None;
        }
        Ok(())
    }
}

fn playing(page: &ICoreWebView2_8) -> Option<bool> {
    let mut audio = BOOL::default();
    // SAFETY: the live controller and the caller are on the same UI thread.
    unsafe { page.IsDocumentPlayingAudio(&mut audio).ok()? };
    Some(audio.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::test_view::{pump, with_view};
    use std::sync::atomic::Ordering;

    #[test]
    fn tray_audio_events_coalesce_and_ignore_a_restored_window() {
        let mut app = crate::Conversation::default();
        let browser = app.reveal_browser();
        browser.add(None);
        browser.viewport = Some(cpui::Rect::default());
        app.product.host.visible = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = cpui::Waker::new(move || tx.send(()).unwrap());
        audio_changed(&wake);
        audio_changed(&wake);
        assert_eq!(rx.try_iter().count(), 1);
        app.poll_tray_audio();
        assert!(app.browser.as_ref().unwrap().viewport.is_some());
        app.product.host.visible = false;
        app.poll_tray_audio();
        assert!(app.browser.as_ref().unwrap().viewport.is_some());
        audio_changed(&wake);
        app.poll_tray_audio();
        assert!(app.browser.as_ref().unwrap().viewport.is_none());
    }

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn tray_audio_stop_suspends_a_parked_page_without_paint() {
        with_view(|view, epoch| {
            let page = view.webview().cast::<ICoreWebView2_8>().unwrap();
            let start = epoch.load(Ordering::Acquire);
            let mut app = crate::Conversation::default();
            app.product.host.visible = false;
            let browser = app.reveal_browser();
            browser.add(None);
            browser.tabs[0].view = Some(view);
            browser.used();
            let wake = cpui::Waker::new(|| {});
            // Simulate the wait left by playing audio, keeping the actual fixture silent.
            let tab = &mut browser.tabs[0];
            tab.hide(true);
            tab.tray_audio_token = Some(tab.watch_tray_audio(wake.clone()).unwrap());
            tab.hidden = Some(Hidden::Waiting(Instant::now() + Duration::from_secs(30)));
            app.poll_tray_audio();
            let browser = app.browser.as_mut().unwrap();
            assert!(browser.tabs[0].tray_audio_token.is_some());
            browser.select_session("elsewhere", 1);
            audio_changed(&wake);
            app.poll_tray_audio();
            pump(|| {
                let mut suspended = BOOL::default();
                // SAFETY: the fixture pumps this controller's owning STA.
                unsafe { page.IsSuspended(&mut suspended).unwrap() };
                suspended.as_bool()
            });
            let tab = &mut app.reveal_browser().tabs[0];
            assert!(tab.tray_audio_token.is_none());
            tab.restore_visibility().unwrap();
            assert_eq!(epoch.load(Ordering::Acquire), start);
        });
    }

    #[test]
    fn eviction_waits_for_overlapping_navigations_and_redirects() {
        let navigation = crate::browser::Navigation::default();
        navigation.queued.set(true);
        assert!(navigation.busy());
        navigation.start(3);
        navigation.start(3);
        navigation.start(4);
        navigation.finish(3);
        assert!(navigation.busy(), "the newer page is still loading");
        navigation.finish(4);
        assert!(!navigation.busy(), "a redirect completes only once");
    }

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn a_hidden_edited_document_is_ineligible_for_eviction() {
        crate::browser::test_view::with_configured_view(
            |builder| builder.with_initialization_script(TRACK_EDITS),
            |view, _| {
                let mut tab = Tab {
                    view: Some(view),
                    ..Default::default()
                };
                tab.hide(true);
                let first = tab.clean.clone().unwrap();
                pump(|| first.load(Ordering::Acquire));
                tab.restore_visibility().unwrap();
                let evaluate = |view: &wry::WebView, script: &str| {
                    let (tx, rx) = std::sync::mpsc::channel();
                    view.evaluate_script_with_callback(script, move |value| {
                        let _ = tx.send(value);
                    })
                    .unwrap();
                    let mut result = None;
                    pump(|| {
                        result = rx.try_recv().ok();
                        result.is_some()
                    });
                    result.unwrap()
                };
                assert_eq!(
                    evaluate(
                        tab.view.as_ref().unwrap(),
                        "window.dispatchEvent(new Event('input')); window.__arcoEdited"
                    ),
                    "true"
                );
                tab.hide(true);
                let _ = evaluate(tab.view.as_ref().unwrap(), "true");
                assert!(!tab.clean.as_ref().unwrap().load(Ordering::Acquire));
                assert!(tab.discard_url().is_none());
            },
        );
    }

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn idle_tab_suspends_and_resumes_without_navigation() {
        with_view(|view, epoch| {
            let mut tab = Tab {
                view: Some(view),
                ..Default::default()
            };
            let page = tab
                .view
                .as_ref()
                .unwrap()
                .webview()
                .cast::<ICoreWebView2_8>()
                .unwrap();
            let suspended = || {
                let mut value = BOOL::default();
                // SAFETY: the test owns this controller and pumps its STA.
                unsafe { page.IsSuspended(&mut value).unwrap() };
                value.as_bool()
            };
            let start = epoch.load(Ordering::Acquire);
            tab.hide(false);
            assert!(tab.reduce_if_idle().is_none());
            assert!(!suspended());
            tab.hide(true);
            assert!(tab.reduce_if_idle().is_some());
            tab.restore_visibility().unwrap();
            assert!(tab.reduce_if_idle().is_none());
            assert!(!suspended());

            tab.hide(true);
            tab.hidden = Some(Hidden::Waiting(Instant::now()));
            assert!(tab.reduce_if_idle().is_none());
            pump(suspended);
            tab.restore_visibility().unwrap();
            pump(|| !suspended());
            assert_eq!(epoch.load(Ordering::Acquire), start);
        });
    }
}
