//! Only capture on the transition to a covered native child. Nothing is stored on disk.
use super::{Tab, Ui, WebViewExtWindows};
use cpui::{Bitmap, Rect};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use webview2_com::{
    CapturePreviewCompletedHandler,
    Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
};
use windows::Win32::{
    System::Com::{IStream, STREAM_SEEK_END, STREAM_SEEK_SET},
    UI::Shell::SHCreateMemStream,
};

const MAX_PIXELS: u64 = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Freeze(Option<Box<Still>>);

struct Still {
    epoch: u64,
    deadline: Instant,
    pending: Option<oneshot::Receiver<Bitmap>>,
    image: Option<Bitmap>,
    ready: Option<oneshot::Receiver<()>>,
}

impl Freeze {
    pub(super) fn clear(&mut self) -> bool {
        self.0.take().is_some_and(|still| still.image.is_some())
    }
}

impl Tab {
    pub(super) fn cover_page(&mut self, ui: &mut Ui<'_>) {
        if self.hidden.is_some() {
            return;
        }
        if self.freeze.0.is_none()
            && self.pending.is_none()
            && let (Some(view), Some((x, y, w, h))) = (&self.view, self.bounds)
            && u64::from(w) * u64::from(h) <= MAX_PIXELS
        {
            let wake = ui.waker();
            let _ = view.focus_parent();
            // Hiding the controller before CapturePreview completes can cancel the capture.
            // Clip the native child first. Normal layout restores its region on reveal.
            let mask = Rect::new(
                x as f32 - 32.,
                y as f32 - 32.,
                w as f32 + 64.,
                h as f32 + 64.,
            );
            if let Some(pending) = capture(view, move || wake.wake())
                && self.clip(Some(mask), [0.; 2], 1.).is_ok()
            {
                self.freeze.0 = Some(Box::new(Still {
                    epoch: self.navigated.load(Ordering::Acquire),
                    deadline: Instant::now() + Duration::from_millis(400),
                    pending: Some(pending),
                    image: None,
                    ready: None,
                }));
            }
        }
        if let Some(still) = self.freeze.0.as_mut()
            && still.pending.is_some()
        {
            if let Some(left) = still.deadline.checked_duration_since(Instant::now()) {
                ui.request_repaint_after(left);
                return;
            }
            still.pending = None;
        }
        if let Some(still) = &mut self.freeze.0 {
            still.ready = None;
        }
        self.hide(false);
    }

    /// Keep the still over the clipped child until Chromium paints, without blocking CPUI.
    pub(super) fn wait_for_frame(&mut self, ui: &mut Ui<'_>) -> bool {
        let Some(still) = self.freeze.0.as_mut() else {
            return false;
        };
        if still.image.is_some()
            && self.navigated.load(Ordering::Acquire) == still.epoch
            && let Some(view) = &self.view
        {
            let ready = still.ready.get_or_insert_with(|| {
                let (send, ready) = oneshot::channel();
                let wake = ui.waker();
                still.deadline = Instant::now() + Duration::from_millis(100);
                super::cdp::evaluate(
                    view,
                    None,
                    "new Promise(r=>requestAnimationFrame(()=>setTimeout(()=>r(true),0)))".into(),
                    move |_| {
                        if send.send(()).is_ok() {
                            wake.wake()
                        }
                    },
                );
                ready
            });
            if matches!(ready.try_recv(), Err(oneshot::error::TryRecvError::Empty))
                && let Some(left) = still.deadline.checked_duration_since(Instant::now())
            {
                ui.request_repaint_after(left);
                return true;
            }
        }
        if self.freeze.clear() {
            ui.request_repaint();
        }
        false
    }

    pub(super) fn paint_still(&mut self, ui: &mut Ui<'_>) {
        let Some(still) = self.freeze.0.as_mut() else {
            return;
        };
        if self.pending.is_some() || self.navigated.load(Ordering::Acquire) != still.epoch {
            self.freeze.clear();
            self.hide(false);
            return;
        }
        if let Some(rx) = &mut still.pending {
            match rx.try_recv() {
                Ok(bitmap) => still.image = Some(bitmap),
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(_) => {
                    self.freeze.clear();
                    self.hide(false);
                    return;
                }
            }
            still.pending = None;
        }
        if let Some(bitmap) = &still.image {
            ui.image(bitmap)
                .size(cpui::Sizing::FILL, cpui::Sizing::FILL);
        }
    }
}

fn capture(
    view: &wry::WebView,
    wake: impl FnOnce() + Send + 'static,
) -> Option<oneshot::Receiver<Bitmap>> {
    // SAFETY: the stream and WebView stay on the owning STA. Only compressed bytes cross threads.
    let stream = unsafe { SHCreateMemStream(None) }?;
    let source = stream.clone();
    let (tx, rx) = oneshot::channel();
    let done = CapturePreviewCompletedHandler::create(Box::new(move |status| {
        if status.is_ok()
            && !tx.is_closed()
            && let Some(bytes) = read(&source)
        {
            // A busy pool can skip a still. Never decode on the window thread.
            let _ = crate::history_load::try_background(move || {
                if !tx.is_closed()
                    && let Ok(bitmap) = Bitmap::from_jpeg(&bytes)
                    && tx.send(bitmap).is_ok()
                {
                    wake();
                }
            });
        }
        Ok(())
    }));
    // SAFETY: WebView2 retains these COM references until completion.
    unsafe {
        view.webview().CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG,
            &stream,
            &done,
        )
    }
    .ok()?;
    Some(rx)
}

fn read(stream: &IStream) -> Option<Vec<u8>> {
    let mut size = 0;
    // SAFETY: the memory stream has finished writing. Read at most the allocated byte count.
    unsafe {
        stream.Seek(0, STREAM_SEEK_END, Some(&mut size)).ok()?;
        if size == 0 || size > 8 * 1024 * 1024 {
            return None;
        }
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0; size as usize];
        let mut n = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), size as u32, Some(&mut n))
            .ok()
            .ok()?;
        (n == size as u32).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::test_view::{pump, with_configured_view};

    #[test]
    #[ignore = "requires Windows WebView2"]
    fn a_native_page_can_be_covered_without_reloading_or_retaining_the_image() {
        with_configured_view(
            |b| {
                b.with_bounds(wry::Rect {
                    position: wry::dpi::PhysicalPosition::new(0, 0).into(),
                    size: wry::dpi::PhysicalSize::new(640, 480).into(),
                })
            },
            |view, epoch| {
                let tab = Tab {
                    view: Some(view),
                    bounds: Some((0, 0, 640, 480)),
                    navigated: epoch.clone(),
                    ..Default::default()
                };
                let start = Instant::now();
                pump(|| start.elapsed() >= Duration::from_millis(120));
                let before = epoch.load(Ordering::Acquire);
                struct Scene(Tab, bool);
                impl cpui::App for Scene {
                    fn ui(&mut self, ui: &mut Ui<'_>) {
                        self.0.paint_still(ui);
                        if self.1 {
                            self.0.cover_page(ui);
                        } else {
                            self.0.restore_visibility().unwrap();
                            if !self.0.wait_for_frame(ui) {
                                self.0.clip(None, [0.; 2], 1.).unwrap();
                            }
                        }
                    }
                }
                let mut d = crate::test_driver::Driver::with_size(Scene(tab, true), 640., 480.);
                pump(|| {
                    d.frame();
                    d.app.0.hidden.is_some()
                });
                let still = d.app.0.freeze.0.as_ref().unwrap();
                assert_eq!(still.image.as_ref().unwrap().size(), (640, 480));
                crate::render_tests::save(&d.r, "browser-frozen");
                d.app.1 = false;
                d.frame();
                assert!(d.app.0.hidden.is_none() && d.app.0.cutout.is_some());
                pump(|| {
                    d.frame();
                    d.app.0.cutout.is_none()
                });
                assert!(d.app.0.freeze.0.is_none());
                assert_eq!(epoch.load(Ordering::Acquire), before);
            },
        );
    }
}
