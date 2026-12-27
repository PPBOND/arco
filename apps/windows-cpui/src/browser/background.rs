//! Keep the document alive. Only tabs put away by the user can go to sleep.
use super::{Tab, WebViewExtWindows};
use std::time::{Duration, Instant};
use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_8, TrySuspendCompletedHandler};
use windows::core::{BOOL, Interface};
use wry::MemoryUsageLevel;

const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(super) enum Hidden {
    Overlay,
    Waiting(Instant),
    Reduced,
}

impl Tab {
    pub(super) fn hide(&mut self, background: bool) {
        self.picking = None;
        if background {
            self.comment.take();
        }
        let Some(view) = &self.view else { return };
        if self.hidden.is_none() {
            let _ = view.focus_parent();
            if view.set_visible(false).is_err() {
                return;
            }
            self.hidden = Some(Hidden::Overlay);
        }
        if background && matches!(self.hidden, Some(Hidden::Overlay)) {
            self.hidden = Some(Hidden::Waiting(Instant::now() + GRACE));
        }
    }

    pub(super) fn reduce_if_idle(&mut self) -> Option<Duration> {
        let Some(Hidden::Waiting(deadline)) = self.hidden else {
            return None;
        };
        let now = Instant::now();
        if now < deadline {
            return Some(deadline - now);
        }
        self.hidden = Some(Hidden::Reduced);
        let view = self.view.as_ref()?;
        let page = view.webview().cast::<ICoreWebView2_8>().ok()?;
        let mut audio = BOOL::default();
        // SAFETY: WebView2 lives on this UI thread. Do not block the message
        // loop waiting for suspension. A visible controller cancels a pending
        // TrySuspend and automatically resumes a suspended document.
        unsafe {
            page.IsDocumentPlayingAudio(&mut audio).ok()?;
            if !audio.as_bool() {
                let _ = view.set_memory_usage_level(MemoryUsageLevel::Low);
                let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = page.TrySuspend(&done);
            }
        }
        None
    }

    pub(super) fn restore_visibility(&mut self) -> Result<(), String> {
        if let Some(state) = self.hidden
            && let Some(view) = &self.view
        {
            if matches!(state, Hidden::Reduced) {
                let _ = view.set_memory_usage_level(MemoryUsageLevel::Normal);
            }
            view.set_visible(true).map_err(|e| e.to_string())?;
            self.hidden = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::test_view::{pump, with_view};
    use std::sync::atomic::Ordering;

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
