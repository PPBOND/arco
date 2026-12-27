//! Choosing in the page itself what a comment is about, for a page with a right-click menu of its
//! own. Chromium marks what is under the pointer and takes the click, as its inspector does. The
//! page notices neither.
use super::{DESCRIBE, Inbox, Selection, WebQuote, image::call};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{cell::Cell, rc::Rc};
use webview2_com::{
    DevToolsProtocolEventReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2DevToolsProtocolEventReceiver},
    take_pwstr,
};
use windows::core::{PWSTR, Result, w};
use wry::WebViewExtWindows;

pub(in crate::browser) struct Picking {
    view: ICoreWebView2,
    events: Vec<(ICoreWebView2DevToolsProtocolEventReceiver, i64)>,
    pick: Rc<Pick>,
}

struct Pick {
    over: Cell<bool>,
    inbox: Inbox,
    wake: cpui::Waker,
}

impl Pick {
    fn finish(&self, selection: Option<Selection>) {
        if !self.over.replace(true) {
            if selection.is_some() {
                self.inbox.set(selection);
            }
            self.wake.wake();
        }
    }

    // Removing the event handlers cannot cancel DevTools calls already in flight.
    fn then(
        self: &Rc<Self>,
        next: impl FnOnce(&Rc<Self>, Value) -> Result<()> + 'static,
    ) -> impl FnOnce(Value) + 'static {
        let pick = self.clone();
        move |reply| {
            if !pick.over.get() && (reply.is_null() || next(&pick, reply).is_err()) {
                pick.finish(None);
            }
        }
    }
}

impl Picking {
    pub(in crate::browser) fn start(
        view: &wry::WebView,
        inbox: Inbox,
        wake: cpui::Waker,
    ) -> Result<Self> {
        let mut picking = Self {
            view: view.webview(),
            events: Vec::new(),
            pick: Rc::new(Pick {
                over: Cell::new(false),
                inbox,
                wake,
            }),
        };
        let view = &picking.view;
        for (name, picks) in [
            (w!("Overlay.inspectNodeRequested"), true),
            (w!("Overlay.inspectModeCanceled"), false),
        ] {
            let pick = picking.pick.clone();
            let mut token = 0;
            // SAFETY: the receiver, the handler and the view share this thread. The handler takes
            // the view from the event, so that neither keeps the other.
            unsafe {
                let receiver = view.GetDevToolsProtocolEventReceiver(name)?;
                receiver.add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(
                        move |view, args| {
                            if pick.over.get() {
                                return Ok(());
                            }
                            let (Some(view), Some(args), true) = (view, args, picks) else {
                                pick.finish(None);
                                return Ok(());
                            };
                            let mut params = PWSTR::null();
                            args.ParameterObjectAsJson(&mut params)
                                .and_then(|()| {
                                    let params: Value = serde_json::from_str(&take_pwstr(params))
                                        .unwrap_or_default();
                                    describe(&view, &params["backendNodeId"], &pick)
                                })
                                .inspect_err(|_| pick.finish(None))
                        },
                    )),
                    &mut token,
                )?;
                picking.events.push((receiver, token));
            }
        }
        // Each domain has to be on before the next one is asked.
        let next = view.clone();
        let enable = picking.pick.then(move |pick, _| {
            let last = next.clone();
            let inspect = pick.then(move |pick, _| {
                let fill = json!({"r":10,"g":132,"b":255,"a":0.16});
                let mode = json!({"mode":"searchForNode","highlightConfig":{
                    "contentColor":fill,"paddingColor":fill,
                    "contentOutlineColor":{"r":10,"g":132,"b":255,"a":0.9}}});
                call(
                    &last,
                    w!("Overlay.setInspectMode"),
                    mode,
                    pick.then(|_, _| Ok(())),
                )
            });
            call(&next, w!("Overlay.enable"), json!({}), inspect)
        });
        call(view, w!("DOM.enable"), json!({}), enable)?;
        Ok(picking)
    }

    /// The user has chosen, or has given up.
    pub(in crate::browser) fn over(&self) -> bool {
        self.pick.over.get()
    }
}

impl Drop for Picking {
    fn drop(&mut self) {
        self.pick.over.set(true);
        for (receiver, token) in self.events.drain(..) {
            // SAFETY: added to this receiver on this thread.
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
        let none = json!({"mode":"none","highlightConfig":{}});
        let _ = call(&self.view, w!("Overlay.setInspectMode"), none, |_| {});
        let _ = call(
            &self.view,
            w!("Runtime.releaseObjectGroup"),
            json!({"objectGroup":"arco.comment"}),
            |_| {},
        );
        for domain in [w!("Overlay.disable"), w!("DOM.disable")] {
            let _ = call(&self.view, domain, json!({}), |_| {});
        }
    }
}

/// Asks the page what the element is about, and where it is.
fn describe(view: &ICoreWebView2, node: &Value, pick: &Rc<Pick>) -> Result<()> {
    let mut page = PWSTR::null();
    // SAFETY: the getter gives one buffer to take_pwstr.
    unsafe { view.Source(&mut page)? };
    let page = take_pwstr(page);
    let next = view.clone();
    let node = json!({"backendNodeId":node, "objectGroup":"arco.comment"});
    let resolved = pick.then(move |pick, found| {
        let object = &found["object"]["objectId"];
        let ask = json!({"objectId":object,"functionDeclaration":DESCRIBE,
            "arguments":[{"objectId":object}],"returnByValue":true});
        let described = pick.then(move |pick, answer| {
            let answer = <(f32, f32, f32, String)>::deserialize(&answer["result"]["value"]);
            pick.finish(answer.ok().map(|(left, top, bottom, text)| Selection {
                point: Default::default(),
                page,
                quote: Some(WebQuote::Text(text)),
                place: Some([left, top, bottom]),
            }));
            Ok(())
        });
        call(&next, w!("Runtime.callFunctionOn"), ask, described)
    });
    call(view, w!("DOM.resolveNode"), node, resolved)
}

#[test]
fn cancelled_pick_ignores_late_devtools_results() {
    let pick = Rc::new(Pick {
        over: Cell::new(false),
        inbox: Inbox::default(),
        wake: cpui::Waker::new(|| {}),
    });
    let late = pick.then(|_, _| panic!("cancelled pick resumed"));
    pick.finish(None);
    late(json!({}));
}
