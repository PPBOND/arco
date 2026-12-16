//! Read an already loaded image from the inspected frame. Never fetch the URL
//! again with the user's cookies or let a page choose a local file to attach.
use arco_proto::ContentBlock;
use serde_json::{Value, json};
use std::sync::mpsc;
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2,
};
use windows::core::{HSTRING, PCWSTR, w};
use wry::WebViewExtWindows;

const MAX_BYTES: usize = 6 * 1024 * 1024;
pub(super) const MAX_ENCODED: usize = MAX_BYTES / 3 * 4;
fn attachment(data: &str) -> Option<ContentBlock> {
    use base64::Engine;
    if data.len() > MAX_ENCODED {
        return None;
    }
    let header = base64::engine::general_purpose::STANDARD
        .decode(data.get(..16)?)
        .ok()?;
    let mime = match header.as_slice() {
        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => "image/webp",
        _ => return None,
    };
    Some(ContentBlock::Image {
        mime_type: mime.into(),
        data: Some(data.into()),
        uri: None,
    })
}

pub(super) fn call(
    view: &ICoreWebView2,
    method: PCWSTR,
    params: Value,
    done: impl FnOnce(Value) + 'static,
) -> windows::core::Result<()> {
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, response| {
            done(if status.is_ok() {
                serde_json::from_str(&response).unwrap_or_default()
            } else {
                Value::Null
            });
            Ok(())
        }));
    // SAFETY: fixed method names, valid JSON and a live controller on its UI thread.
    unsafe { view.CallDevToolsProtocolMethod(method, &HSTRING::from(params.to_string()), &handler) }
}

// Page.getResourceContent requires the Page domain only for this request.
// Balance enable even when the resource disappeared or the dialog closed.
struct Page(ICoreWebView2);
impl Drop for Page {
    fn drop(&mut self) {
        let _ = call(&self.0, w!("Page.disable"), json!({}), |_| {});
    }
}

pub(super) fn cached(view: &wry::WebView, url: &str) -> Option<mpsc::Receiver<ContentBlock>> {
    let (tx, rx) = mpsc::channel();
    if url.starts_with("data:image/") {
        let (_, data) = url.split_once(";base64,")?;
        tx.send(attachment(data)?).ok()?;
        return Some(rx);
    }
    if !crate::browser::allowed(url) && !url.starts_with("blob:") {
        return None;
    }
    let child = view.webview();
    let url = url.to_owned();
    call(
        &view.webview(),
        w!("Page.getResourceTree"),
        json!({}),
        move |tree| {
            let root = &tree["frameTree"];
            let Some(id) = root["frame"]["id"].as_str() else {
                return;
            };
            if !root["resources"].as_array().is_some_and(|items| {
                items.iter().any(|r| {
                    r["url"] == url
                        && r["type"] == "Image"
                        && r["contentSize"].as_u64().unwrap_or(0) <= MAX_BYTES as u64
                })
            }) {
                return;
            }
            let request = json!({"frameId":id,"url":url});
            read_resource(child, request, tx);
        },
    )
    .ok()?;
    Some(rx)
}

fn read_resource(view: ICoreWebView2, request: Value, tx: mpsc::Sender<ContentBlock>) {
    let child = view.clone();
    let _ = call(&view, w!("Page.enable"), json!({}), move |enabled| {
        if enabled.is_null() {
            return;
        }
        let page = Page(child.clone());
        let _ = call(&child, w!("Page.getResourceContent"), request, move |res| {
            drop(page);
            if res["base64Encoded"] == true
                && let Some(image) = res["content"].as_str().and_then(attachment)
            {
                let _ = tx.send(image);
            }
        });
    });
}
