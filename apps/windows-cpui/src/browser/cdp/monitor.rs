//! A subscription belongs to one grant turn. Keep only allowlisted metadata.
use super::{ICoreWebView2, Page, Reply, Session, local};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use webview2_com::{
    CoTaskMemPWSTR, DevToolsProtocolEventReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::ICoreWebView2DevToolsProtocolEventReceiver,
};
use windows::core::{PCWSTR, PWSTR, w};
use wry::WebViewExtWindows;

const RECENT: usize = 32;
const RESPONSE: &str = "Network.responseReceived";
const FAILED: &str = "Network.loadingFailed";
const CONSOLE: &str = "Runtime.consoleAPICalled";

/// Neither transport needs Chromium to keep request or response bodies for diagnostics.
pub(in crate::browser) fn network_params() -> Value {
    json!({"maxPostDataSize":0,"maxTotalBufferSize":0,"maxResourceBufferSize":0})
}

#[derive(Deserialize)]
struct Response {
    status: u16,
}

#[derive(Deserialize)]
struct Metadata<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    response: Option<Response>,
    timestamp: Option<f64>,
    // IgnoredAny is zero-sized. Count the arguments without building a JS object tree.
    args: Option<Vec<IgnoredAny>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Event {
    Network {
        ms: u64,
        kind: &'static str,
        status: Option<u16>,
        failed: bool,
    },
    Console {
        ms: u64,
        level: &'static str,
        arguments: usize,
    },
}

pub(in crate::browser) struct Counter {
    start: Instant,
    since: f64,
    window: u64,
    budget: u16,
    total: u64,
    skipped: u64,
    failed: u64,
    warnings: u64,
    errors: u64,
    recent: VecDeque<Event>,
}

impl Default for Counter {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            since: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.,
            window: 0,
            budget: 0,
            total: 0,
            skipped: 0,
            failed: 0,
            warnings: 0,
            errors: 0,
            recent: VecDeque::with_capacity(RECENT),
        }
    }
}

impl Counter {
    pub(in crate::browser) fn observe_raw(&mut self, method: &str, params: &str) {
        if let Some(ms) = self.admit() {
            self.record(method, params, ms);
        }
    }

    // Throttle before WebView2 materializes an event's parameter object.
    fn admit(&mut self) -> Option<u64> {
        let ms = self.start.elapsed().as_millis() as u64;
        if ms / 1000 != self.window {
            self.window = ms / 1000;
            self.budget = 0;
        }
        if self.budget == 512 {
            self.skipped += 1;
            return None;
        }
        self.budget += 1;
        Some(ms)
    }

    fn record(&mut self, method: &str, params: &str, ms: u64) {
        if params.len() > 16 * 1024 {
            self.skipped += 1;
            return;
        }
        let Ok(meta) = serde_json::from_str::<Metadata>(params) else {
            self.skipped += 1;
            return;
        };
        let event = match method {
            RESPONSE | FAILED => {
                let kind = [
                    "Document",
                    "Stylesheet",
                    "Image",
                    "Media",
                    "Font",
                    "Script",
                    "XHR",
                    "Fetch",
                    "WebSocket",
                    "Preflight",
                ]
                .into_iter()
                .find(|&k| k == meta.kind)
                .unwrap_or("Other");
                let failed = method == FAILED;
                let status = if failed {
                    self.failed += 1;
                    None
                } else {
                    let Some(status) = meta
                        .response
                        .map(|r| r.status)
                        .filter(|s| (100..=599).contains(s))
                    else {
                        self.skipped += 1;
                        return;
                    };
                    self.errors += u64::from(status >= 400);
                    Some(status)
                };
                Event::Network {
                    ms,
                    kind,
                    status,
                    failed,
                }
            }
            CONSOLE => {
                // Runtime.enable can replay calls from before approval.
                if !meta.timestamp.is_some_and(|t| t >= self.since) {
                    return;
                }
                let level = [
                    "log", "info", "debug", "warning", "error", "assert", "trace",
                ]
                .into_iter()
                .find(|&k| k == meta.kind)
                .unwrap_or("other");
                self.warnings += u64::from(level == "warning");
                self.errors += u64::from(matches!(level, "error" | "assert"));
                Event::Console {
                    ms,
                    level,
                    arguments: meta.args.map_or(0, |a| a.len()),
                }
            }
            _ => return,
        };
        self.total += 1;
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(event);
    }

    pub(in crate::browser) fn snapshot(&self) -> Value {
        json!({"enabled":true,"total":self.total,"failed":self.failed,"warnings":self.warnings,
            "errors":self.errors,"skipped":self.skipped,"recent":self.recent})
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::browser) enum Domain {
    Network,
    Console,
}

pub(super) struct Monitor {
    page: Page,
    view: ICoreWebView2,
    domain: Domain,
    subscriptions: Vec<(ICoreWebView2DevToolsProtocolEventReceiver, i64)>,
    counter: Rc<RefCell<Option<Counter>>>,
}

impl Monitor {
    fn subscribe(&mut self, method: &'static str, name: PCWSTR) -> windows::core::Result<()> {
        let weak = Rc::downgrade(&self.counter);
        let page = self.page.clone();
        let mut token = 0;
        // SAFETY: all callbacks run on the view's STA. The receiver holds only a weak
        // reference to the counter, never the view or its owning grant.
        unsafe {
            let receiver = self.view.GetDevToolsProtocolEventReceiver(name)?;
            receiver.add_DevToolsProtocolEventReceived(
                &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                    if !page.current() {
                        return Ok(());
                    }
                    let (Some(counter), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut slot = counter.borrow_mut();
                    let Some(counts) = slot.as_mut() else {
                        return Ok(());
                    };
                    let Some(ms) = counts.admit() else {
                        return Ok(());
                    };
                    let mut ptr = PWSTR::null();
                    args.ParameterObjectAsJson(&mut ptr)?;
                    let _buffer = CoTaskMemPWSTR::from(ptr);
                    if !ptr.is_null() {
                        let wide = ptr.as_wide();
                        if wide.len() <= 16 * 1024
                            && let Ok(data) = String::from_utf16(wide)
                        {
                            counts.record(method, &data, ms);
                            return Ok(());
                        }
                    }
                    counts.skipped += 1;
                    Ok(())
                })),
                &mut token,
            )?;
            self.subscriptions.push((receiver, token));
        }
        Ok(())
    }

    fn listen(&mut self) -> windows::core::Result<()> {
        match self.domain {
            Domain::Network => {
                self.subscribe(RESPONSE, w!("Network.responseReceived"))?;
                self.subscribe(FAILED, w!("Network.loadingFailed"))
            }
            Domain::Console => self.subscribe(CONSOLE, w!("Runtime.consoleAPICalled")),
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.counter.take();
        for (receiver, token) in self.subscriptions.drain(..) {
            // SAFETY: removed on the same thread and receiver as registration.
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
        let disable = match self.domain {
            Domain::Network => w!("Network.disable"),
            Domain::Console => w!("Runtime.disable"),
        };
        local(&self.view, disable, json!({}), |_| {});
    }
}

impl Session {
    pub(in crate::browser) fn monitor(
        &mut self,
        view: &wry::WebView,
        domain: Domain,
        enabled: Option<bool>,
        reply: Reply,
    ) -> bool {
        let slot = match domain {
            Domain::Network => &mut self.network,
            Domain::Console => &mut self.console,
        };
        if enabled == Some(false) {
            *slot = None;
            let _ = reply.send(r#"{"enabled":false}"#.into());
            return true;
        }
        if let Some(monitor) = slot
            && let Some(counter) = monitor.counter.borrow().as_ref()
        {
            let _ = reply.send(counter.snapshot().to_string());
            return true;
        }
        *slot = None;
        let mut monitor = Box::new(Monitor {
            page: self.page.clone(),
            view: view.webview(),
            domain,
            subscriptions: Vec::with_capacity(2),
            counter: Rc::default(),
        });
        const ERROR: &str = r#"{"error":"WebView2 could not start diagnostics."}"#;
        if monitor.listen().is_err() {
            let _ = reply.send(ERROR.into());
            return true;
        }
        let (enable, params) = match domain {
            Domain::Network => (w!("Network.enable"), network_params()),
            Domain::Console => (w!("Runtime.enable"), json!({})),
        };
        let weak = Rc::downgrade(&monitor.counter);
        let started = local(&monitor.view, enable, params, move |result| {
            if result.is_some()
                && let Some(counter) = weak.upgrade()
            {
                let counts = Counter::default();
                let initial = counts.snapshot();
                counter.replace(Some(counts));
                let _ = reply.send(initial.to_string());
            } else {
                let _ = reply.send(ERROR.into());
            }
        });
        if started {
            *slot = Some(monitor);
        }
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_metadata_excludes_payloads_and_console_history() {
        let mut counter = Counter {
            since: 10.,
            ..Default::default()
        };
        counter.observe_raw(CONSOLE, r#"{"type":"error","timestamp":9,"args":[]}"#);
        counter.observe_raw(CONSOLE, r#"{"type":"warning","timestamp":11,"args":[{"value":"private"},{}],"stackTrace":"private"}"#);
        counter.observe_raw(CONSOLE, r#"{"type":"private","timestamp":12,"args":[]}"#);
        counter.observe_raw(RESPONSE, r#"{"type":"XHR","response":{"status":401,"url":"https://example.org/?private","headers":{"Authorization":"private"},"body":"private"}}"#);
        counter.observe_raw(FAILED, r#"{"type":"private","errorText":"private"}"#);
        let data = counter.snapshot();
        assert_eq!(data["total"], 4);
        assert_eq!(data["failed"], 1);
        assert_eq!(data["errors"], 1);
        assert_eq!(data["warnings"], 1);
        assert_eq!(data["recent"][0]["arguments"], 2);
        assert_eq!(data["recent"][2]["status"], 401);
        assert_eq!(data["recent"][3]["failed"], true);
        assert!(!data.to_string().contains("private"));
    }

    #[test]
    fn diagnostics_bound_recent_events_and_parse_work() {
        let mut counter = Counter::default();
        for status in 200..240 {
            counter.observe_raw(
                RESPONSE,
                &json!({"type":"Fetch","response":{"status":status}}).to_string(),
            );
        }
        counter.observe_raw(RESPONSE, &" ".repeat(16385));
        counter.observe_raw(RESPONSE, "{}");
        let data = counter.snapshot();
        assert_eq!(data["total"], 40);
        assert_eq!(data["recent"].as_array().unwrap().len(), 32);
        assert_eq!(data["recent"][0]["status"], 208);
        assert_eq!(data["skipped"], 2);
    }
}
