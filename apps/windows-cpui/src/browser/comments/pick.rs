//! Choosing in the page itself what a comment is about, for a page with a right-click menu of its
//! own. Chromium marks what is under the pointer and takes the click, as its inspector does. The
//! page notices neither.
use super::{DESCRIBE, Inbox, Selection, WebQuote, image::call};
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
    over: Rc<Cell<bool>>,
}

impl Picking {
    pub(in crate::browser) fn start(
        view: &wry::WebView,
        inbox: Inbox,
        wake: cpui::Waker,
    ) -> Result<Self> {
        let view = view.webview();
        let over = Rc::new(Cell::new(false));
        let mut events = Vec::new();
        for (name, picks) in [
            (w!("Overlay.inspectNodeRequested"), true),
            (w!("Overlay.inspectModeCanceled"), false),
        ] {
            let (inbox, wake, over) = (inbox.clone(), wake.clone(), over.clone());
            let mut token = 0;
            // SAFETY: the receiver, the handler and the view share this thread. The handler takes
            // the view from the event, so that neither keeps the other.
            unsafe {
                let receiver = view.GetDevToolsProtocolEventReceiver(name)?;
                receiver.add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(
                        move |view, args| {
                            let (Some(view), Some(args), true) = (view, args, picks) else {
                                over.set(true);
                                wake.wake();
                                return Ok(());
                            };
                            let mut params = PWSTR::null();
                            args.ParameterObjectAsJson(&mut params)?;
                            let params: Value =
                                serde_json::from_str(&take_pwstr(params)).unwrap_or_default();
                            let (inbox, wake, over) = (inbox.clone(), wake.clone(), over.clone());
                            describe(&view, &params["backendNodeId"], move |picked| {
                                inbox.set(picked);
                                over.set(true);
                                wake.wake();
                            })
                        },
                    )),
                    &mut token,
                )?;
                events.push((receiver, token));
            }
        }
        // Each domain has to be on before the next one is asked.
        let next = view.clone();
        call(&view, w!("DOM.enable"), json!({}), move |_| {
            let last = next.clone();
            let _ = call(&next, w!("Overlay.enable"), json!({}), move |_| {
                let fill = json!({"r":10,"g":132,"b":255,"a":0.16});
                let mode = json!({"mode":"searchForNode","highlightConfig":{
                    "contentColor":fill,"paddingColor":fill,
                    "contentOutlineColor":{"r":10,"g":132,"b":255,"a":0.9}}});
                let _ = call(&last, w!("Overlay.setInspectMode"), mode, |_| {});
            });
        })?;
        Ok(Self { view, events, over })
    }

    /// The user has chosen, or has given up.
    pub(in crate::browser) fn over(&self) -> bool {
        self.over.get()
    }
}

impl Drop for Picking {
    fn drop(&mut self) {
        for (receiver, token) in self.events.drain(..) {
            // SAFETY: added to this receiver on this thread.
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
        let none = json!({"mode":"none","highlightConfig":{}});
        let _ = call(&self.view, w!("Overlay.setInspectMode"), none, |_| {});
        for domain in [w!("Overlay.disable"), w!("DOM.disable")] {
            let _ = call(&self.view, domain, json!({}), |_| {});
        }
    }
}

/// Asks the page what the element is about, and where it is.
fn describe(
    view: &ICoreWebView2,
    node: &Value,
    done: impl FnOnce(Option<Selection>) + 'static,
) -> Result<()> {
    let mut page = PWSTR::null();
    // SAFETY: the getter gives one buffer to take_pwstr.
    unsafe { view.Source(&mut page)? };
    let page = take_pwstr(page);
    let next = view.clone();
    let node = json!({"backendNodeId":node});
    call(view, w!("DOM.resolveNode"), node, move |found| {
        let object = &found["object"]["objectId"];
        let ask = json!({"objectId":object,"functionDeclaration":DESCRIBE,
            "arguments":[{"objectId":object}],"returnByValue":true});
        let asked = call(&next, w!("Runtime.callFunctionOn"), ask, move |answer| {
            let answer = answer["result"]["value"].clone();
            let answer = serde_json::from_value::<(f32, f32, f32, String)>(answer);
            done(answer.ok().map(|(left, top, bottom, text)| Selection {
                point: Default::default(),
                page,
                quote: Some(WebQuote::Text(text)),
                place: Some([left, top, bottom]),
            }));
        });
        // Nothing is left to wait for if the page has gone.
        drop(asked);
    })
}
