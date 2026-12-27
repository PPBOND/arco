//! The page has no IPC bridge. Only a native WebView2 menu command can
//! transfer a selection to the main window's review composer.
use super::{Conversation, Ui, Url, WebViewExtWindows, assets};
use crate::instance::ScopedKey;
use crate::review::{Draft, Edit, WebQuote};
use arco_proto::ContentBlock;
use std::{cell::Cell, rc::Rc};
use webview2_com::{
    ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE,
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_SELECTED_TEXT, ICoreWebView2_11,
        ICoreWebView2ContextMenuTarget, ICoreWebView2Environment9,
    },
    take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR, Result};
mod image;
mod pick;
#[cfg(test)]
mod tests;
pub(super) use pick::Picking;

/// Page scripts that say what lies at a place. See the files.
const DESCRIBE: &str = include_str!("comments/target.js");
const AT_POINT: &str = include_str!("comments/point.js");

pub(super) type Inbox = Rc<Cell<Option<Selection>>>;
pub(crate) struct Selection {
    pub(crate) point: windows::Win32::Foundation::POINT,
    pub(crate) page: String,
    /// None for what lies under the pointer. The page is asked for its words.
    pub(crate) quote: Option<WebQuote>,
    /// The left, top and bottom edge in the page, in device pixels, if known.
    pub(crate) place: Option<[f32; 3]>,
}

fn source(value: &str) -> Option<String> {
    if value.len() > 8192 {
        return None;
    }
    let mut url = Url::parse(value).ok().filter(super::allowed_url)?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

/// What the right click is about: the selected words, a picture, or what lies under the pointer.
/// An online document is editable as a whole, so that says nothing.
fn selection(target: &ICoreWebView2ContextMenuTarget) -> Result<Selection> {
    let mut kind = Default::default();
    let mut value = PWSTR::null();
    // SAFETY: use the event's target synchronously on its UI thread. Each
    // successful string getter transfers one CoTaskMem buffer to take_pwstr.
    unsafe {
        target.Kind(&mut kind)?;
        let quote = match kind {
            COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_SELECTED_TEXT => {
                target.SelectionText(&mut value)?;
                let text = take_pwstr(value);
                let mut chars = text.trim().chars();
                let mut quote: String = chars.by_ref().take(8192).collect();
                if chars.next().is_some() {
                    quote.push('…');
                }
                (!quote.is_empty()).then_some(WebQuote::Text(quote))
            }
            COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE => {
                target.SourceUri(&mut value)?;
                let mut source = take_pwstr(value);
                if source.len() > image::MAX_ENCODED + 128 {
                    source = String::new();
                }
                Some(WebQuote::Image(source))
            }
            _ => None,
        };
        target.PageUri(&mut value)?;
        Ok(Selection {
            point: Default::default(),
            page: take_pwstr(value),
            quote,
            place: None,
        })
    }
}

pub(super) fn install(view: &wry::WebView, inbox: Inbox, wake: cpui::Waker) -> Result<()> {
    let webview = view.webview().cast::<ICoreWebView2_11>()?;
    let env = view.environment().cast::<ICoreWebView2Environment9>()?;
    let current = Inbox::default();
    let clicked = current.clone();
    let mut token = 0;
    // SAFETY: these objects share the WebView's STA. Allocate one menu item
    // per view. Neither handler retains its own COM event source.
    unsafe {
        let item = env.CreateContextMenuItem(
            &HSTRING::from(assets::t("review.add")),
            None,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )?;
        item.add_CustomItemSelected(
            &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                inbox.set(clicked.take());
                wake.wake();
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                current.set(None);
                if let Some(args) = args {
                    let mut pick = selection(&args.ContextMenuTarget()?)?;
                    args.Location(&mut pick.point)?;
                    current.set(Some(pick));
                    args.MenuItems()?.InsertValueAtIndex(0, &item)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

pub(crate) struct Editor {
    thread: String,
    generation: u64,
    page: String,
    quote: WebQuote,
    image: Option<ContentBlock>,
    preview: Option<crate::document::Picture>,
    loading: Option<std::sync::mpsc::Receiver<ContentBlock>>,
    started: std::time::Instant,
    attach: bool,
    text: String,
    opened: bool,
    anchor: cpui::Rect,
    measuring: Option<std::sync::mpsc::Receiver<Found>>,
    pub(super) bounds: Option<cpui::Rect>,
    editing: Option<String>,
}

/// Where the page says that the comment belongs, and the words there if they were asked for.
struct Found {
    anchor: Option<cpui::Rect>,
    text: Option<String>,
}

/// The window's place for the edges of something in the page, as far as it shows.
fn anchor(
    [left, top, bottom]: [f32; 3],
    (x, y, w, h): (i32, i32, u32, u32),
    scale: f32,
) -> Option<cpui::Rect> {
    let top = top.clamp(0., h as f32);
    let bottom = bottom.clamp(0., h as f32);
    (bottom > top).then(|| {
        cpui::Rect::new(
            (x as f32 + left.clamp(0., w as f32)) / scale + 8.,
            (y as f32 + top) / scale - 6.,
            1.,
            (bottom - top) / scale + 12.,
        )
    })
}

// The native menu gives the pointer, which can be on the first line of a
// multi-line selection. Ask the page for the rest and bound it to this WebView.
fn measure(
    view: &wry::WebView,
    quote: Option<&WebQuote>,
    (x, y): (i32, i32),
    bounds: (i32, i32, u32, u32),
    scale: f32,
) -> Option<std::sync::mpsc::Receiver<Found>> {
    let edges = |target: &str| {
        format!(
            r#"(()=>{{
            const d=devicePixelRatio, target={target};
            const r=target?.getBoundingClientRect();
            return r && r.height>0 ? [r.left*d,r.top*d,r.bottom*d,null] : null;
        }})()"#
        )
    };
    let script = match quote {
        None => format!("({AT_POINT})({x}/devicePixelRatio,{y}/devicePixelRatio,{DESCRIBE})"),
        Some(WebQuote::Image(_)) => {
            let picture = "document.elementFromPoint(X/d,Y/d)?.closest('img')";
            let picture = picture.replace('X', &x.to_string());
            edges(&picture.replace('Y', &y.to_string()))
        }
        Some(WebQuote::Text(_)) => {
            edges("getSelection()?.rangeCount ? getSelection().getRangeAt(0) : null")
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    view.evaluate_script_with_callback(&script, move |result| {
        let found = serde_json::from_str::<(f32, f32, f32, Option<String>)>(&result);
        if let Ok((left, top, bottom, text)) = found {
            let anchor = anchor([left, top, bottom], bounds, scale);
            let _ = tx.send(Found { anchor, text });
        }
    })
    .ok()?;
    Some(rx)
}

impl Editor {
    fn new(app: &Conversation, page: String, quote: WebQuote) -> Self {
        Self {
            thread: app.draft_owner().to_owned(),
            generation: app.generation,
            page,
            quote,
            text: String::new(),
            image: None,
            preview: None,
            started: std::time::Instant::now(),
            loading: None,
            attach: true,
            opened: false,
            anchor: cpui::Rect::default(),
            measuring: None,
            bounds: None,
            editing: None,
        }
    }

    fn current(&self, app: &Conversation) -> bool {
        self.generation == app.generation && self.thread == app.draft_owner()
    }

    fn found(&mut self, Found { anchor, text }: Found) {
        if let Some(anchor) = anchor {
            self.anchor = anchor;
        }
        if let (WebQuote::Text(quote), Some(text)) = (&mut self.quote, text) {
            *quote = text;
        }
    }

    fn content(&mut self, ui: &mut Ui<'_>, app: &Conversation) -> Option<Edit> {
        self.header(ui);
        let image = matches!(self.quote, WebQuote::Image(_));
        if image && self.editing.is_none() {
            let supported = app
                .attachment_agent()
                .is_some_and(|a| a.capabilities.image_input);
            ui.row()
                .w_fill()
                .min_h(44)
                .gap(10)
                .items_center()
                .children(|ui| self.image_option(ui, supported));
        }
        let waiting = app.drafts_send_blocked(&self.thread)
            || app.product.pending_sends.contains(&self.thread);
        if waiting {
            ui.text(assets::t("item.pending")).text_sm().muted();
        }
        let blocked = self.loading.is_some() || waiting;
        Conversation::comment_editor(
            ui,
            &mut self.text,
            crate::review::Destination::Composer {
                focus: !self.opened,
                hint: match &self.quote {
                    WebQuote::Image(_) => "links.imageHint",
                    WebQuote::Text(text) if text.is_empty() => "links.pageHint",
                    WebQuote::Text(_) => "links.passageHint",
                },
                editing: self.editing.is_some(),
            },
            blocked,
        )
    }

    fn header(&self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let (label, badge) = match &self.quote {
            WebQuote::Text(text) if text.is_empty() => {
                let name = crate::document::image_name(&self.page);
                let name = if name.is_empty() { &self.page } else { name };
                (name.to_owned(), assets::t("links.wholePage").to_owned())
            }
            WebQuote::Text(text) => {
                let snippet = text.split_whitespace().collect::<Vec<_>>().join(" ");
                (
                    format!("“{snippet}”"),
                    assets::t("links.quoteCount").replace("{}", &text.chars().count().to_string()),
                )
            }
            WebQuote::Image(url) => {
                let file = crate::document::image_name(url);
                (
                    if file.is_empty() {
                        assets::t("item.image").into()
                    } else {
                        file.to_owned()
                    },
                    assets::t("item.image").to_owned(),
                )
            }
        };
        ui.row()
            .w_fill()
            .px(2)
            .items_center()
            .gap(6)
            .children(|ui| {
                let icon = assets::icon_color_at(
                    ui,
                    "message-square-text",
                    false,
                    theme.muted_foreground,
                    14.,
                );
                ui.image(&icon).size(14, 14);
                ui.text(label)
                    .text_size(12.5)
                    .font_medium()
                    .truncate()
                    .w_fill()
                    .tooltip(format!("{}\n{}", self.page, self.quote.preview()));
                ui.row()
                    .px(6)
                    .py(2)
                    .rounded(5)
                    .bg(theme.foreground.alpha(0.06))
                    .children(|ui| {
                        ui.text(badge).text_size(11.).muted();
                    });
            });
    }

    fn image_option(&mut self, ui: &mut Ui<'_>, supported: bool) {
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if self.started.elapsed().as_secs() < 3 =>
                {
                    ui.text(assets::t("common.loading")).text_sm().muted();
                    ui.request_repaint_after(std::time::Duration::from_millis(40));
                    return;
                }
                result => {
                    self.image = result.ok();
                    self.loading = None;
                }
            }
        }
        if supported
            && let Some(ContentBlock::Image {
                mime_type,
                data: Some(data),
                ..
            }) = &self.image
        {
            // Use the conversation's asynchronous decoder once per comment.
            let picture = self
                .preview
                .get_or_insert_with(|| crate::document::Picture::Encoded {
                    mime: mime_type.clone(),
                    data: data.clone(),
                });
            if let Some((bitmap, _)) = picture.frame(std::time::Instant::now(), ui.waker()) {
                let (w, h) = bitmap.size();
                let scale = (76. / w as f32).min(44. / h as f32).min(1.);
                ui.image(&bitmap).size(w as f32 * scale, h as f32 * scale);
            } else if let Some(delay) = picture.retry() {
                ui.request_repaint_after(delay);
            }
            ui.checkbox(&mut self.attach, assets::t("links.attachImage"));
        } else {
            self.attach = false;
            ui.text(assets::t("links.sourceOnly"))
                .text_sm()
                .muted()
                .w_fill();
        }
    }
}

impl Conversation {
    pub(crate) fn receive_web_comment(&mut self, ui: &mut Ui<'_>) {
        let Some(tab) = self.browser.as_ref().and_then(|b| b.tabs.get(b.active)) else {
            return;
        };
        let Some(pick) = tab.comment.take() else {
            return;
        };
        self.start_page_comment(ui, pick);
    }

    pub(crate) fn start_page_comment(&mut self, ui: &mut Ui<'_>, mut pick: Selection) {
        let Some(tab) = self.browser.as_ref().and_then(|b| b.tabs.get(b.active)) else {
            return;
        };
        let Some(view) = tab.view.as_ref() else {
            return;
        };
        if view.url().ok().as_deref() != Some(pick.page.as_str()) {
            return;
        }
        let Some(page) = source(&pick.page) else {
            return;
        };
        // A preview's comment names the file on the conversation's host, which the agent can
        // read, rather than the page's private address.
        let file = |url: String| {
            if super::preview::preview_address(&url) {
                self.browser
                    .as_ref()?
                    .previews
                    .shown(&url)
                    .map(|shown| shown.path)
            } else {
                Some(url)
            }
        };
        let Some(page) = file(page) else {
            return;
        };
        let mut loading = None;
        if let Some(WebQuote::Image(url)) = &mut pick.quote {
            if self
                .attachment_agent()
                .is_some_and(|a| a.capabilities.image_input)
            {
                loading = image::cached(view, url);
            }
            *url = source(url)
                .and_then(file)
                .unwrap_or_else(|| assets::t("item.image").into());
        }
        let scale = ui.scale_factor();
        let (left, top, _, _) = tab.bounds.unwrap_or_default();
        let at = (
            (left + pick.point.x) as f32 / scale,
            (top + pick.point.y) as f32 / scale,
        );
        let mut editor = Editor::new(self, page, WebQuote::Text(String::new()));
        editor.loading = loading;
        // Only a valid new selection in the same draft carries the unfinished comment.
        if let Some(before) = self.web_comment.take()
            && before.editing.is_none()
            && before.current(self)
        {
            editor.text = before.text;
        }
        let _ = view.focus_parent();
        ui.clear_focus();
        editor.anchor = cpui::Rect::new(at.0 + 10., at.1 - 16., 1., 40.);
        if let Some(bounds) = tab.bounds {
            if let Some(place) = pick.place {
                editor.anchor = anchor(place, bounds, scale).unwrap_or(editor.anchor);
            } else {
                let point = (pick.point.x, pick.point.y);
                editor.measuring = measure(view, pick.quote.as_ref(), point, bounds, scale);
            }
        }
        if let Some(quote) = pick.quote {
            editor.quote = quote;
        }
        self.product.composer.request_focus = false;
        self.web_comment = Some(Box::new(editor));
    }

    pub(crate) fn edit_web_comment(&mut self, ui: &mut Ui<'_>, draft: Draft, anchor: cpui::Rect) {
        let (id, page, quote, text) = match draft {
            Draft::Web {
                id,
                page,
                quote,
                text,
            } => (id, page, quote, text),
            Draft::File {
                note,
                agent_path,
                turn,
                ..
            } => {
                let mut label = format!(
                    "{} · {}",
                    crate::document::image_name(&note.path),
                    crate::review::describe(&note)
                );
                if let Some(turn) = turn {
                    label.push_str(&format!(" · {}", turn.label()));
                }
                (note.id, agent_path, WebQuote::Text(label), note.text)
            }
        };
        let mut editor = Editor::new(self, page, quote);
        editor.text = text;
        editor.editing = Some(id);
        editor.anchor = anchor;
        ui.clear_focus();
        self.product.composer.request_focus = false;
        self.web_comment = Some(Box::new(editor));
    }

    pub(crate) fn web_comment_card(&mut self, ui: &mut Ui<'_>) {
        let Some(mut form) = self.web_comment.take() else {
            return;
        };
        let outside = ui.input().pressed
            && ui
                .input()
                .pointer
                .is_some_and(|(x, y)| form.bounds.is_some_and(|rect| !rect.contains(x, y)));
        if !form.current(self)
            || (form.editing.is_none() && !self.browser_open())
            || (form.opened && outside)
            || (ui.input().preedit.is_empty() && ui.take_key(cpui::Key::Escape))
        {
            return;
        }
        if let Some(rx) = form.measuring.take() {
            match rx.try_recv() {
                Ok(found) => form.found(found),
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if form.started.elapsed().as_millis() < 160 =>
                {
                    form.measuring = Some(rx);
                    self.web_comment = Some(form);
                    ui.request_repaint_after(std::time::Duration::from_millis(12));
                    return;
                }
                // A busy page can still say what the comment is about.
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if form.started.elapsed().as_secs() < 3 =>
                {
                    form.measuring = Some(rx);
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                }
                _ => {}
            }
        }
        let (action, bounds) = ui.scoped_key("web-comment-card", |ui| {
            crate::review::card(ui, form.anchor, None, |ui| form.content(ui, self))
        });
        form.opened = true;
        if bounds.w > 0. && bounds.h > 0. {
            form.bounds = Some(bounds);
        }
        match action {
            None => self.web_comment = Some(form),
            Some(Edit::Cancel) => {}
            Some(Edit::Save) => {
                if let Some(id) = form.editing {
                    if let Some(draft) = self
                        .product
                        .composer
                        .reviews
                        .get_mut(&form.thread)
                        .and_then(|items| items.iter_mut().find(|item| item.id() == id))
                    {
                        let text = match draft {
                            Draft::Web { text, .. } => text,
                            Draft::File { note, .. } => &mut note.text,
                        };
                        *text = form.text.trim().into();
                        self.mark_draft(&form.thread);
                        if form.thread == self.selected {
                            self.sync_turn_notes();
                        }
                    }
                    return;
                }
                if form.attach
                    && let Some(image) = form.image
                {
                    self.product
                        .composer
                        .attachments
                        .entry(form.thread.clone())
                        .or_default()
                        .push(image);
                }
                self.stage_comment(
                    form.thread,
                    Draft::Web {
                        id: uuid::Uuid::new_v4().to_string(),
                        page: form.page,
                        quote: form.quote,
                        text: form.text.trim().into(),
                    },
                );
                self.product.composer.request_focus = true;
            }
        }
    }
}

// A WebView2 child normally covers the CPUI surface beneath it. Exclude just
// the card from that child's region so the main window paints and receives
// input there. The rest of the live page stays visible without a screenshot.
// `round` cuts the lower corners to those of the panel around the page.
impl super::Tab {
    pub(super) fn clip(
        &mut self,
        card: Option<cpui::Rect>,
        round: [f32; 2],
        scale: f32,
    ) -> std::result::Result<(), String> {
        use windows::Win32::Graphics::Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_AND, RGN_DIFF,
            SetWindowRgn,
        };
        let (Some(view), Some((x, y, w, h))) = (&self.view, self.bounds) else {
            return Ok(());
        };
        let region = card.and_then(|rect| {
            let left = (rect.x * scale).floor() as i32 - x;
            let top = (rect.y * scale).floor() as i32 - y;
            let right = ((rect.x + rect.w) * scale).ceil() as i32 - x;
            let bottom = ((rect.y + rect.h) * scale).ceil() as i32 - y;
            (right > 0 && bottom > 0 && left < w as i32 && top < h as i32)
                .then_some([left, top, right, bottom, w as i32, h as i32])
        });
        let [left, right] = round.map(|radius| (radius * scale).round() as i32);
        let shape = (left > 0 || right > 0).then_some([left, right, w as i32, h as i32]);
        if region == self.cutout && shape == self.shape {
            return Ok(());
        }
        // SAFETY: both regions are created on the thread owning this child.
        // Windows takes ownership of the outer region only on success.
        unsafe {
            let outer = if region.is_some() || shape.is_some() {
                let full = CreateRectRgn(0, 0, w as i32, h as i32);
                let combine = |part: windows::Win32::Graphics::Gdi::HRGN, how| {
                    let ok = !full.is_invalid()
                        && !part.is_invalid()
                        && CombineRgn(Some(full), Some(full), Some(part), how).0 != 0;
                    if !part.is_invalid() {
                        let _ = DeleteObject(part.into());
                    }
                    ok
                };
                let mut ok = !full.is_invalid();
                if let Some([l, t, r, b, ..]) = region {
                    let radius = (24. * scale).round() as i32;
                    let cut = CreateRoundRectRgn(l, t, r + 1, b + 1, radius, radius);
                    ok &= combine(cut, RGN_DIFF);
                }
                if let Some([left, right, width, height]) = shape {
                    // It reaches past the sides that keep their corners.
                    let radius = left.max(right);
                    let from = if left > 0 { 0 } else { -radius };
                    let to = width + 1 + if right > 0 { 0 } else { radius };
                    let (d, top) = (2 * radius, -2 * radius);
                    let body = CreateRoundRectRgn(from, top, to, height + 1, d, d);
                    ok &= combine(body, RGN_AND);
                }
                if !ok {
                    if !full.is_invalid() {
                        let _ = DeleteObject(full.into());
                    }
                    return Err("Could not position the comment".into());
                }
                Some(full)
            } else {
                None
            };
            if SetWindowRgn(view.hwnd(), outer, true) == 0 {
                if let Some(handle) = outer {
                    let _ = DeleteObject(handle.into());
                }
                return Err("Could not update the page region".into());
            }
        }
        self.cutout = region;
        self.shape = shape;
        Ok(())
    }
}
