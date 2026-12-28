//! Only these operations can reach a paired page. No caller supplies a CDP method.
pub(super) mod monitor;
use super::external::External;
use monitor::Monitor;
pub(super) use monitor::{Counter, Domain};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::oneshot;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler,
    Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2Controller3},
};
use windows::core::{HSTRING, Interface, PCWSTR, w};
use wry::WebViewExtWindows;

type Reply = oneshot::Sender<String>;

fn local(
    view: &ICoreWebView2,
    method: PCWSTR,
    params: Value,
    done: impl FnOnce(Option<Value>) + 'static,
) -> bool {
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, data| {
            // Bound parsing of the envelope as well as the final 64 KiB pipe message.
            done(if status.is_ok() && data.len() <= 128 * 1024 {
                serde_json::from_str::<Value>(&data)
                    .ok()
                    .filter(|v| v.is_object() && v.get("error").is_none())
            } else {
                None
            });
            Ok(())
        }));
    // SAFETY: fixed methods on the owning UI thread. WebView2 retains the callback.
    unsafe { view.CallDevToolsProtocolMethod(method, &HSTRING::from(params.to_string()), &handler) }
        .is_ok()
}

pub(super) fn evaluate(
    view: &wry::WebView,
    external: Option<&External>,
    expression: String,
    done: impl FnOnce(Option<Value>) + Send + 'static,
) -> bool {
    let mut params = json!({"awaitPromise":true,"returnByValue":true,"timeout":8000,"silent":true});
    params["expression"] = Value::String(expression);
    match external {
        Some(target) => target.call("Runtime.evaluate", params, move |r| done(r.ok())),
        None => local(&view.webview(), w!("Runtime.evaluate"), params, done),
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Preset {
    Phone,
    Tablet,
    Desktop,
}

impl Preset {
    pub(super) fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Phone => Some((390, 844)),
            Self::Tablet => Some((768, 1024)),
            Self::Desktop => None,
        }
    }

    fn params(self) -> Value {
        match self.size() {
            Some((width, height)) => json!({
                "width":width, "height":height, "screenWidth":width, "screenHeight":height,
                "mobile":true, "deviceScaleFactor":1
            }),
            None => json!({}),
        }
    }

    fn scale(self, (w, h): (f64, f64)) -> f64 {
        self.size().map_or(1., |(width, height)| {
            (w / f64::from(width))
                .min(h / f64::from(height))
                .clamp(0.1, 1.)
        })
    }

    fn touch(self) -> Value {
        json!({"enabled":self != Self::Desktop})
    }
}

const CLEAR: PCWSTR = w!("Emulation.clearDeviceMetricsOverride");
const TOUCH: PCWSTR = w!("Emulation.setTouchEmulationEnabled");

fn viewport(view: &wry::WebView) -> (f64, f64) {
    let Ok(bounds) = view.bounds() else {
        return (0., 0.);
    };
    let mut dpi = 1.;
    if let Ok(controller) = view.controller().cast::<ICoreWebView2Controller3>() {
        // SAFETY: read the current controller on its owner thread.
        let _ = unsafe { controller.RasterizationScale(&mut dpi) };
    }
    let size = bounds.size.to_logical::<f64>(dpi.max(1.));
    (size.width, size.height)
}

struct Device {
    view: ICoreWebView2,
    page: Option<Page>,
    preset: Cell<Preset>,
    pending: Cell<bool>,
    bounds: Cell<(f64, f64)>,
    scale: Cell<f64>,
}

impl Device {
    fn restore(&self) {
        self.pending.set(false);
        self.preset.set(Preset::Desktop);
        local(&self.view, CLEAR, json!({}), |_| {});
        local(&self.view, TOUCH, Preset::Desktop.touch(), |_| {});
    }

    fn fit(self: &Rc<Self>) {
        let preset = self.preset.get();
        if !self.pending.get()
            && self.page.as_ref().is_none_or(Page::current)
            && preset != Preset::Desktop
            && preset.scale(self.bounds.get()) != self.scale.get()
        {
            self.apply(preset, |_| {});
        }
    }

    fn apply(self: &Rc<Self>, preset: Preset, done: impl FnOnce(bool) + 'static) -> bool {
        if self.pending.replace(true) {
            return false;
        }
        let scale = preset.scale(self.bounds.get());
        let mut params = preset.params();
        let method = if preset == Preset::Desktop {
            CLEAR
        } else {
            params["scale"] = json!(scale);
            w!("Emulation.setDeviceMetricsOverride")
        };
        let weak = Rc::downgrade(self);
        let finish = move |ok| {
            if let Some(device) = weak.upgrade() {
                if ok && device.page.as_ref().is_none_or(Page::current) {
                    device.pending.set(false);
                    device.preset.set(preset);
                    device.scale.set(scale);
                    // Coalesce window resizes received during this call.
                    device.fit();
                } else {
                    device.restore();
                }
            }
            done(ok);
        };
        let weak = Rc::downgrade(self);
        let sent = local(&self.view, method, params, move |result| {
            let Some(device) = weak.upgrade() else {
                finish(false);
                return;
            };
            if device.page.as_ref().is_some_and(|page| !page.current()) {
                finish(false);
            } else if result.is_none() || device.preset.get() == preset {
                finish(result.is_some());
            } else if !local(&device.view, TOUCH, preset.touch(), move |r| {
                finish(r.is_some())
            }) {
                device.restore();
            }
        });
        if !sent {
            self.pending.set(false);
        }
        sent
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if self.pending.get() || self.preset.get() != Preset::Desktop {
            self.restore();
        }
    }
}

// Only the toolbar or the current grant keeps the override alive.
#[derive(Default)]
pub(super) struct State {
    toolbar: Option<Rc<Device>>,
    active: Weak<Device>,
}

impl State {
    fn claim(&mut self, view: &wry::WebView, page: Option<Page>) -> Rc<Device> {
        let device = Rc::new(Device {
            page,
            view: view.webview(),
            preset: Cell::new(Preset::Desktop),
            pending: Cell::new(false),
            bounds: Cell::new(viewport(view)),
            scale: Cell::new(1.),
        });
        self.active = Rc::downgrade(&device);
        device
    }

    pub(super) fn device(&self) -> Option<(u32, u32)> {
        self.active.upgrade()?.preset.get().size()
    }

    pub(super) fn set_device(&mut self, view: &wry::WebView, preset: Preset) -> Result<(), String> {
        let zh = crate::assets::current_language().starts_with("zh");
        if self.toolbar.is_none() {
            if self.active.strong_count() != 0 {
                return Err(if zh {
                    "请先接管此标签页再调整尺寸"
                } else {
                    "Take control before resizing this tab."
                }
                .into());
            }
            if preset == Preset::Desktop {
                return Ok(());
            }
            self.toolbar = Some(self.claim(view, None));
        }
        if self
            .toolbar
            .as_ref()
            .is_some_and(|device| device.apply(preset, |_| {}))
        {
            Ok(())
        } else {
            Err(if zh {
                "WebView2 无法调整页面尺寸"
            } else {
                "WebView2 could not change the viewport."
            }
            .into())
        }
    }

    pub(super) fn reset(&mut self) {
        self.toolbar = None;
    }

    pub(super) fn fit(&self, view: &wry::WebView) {
        if let Some(device) = self.active.upgrade() {
            device.bounds.set(viewport(view));
            device.fit();
        }
    }
}

// Navigation can arrive between a WebView2 callback and the next UI poll.
#[derive(Clone)]
struct Page {
    epoch: Arc<AtomicU64>,
    generation: u64,
}

impl Page {
    fn current(&self) -> bool {
        self.epoch.load(Ordering::Acquire) == self.generation
    }
}

// Owned by one uninterrupted turn of agent control.
pub(super) struct Session {
    page: Page,
    device: Option<Rc<Device>>,
    network: Option<Box<Monitor>>,
    console: Option<Box<Monitor>>,
}

impl Session {
    pub(super) fn new(epoch: &Arc<AtomicU64>, generation: u64) -> Self {
        Self {
            page: Page {
                epoch: epoch.clone(),
                generation,
            },
            device: None,
            network: None,
            console: None,
        }
    }

    pub(super) fn set_device(
        &mut self,
        state: &mut State,
        view: &wry::WebView,
        external: Option<&External>,
        preset: Preset,
        reply: Reply,
    ) -> bool {
        let done = move |ok| {
            let response = if ok {
                json!({"ok":true,"size":preset.size()})
            } else {
                json!({"error":"Could not apply the viewport preset."})
            };
            let _ = reply.send(response.to_string());
        };
        if let Some(target) = external {
            let method = match preset {
                Preset::Desktop => "Emulation.clearDeviceMetricsOverride",
                _ => "Emulation.setDeviceMetricsOverride",
            };
            // External serializes commands and callbacks in FIFO order.
            let metrics = Arc::new(AtomicBool::new(false));
            let ok = metrics.clone();
            return target.call(method, preset.params(), move |r| {
                ok.store(r.is_ok(), Ordering::Release)
            }) && target.call(
                "Emulation.setTouchEmulationEnabled",
                preset.touch(),
                move |r| {
                    done(r.is_ok() && metrics.load(Ordering::Acquire));
                },
            );
        }
        if self.device.as_ref().is_some_and(|d| d.pending.get()) {
            done(false);
            return true;
        }
        let device = self.device.get_or_insert_with(|| {
            state.reset();
            state.claim(view, Some(self.page.clone()))
        });
        device.apply(preset, done)
    }
}

#[test]
fn device_presets_fit_and_restore_without_custom_parameters() {
    assert_eq!(Preset::Phone.scale((195., 844.)), 0.5);
    assert_eq!(Preset::Tablet.scale((768., 512.)), 0.5);
    assert_eq!(Preset::Phone.scale((2000., 2000.)), 1.);
    assert_eq!(Preset::Phone.touch()["enabled"], true);
    assert_eq!(Preset::Desktop.touch()["enabled"], false);
    assert_eq!(Preset::Desktop.params(), json!({}));
    assert!(State::default().device().is_none());
}
