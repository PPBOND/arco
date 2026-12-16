//! Optional right-hand browser pane. Only a submitted URL creates a platform webview.
pub(super) mod comments;
pub(super) mod mcp;
#[cfg(test)]
mod test_view;
use super::{Conversation, assets, shell};
use cpui::{Rect, Ui};
use reqwest::Url;
use std::{cell::RefCell, path::PathBuf, rc::Rc};
use wry::{
    WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows,
    dpi::{PhysicalPosition, PhysicalSize},
};

const TABS: f32 = 38.;
const DOWNLOAD: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

/// Keep browser chrome and comment surfaces neutral without altering the chat theme.
pub(crate) fn chrome_theme(theme: cpui::Theme) -> cpui::Theme {
    let mut chrome = theme.with_base_color(cpui::BaseColor::Stone);
    let dark = chrome.is_dark();
    chrome.background = cpui::Color::hex(if dark { 0x191a1b } else { 0xf8f8f6 });
    chrome.surface = cpui::Color::hex(if dark { 0x262729 } else { 0xffffff });
    chrome.foreground = cpui::Color::hex(if dark { 0xf3f2ee } else { 0x282928 });
    chrome.muted_foreground = cpui::Color::hex(if dark { 0xb4b4b0 } else { 0x696b68 });
    chrome.border = chrome.foreground.alpha(if dark { 0.16 } else { 0.12 });
    chrome.radius = 9.;
    chrome.with_accent(chrome.foreground)
}

pub(super) fn allowed(value: &str) -> bool {
    Url::parse(value).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

fn address(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() || input.contains(['\r', '\n', '\t', '\\']) {
        return None;
    }
    let url = if input.contains("://") {
        Url::parse(input).ok()?
    } else {
        let mut url = Url::parse(&format!("https://{input}")).ok()?;
        if matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
            url.set_scheme("http").ok()?;
        }
        url
    };
    allowed(url.as_str()).then(|| url.into())
}

mod control;
mod pane;

#[derive(Default)]
struct Tab {
    view: Option<WebView>,
    comment: comments::Inbox,
    address: String,
    pending: Option<String>,
    updates: Rc<RefCell<Option<String>>>,
    bounds: Option<(i32, i32, u32, u32)>,
    hidden: bool,
    cutout: Option<[i32; 6]>,
    input_blocked: bool,
    editing: bool,
    checked_at: Option<std::time::Instant>,
    runtime_missing: bool,
    grant: Option<mcp::Grant>,
    navigated: std::sync::Arc<std::sync::atomic::AtomicU64>,
    title: Rc<RefCell<String>>,
    focus: bool,
    error: Option<String>,
}

struct Runtime {
    context: WebContext,
    environment: Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>,
}

pub(super) struct Browser {
    tabs: Vec<Tab>,
    expanded: bool,
    generation: u64,
    viewport: Option<Rect>,
    active: usize,
    // Keep the environment alive until after the last controller closes.
    context: Option<Runtime>,
    zh: bool,
}

impl Browser {
    fn new(zh: bool) -> Self {
        Self {
            tabs: Vec::new(),
            expanded: true,
            generation: 0,
            viewport: None,
            active: 0,
            context: None,
            zh,
        }
    }

    fn activate(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.grant = None;
        }
        if let Some(old) = self.tabs.get_mut(self.active) {
            old.hide();
        }
        self.active = index;
        self.tabs[index].focus = self.tabs[index].view.is_none();
    }

    fn add(&mut self, pending: Option<String>) {
        self.tabs.push(Tab {
            pending,
            ..Tab::default()
        });
        self.activate(self.tabs.len() - 1);
    }

    fn remove_active(&mut self) {
        self.tabs.remove(self.active);
        if self.tabs.is_empty() {
            self.context = None;
        } else {
            self.activate(self.active.min(self.tabs.len() - 1));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui<'_>) -> bool {
        // CPUI draws the toolbar itself. A click outside the native child
        // changes CPUI focus but Windows can still send keys to the page.
        if ui.input().pressed
            && let Some(view) = &self.tabs[self.active].view
        {
            let _ = view.focus_parent();
        }
        let zh = self.zh;
        let tr = |cn, en| if zh { cn } else { en };
        let mut new = !ui.has_overlay() && ui.shortcut_pressed(cpui::Shortcut::command('t'));
        let mut close = !ui.has_overlay() && ui.shortcut_pressed(cpui::Shortcut::command('w'));
        let mut selected = None;
        let count = self.tabs.len();
        let theme = ui.theme();
        let bar = theme.background;
        ui.column().fill().bg(bar).gap(0).children(|ui| {
            ui.row()
                .w_fill()
                .h(48)
                .drag_window()
                .pl(8)
                .pr(crate::chrome::CAPTION_WIDTH)
                .gap(3)
                .items_center()
                .children(|ui| {
                    let room = ui.available_width();
                    let slots = ((room - 108.) / 144.).floor().max(1.) as usize;
                    let visible = slots.min(count);
                    let start = self.active.saturating_sub(visible / 2).min(count - visible);
                    if visible < count
                        && room > 280.
                        && assets::button(ui, "arrow-left", tr("上一个标签页", "Previous tab"))
                    {
                        selected = Some((self.active + count - 1) % count);
                    }
                    for index in start..start + visible {
                        let tab = &self.tabs[index];
                        let url = Url::parse(&tab.address).ok();
                        let host = url
                            .as_ref()
                            .and_then(Url::host_str)
                            .unwrap_or(tr("新标签页", "New tab"));
                        let title = tab.title.borrow();
                        let name = if title.trim().is_empty() {
                            host
                        } else {
                            title.as_str()
                        };
                        let active = index == self.active;
                        ui.row()
                            .w_fill()
                            .h(32)
                            .gap(1)
                            .px(3)
                            .items_center()
                            .rounded(9)
                            .bg(if active { theme.surface } else { bar })
                            .border(1, theme.foreground.alpha(if active { 0.10 } else { 0. }))
                            .children(|ui| {
                                let mut small = theme;
                                small.control_height_sm = 25.;
                                small.font_size_sm = 12.5;
                                small.radius_sm = 7.;
                                ui.with_theme(small, |ui| {
                                    let icon = assets::icon_color_at(
                                        ui,
                                        "globe",
                                        false,
                                        if active {
                                            theme.foreground
                                        } else {
                                            theme.muted_foreground
                                        },
                                        14.,
                                    );
                                    if ui
                                        .button(name)
                                        .icon(&icon)
                                        .icon_size(14.)
                                        .small()
                                        .align_start()
                                        .ghost()
                                        .truncate()
                                        .w_fill()
                                        .tooltip(name)
                                        .clicked()
                                    {
                                        selected = Some(index);
                                    }
                                    if active {
                                        let cross = assets::icon_color_at(
                                            ui,
                                            "x",
                                            false,
                                            theme.muted_foreground,
                                            13.,
                                        );
                                        let label = tr("关闭标签页", "Close tab");
                                        close |= ui
                                            .button(label)
                                            .icon(&cross)
                                            .icon_only()
                                            .small()
                                            .ghost()
                                            .tooltip(label)
                                            .clicked();
                                    }
                                });
                            });
                    }
                    if visible < count
                        && assets::button(ui, "arrow-right", tr("下一个标签页", "Next tab"))
                    {
                        selected = Some((self.active + 1) % count);
                    }
                    new |= assets::button(ui, "plus", tr("新建标签页", "New tab"));
                    if assets::button(ui, "panel-right-close", tr("收起浏览器", "Hide browser"))
                    {
                        self.expanded = false;
                        ui.request_repaint();
                    }
                });
            if close || new || selected.is_some() {
                ui.request_repaint();
            }
            if close {
                self.remove_active();
            } else if new {
                self.add(None);
            } else if let Some(index) = selected
                && index != self.active
            {
                self.activate(index);
            }
            if self.tabs.is_empty() {
                return;
            }
            let tab = &mut self.tabs[self.active];
            if tab.view.is_some() || tab.pending.is_some() {
                ui.key(Rc::as_ptr(&tab.updates), |ui| tab.toolbar(ui, zh));
                crate::settings::divider(ui);
            }
            tab.pairing_bar(ui, zh);
            if let Some(error) = &tab.error {
                ui.row()
                    .w_fill()
                    .h(TABS)
                    .px(12)
                    .items_center()
                    .children(|ui| {
                        ui.text(error).w_fill().truncate().text_size(12.);
                    });
            }
            let (_, area) = ui
                .column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children_with_response(|ui| {
                    if tab.view.is_none() && tab.pending.is_none() {
                        ui.column()
                            .fill()
                            .px(24)
                            .gap(14)
                            .items_center()
                            .justify_center()
                            .children(|ui| {
                                let icon = assets::icon_color_at(
                                    ui,
                                    "globe",
                                    false,
                                    theme.muted_foreground,
                                    30.,
                                );
                                ui.row()
                                    .w(54)
                                    .h(54)
                                    .rounded(16)
                                    .items_center()
                                    .justify_center()
                                    .bg(theme.surface)
                                    .border(1, theme.border)
                                    .shadow_sm()
                                    .children(|ui| {
                                        ui.image(&icon).size(28, 28);
                                    });
                                ui.text(tr("浏览网页", "Browse the web"))
                                    .text_size(19.)
                                    .font_semibold();
                                ui.column().w_fill().max_w(416).children(|ui| {
                                    ui.key(Rc::as_ptr(&tab.updates), |ui| {
                                        tab.address_field(ui, zh, true)
                                    });
                                });
                                if tab.runtime_missing
                                    && ui
                                        .button(tr(
                                            "下载 Microsoft WebView2",
                                            "Get Microsoft WebView2",
                                        ))
                                        .clicked()
                                {
                                    let _ = shell::open_url(DOWNLOAD);
                                }
                            });
                    }
                });
            self.viewport = Some(area.rect());
            tab.control_bar(ui, zh);
        });
        !self.tabs.is_empty()
    }
}

impl Tab {
    fn hide(&mut self) {
        if !self.hidden
            && let Some(view) = &self.view
        {
            let _ = view.focus_parent();
            let _ = view.set_visible(false);
            self.hidden = true;
        }
    }

    fn address_field(&mut self, ui: &mut Ui<'_>, zh: bool, empty: bool) {
        let tr = |cn, en| if zh { cn } else { en };
        let theme = ui.theme();
        ui.row()
            .w_fill()
            .h(if empty { 42 } else { 32 })
            .px(10)
            .items_center()
            .gap(8)
            .rounded(if empty { 13 } else { 10 })
            .bg(theme.surface)
            .border(
                1,
                if empty {
                    theme.foreground.alpha(0.20)
                } else {
                    theme.foreground.alpha(0.12)
                },
            )
            .children(|ui| {
                let glyph = if empty {
                    "search"
                } else if self.address.starts_with("https://") {
                    "lock"
                } else {
                    "globe"
                };
                let icon = assets::icon_color_at(ui, glyph, false, theme.muted_foreground, 15.);
                ui.image(&icon).size(15, 15);
                let input = ui
                    .text_input(&mut self.address)
                    .unframed()
                    .w_fill()
                    .max_length(8192)
                    .placeholder(if empty {
                        tr("输入网址或 localhost:3000", "Enter a URL or localhost:3000")
                    } else {
                        "https://"
                    })
                    .aria_label(tr("网址", "Address"))
                    .response();
                if std::mem::take(&mut self.focus)
                    || ui.shortcut_pressed(cpui::Shortcut::command('l'))
                {
                    ui.focus(&input);
                }
                if input.clicked()
                    && let Some(view) = &self.view
                {
                    let _ = view.focus_parent();
                }
                self.editing = input.focused()
                    && (self.editing || input.changed())
                    && !ui.key_pressed(cpui::Key::Escape);
                let submit = input.submitted() && ui.input().preedit.is_empty();
                if assets::button(ui, "arrow-right", tr("打开", "Go")) || submit {
                    match address(&self.address) {
                        Some(url) => self.pending = Some(url),
                        None => {
                            self.error = Some(
                                tr(
                                    "请输入有效的 HTTP 或 HTTPS 网址",
                                    "Enter a valid HTTP or HTTPS URL",
                                )
                                .into(),
                            )
                        }
                    }
                }
            });
    }

    fn toolbar(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let tr = |cn, en| if zh { cn } else { en };
        if let Some(view) = &self.view {
            let interval = std::time::Duration::from_millis(750);
            ui.request_repaint_after(interval);
            if ui.key_pressed(cpui::Key::Escape) || !self.editing {
                if let Some(url) = self.updates.borrow_mut().take() {
                    self.address = url;
                } else if (self.checked_at.is_none_or(|t| t.elapsed() >= interval)
                    || ui.key_pressed(cpui::Key::Escape))
                    && let Ok(url) = view.url()
                    && allowed(&url)
                {
                    self.checked_at = Some(std::time::Instant::now());
                    self.address = url;
                }
            }
        }
        ui.row()
            .w_fill()
            .h(46)
            .px(8)
            .gap(3)
            .items_center()
            .children(|ui| {
                let back = assets::button(ui, "arrow-left", tr("后退", "Back"));
                let next = assets::button(ui, "arrow-right", tr("前进", "Forward"));
                let reload = assets::button(ui, "refresh-cw", tr("刷新", "Reload"));
                if let Some(view) = &self.view {
                    if back || next || reload {
                        self.editing = false;
                        self.error = None;
                    }
                    if back && view.can_go_back().unwrap_or(false) {
                        let _ = view.go_back();
                    }
                    if next && view.can_go_forward().unwrap_or(false) {
                        let _ = view.go_forward();
                    }
                    if reload {
                        let _ = view.reload();
                    }
                }
                self.address_field(ui, zh, false);
                self.pair_button(ui, zh);
                if assets::button(ui, "external-link", assets::t("open.browser"))
                    && let Some(url) = self.view.as_ref().map_or_else(
                        || address(&self.address),
                        |v| v.url().ok().filter(|s| allowed(s)),
                    )
                    && let Err(error) = shell::open_url(&url)
                {
                    self.error = Some(error);
                }
            });
    }

    fn sync(
        &mut self,
        ui: &mut Ui<'_>,
        context: &mut Option<Runtime>,
        area: Rect,
    ) -> Result<(), String> {
        let scale = ui.scale_factor();
        let left = (area.x * scale).round() as i32;
        let top = (area.y * scale).round() as i32;
        let width = ((area.x + area.w) * scale).round() as i32 - left;
        let height = ((area.y + area.h) * scale).round() as i32 - top;
        let bounds = (left, top, width.max(1) as u32, height.max(1) as u32);
        let rect = || wry::Rect {
            position: PhysicalPosition::new(left, top).into(),
            size: PhysicalSize::new(bounds.2, bounds.3).into(),
        };
        if let Some(view) = self.view.as_ref()
            && self.bounds != Some(bounds)
        {
            view.set_bounds(rect()).map_err(|e| e.to_string())?;
            self.bounds = Some(bounds);
        }
        if self.hidden
            && let Some(view) = &self.view
        {
            view.set_visible(true).map_err(|e| e.to_string())?;
            self.hidden = false;
        }
        let Some(url) = self.pending.take() else {
            return Ok(());
        };
        self.error = None;
        self.grant = None;
        self.editing = false;
        self.updates.borrow_mut().take();
        self.address.clone_from(&url);
        if let Some(view) = &self.view {
            view.load_url(&url).map_err(|e| e.to_string())?;
        } else {
            self.runtime_missing = wry::webview_version().is_err();
            if self.runtime_missing {
                return Err("Microsoft Edge WebView2 Runtime unavailable".into());
            }
            let root = std::env::var_os("ARCO_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|p| p.join(".arco")))
                .ok_or("Arco home unavailable")?;
            let runtime = context.get_or_insert_with(|| Runtime {
                context: WebContext::new(Some(root.join("browser"))),
                environment: None,
            });
            let updates = self.updates.clone();
            let navigated = self.navigated.clone();
            let title = self.title.clone();
            let wake = ui.waker();
            // Reuse the first tab's environment and keep SmartScreen enabled.
            let builder = WebViewBuilder::new_with_web_context(&mut runtime.context)
                .with_additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI");
            let builder = if let Some(env) = &runtime.environment {
                builder.with_environment(env.clone())
            } else {
                builder
            };
            let view = builder
                .with_bounds(rect())
                .with_url(url)
                .with_autoplay(false)
                .with_permission_handler(|_| wry::PermissionResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_navigation_handler(move |url| {
                    navigated.fetch_add(1, std::sync::atomic::Ordering::Release);
                    allowed(&url)
                })
                .with_document_title_changed_handler(move |value| {
                    *title.borrow_mut() = value.chars().take(128).collect();
                    // The toolbar refreshes periodically. Avoid waking all windows here.
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_on_page_load_handler(move |_, url| {
                    if allowed(&url) {
                        *updates.borrow_mut() = Some(url);
                        wake.wake();
                    }
                })
                .build_as_child(ui)
                .map_err(|e| e.to_string())?;
            self.bounds = Some(bounds);
            runtime
                .environment
                .get_or_insert_with(|| view.environment());
            // An older runtime may lack native menu extensions. Keep navigation usable.
            if let Err(error) = comments::install(&view, self.comment.clone(), ui.waker()) {
                self.error = Some(format!("{} · {error}", assets::t("review.add")));
            }
            self.view = Some(view);
            ui.request_repaint();
        }
        if let Some(view) = &self.view {
            let _ = view.focus();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_web_and_local_addresses_only() {
        assert_eq!(
            address(" localhost:3000 ").as_deref(),
            Some("http://localhost:3000/")
        );
        assert_eq!(
            address("example.com").as_deref(),
            Some("https://example.com/")
        );
        for input in [
            "",
            "file:///C:/test",
            "javascript:alert(1)",
            "data:text/html,test",
            "https://user:pass@host/",
            "arco://settings",
        ] {
            assert!(address(input).is_none(), "{input}");
        }
    }
    #[test]
    fn empty_tabs_do_not_create_a_runtime() {
        let mut browser = Browser::new(false);
        browser.add(None);
        browser.add(None);
        assert_eq!(browser.active, 1);
        browser.remove_active();
        assert_eq!(browser.active, 0);
        assert!(browser.context.is_none());
        browser.remove_active();
        assert!(browser.tabs.is_empty());
    }
}
