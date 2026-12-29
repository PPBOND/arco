//! Optional right-hand browser pane. Only a submitted URL creates a platform webview.
pub(super) mod comments;
#[cfg(target_arch = "x86_64")]
mod loader;
pub(super) mod mcp;
#[cfg(test)]
mod perf;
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

fn installed() -> bool {
    wry::webview_version().is_ok_and(|version| !version.is_empty())
}

impl Conversation {
    // Probe only on a browser action. Opening Arco and rendering local files need no WebView2.
    pub(crate) fn browser_available(&mut self) -> bool {
        *self.link_ui.available.get_or_insert_with(installed)
    }
}

/// Keep browser chrome and comment surfaces neutral without altering the chat theme.
pub(crate) fn chrome_theme(theme: cpui::Theme) -> cpui::Theme {
    let mut chrome = theme.with_base_color(cpui::BaseColor::Stone);
    let dark = chrome.is_dark();
    chrome.background = cpui::Color::hex(if dark { 0x191a1b } else { 0xf8f8f6 });
    chrome.surface = cpui::Color::hex(if dark { 0x262729 } else { 0xffffff });
    chrome.foreground = cpui::Color::hex(if dark { 0xf3f2ee } else { 0x282928 });
    chrome.muted_foreground = cpui::Color::hex(if dark { 0xb4b4b0 } else { 0x696b68 });
    // Opaque, because dividers and frames give the border an alpha of their own.
    let line = if dark { 0.16 } else { 0.12 };
    chrome.border = chrome.background.mix(chrome.foreground, line);
    chrome.radius = 9.;
    chrome.with_accent(chrome.foreground)
}

pub(super) fn allowed(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| allowed_url(&url))
}

fn allowed_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn address(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() || input.contains(['\r', '\n', '\t', '\\']) {
        return None;
    }
    let url = if input
        .split_once("://")
        .is_some_and(|(scheme, _)| !scheme.contains(['/', '?', '#']))
    {
        Url::parse(input).ok()?
    } else {
        let url = Url::parse(&format!("https://{input}")).ok()?;
        if matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
            // Parsing as HTTPS discarded an explicit :443.
            Url::parse(&format!("http://{input}")).ok()?
        } else {
            url
        }
    };
    // Every tab serves `https://arco-preview.*` itself. A typed address never reaches it.
    (allowed_url(&url) && !preview::preview_address(url.as_str())).then(|| url.into())
}

mod background;
mod cdp;
mod control;
mod diagnostics;
mod external;
mod freeze;
mod pane;
mod preview;
mod sessions;
mod tools;
pub(crate) use sessions::DetachedWindows;

#[derive(Default)]
struct Tab {
    /// Matches the tab's page requests to it, so closing it ends them.
    id: u64,
    view: Option<WebView>,
    comment: comments::Inbox,
    /// The next click in the page chooses what a comment is about.
    picking: Option<comments::Picking>,
    address: String,
    pending: Option<String>,
    restoring: bool,
    navigation: Option<Rc<Navigation>>,
    updates: Rc<RefCell<Option<String>>>,
    bounds: Option<(i32, i32, u32, u32)>,
    hidden: Option<background::Hidden>,
    /// Deadline and document generation for this uninterrupted background interval.
    release_at: Option<(std::time::Instant, u64)>,
    tray_audio_token: Option<i64>,
    clean: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    waiting_for_slot: bool,
    freeze: freeze::Freeze,
    cdp: cdp::State,
    external: Option<external::External>,
    confirm_close: Option<tools::Close>,
    cutout: Option<[i32; 6]>,
    /// The size and the round corners that the page was last cut to.
    shape: Option<[i32; 4]>,
    input_blocked: bool,
    editing: bool,
    checked_at: Option<std::time::Instant>,
    source_dirty: Rc<std::cell::Cell<bool>>,
    source_events: bool,
    grant: Option<mcp::Grant>,
    paired_elsewhere: bool,
    navigated: std::sync::Arc<std::sync::atomic::AtomicU64>,
    title: Rc<RefCell<String>>,
    focus: bool,
    error: Option<String>,
    /// The host file a preview shows, in place of its private address.
    page: Option<preview::Shown>,
}

struct Runtime {
    context: WebContext,
    environment: Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>,
}

pub(super) struct Browser {
    tabs: Vec<Tab>,
    owner: Option<Rc<str>>,
    parked: std::collections::HashMap<Rc<str>, sessions::Saved>,
    starts: std::collections::HashMap<String, sessions::Start>,
    draft_cwd: String,
    /// Destinations reported by a send before the corresponding bindings arrive.
    handoffs: std::collections::HashMap<String, (Rc<str>, u64)>,
    live: Vec<sessions::Live>,
    idle_at: Option<std::time::Instant>,
    external_revision: u64,
    /// The only tab that may have a pairing, even while another tab is selected.
    target: Option<usize>,
    expanded: bool,
    generation: u64,
    viewport: Option<Rect>,
    active: usize,
    // Keep the environment alive until after the last controller closes.
    context: Option<Runtime>,
    zh: bool,
    previews: preview::Previews,
    /// A preview's file to show as source, asked from the toolbar.
    source: Option<String>,
    opened: u64,
}

impl Browser {
    fn new(zh: bool) -> Self {
        Self {
            tabs: Vec::new(),
            owner: None,
            parked: Default::default(),
            starts: Default::default(),
            draft_cwd: String::new(),
            handoffs: Default::default(),
            live: Vec::new(),
            idle_at: None,
            external_revision: external::External::completion_revision(),
            target: None,
            expanded: true,
            generation: 0,
            viewport: None,
            active: 0,
            context: None,
            zh,
            previews: Default::default(),
            source: None,
            opened: 0,
        }
    }

    fn activate(&mut self, index: usize) {
        if self.active != index
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            // Never offer approval for a page the user cannot see.
            if !tab.approved() {
                tab.stop_pairing();
                if self.target == Some(self.active) {
                    self.target = None;
                }
            }
            self.background(self.active);
        }
        self.active = index;
        let tab = &mut self.tabs[index];
        tab.waiting_for_slot = false;
        tab.focus = tab.view.is_none() && tab.pending.is_none();
    }

    fn add(&mut self, pending: Option<String>) {
        self.opened += 1;
        self.tabs.push(Tab {
            id: self.opened,
            pending,
            ..Tab::default()
        });
        self.activate(self.tabs.len() - 1);
    }

    fn remove_active(&mut self) {
        let mut tab = self.tabs.remove(self.active);
        self.forget_index(self.active);
        tab.close_view(&mut self.previews);
        if self.tabs.is_empty() {
            self.active = 0;
            self.expanded = false;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
            self.activate(self.active);
        }
        if self.live.is_empty() {
            self.context = None;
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
                        let title = tab.title.borrow();
                        // A page without a title shows its file's name. WebView2's default
                        // title would show the preview's private address.
                        let untitled = title.trim().is_empty()
                            || (tab.page.is_some() && preview::names_preview(&title));
                        let url;
                        let name = if !untitled {
                            title.as_str()
                        } else if let Some(page) = &tab.page {
                            page.name()
                        } else {
                            url = Url::parse(&tab.address).ok();
                            url.as_ref()
                                .and_then(Url::host_str)
                                .unwrap_or(tr("新标签页", "New tab"))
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
                                        if tab.approved() {
                                            "sparkles"
                                        } else if tab.page.is_some() {
                                            "file"
                                        } else {
                                            "globe"
                                        },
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
                let tab = &mut self.tabs[self.active];
                if tab
                    .external
                    .as_ref()
                    .is_some_and(|window| !window.finished())
                {
                    tab.confirm_close = Some(tools::Close::Tab);
                } else {
                    self.remove_active();
                }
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
            tab.paired_elsewhere = self.target.is_some_and(|i| i != self.active);
            // A preview keeps its toolbar even if its page could not open, to show the source.
            let chrome = tab.view.is_some() || tab.pending.is_some() || tab.page.is_some();
            if chrome {
                let previews = &self.previews;
                let source = ui.key(Rc::as_ptr(&tab.updates), |ui| tab.toolbar(ui, zh, previews));
                if source.is_some() {
                    self.source = source;
                }
                crate::settings::divider(ui);
            }
            tab.pairing_bar(ui, zh);
            if tab.external_bar(ui, zh) {
                self.remove_active();
                self.viewport = None;
                return;
            }
            if tab.grant.is_some() {
                self.target = Some(self.active);
            }
            if let Some(error) = &tab.error {
                ui.row()
                    .w_fill()
                    .h(TABS)
                    .px(12)
                    .items_center()
                    .children(|ui| {
                        ui.text(error).w_fill().truncate().text_size(12.);
                        if tab.waiting_for_slot
                            && ui.button(assets::t("common.retry")).small().clicked()
                        {
                            tab.waiting_for_slot = false;
                            ui.request_repaint();
                        }
                    });
            }
            let (_, area) = ui
                .column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children_with_response(|ui| {
                    if tab.view.is_some() {
                        tab.paint_still(ui);
                    } else if tab.pending.is_none() {
                        ui.column()
                            .fill()
                            .px(24)
                            .gap(14)
                            .items_center()
                            .justify_center()
                            .children(|ui| {
                                let icon = assets::icon_color_at(
                                    ui,
                                    if tab.page.is_some() { "file" } else { "globe" },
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
                                let heading = tab
                                    .page
                                    .as_ref()
                                    .map_or(tr("浏览网页", "Browse the web"), preview::Shown::name);
                                ui.text(heading).text_size(19.).font_semibold();
                                if !chrome {
                                    ui.column().w_fill().max_w(416).children(|ui| {
                                        ui.key(Rc::as_ptr(&tab.updates), |ui| {
                                            tab.address_field(ui, zh, true)
                                        });
                                    });
                                }
                            });
                    }
                });
            self.viewport = Some(area.rect());
            self.control_bar(ui, zh);
        });
        !self.tabs.is_empty()
    }
}

impl Tab {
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
                } else if self.page.is_some() {
                    "file"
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
                let go = assets::button(ui, "arrow-right", tr("打开", "Go")) || submit;
                // The file a preview shows reads anew. Another typed path is no web address.
                if go
                    && let Some(page) = &self.page
                    && page.path == self.address.trim()
                {
                    if let Some(view) = &self.view {
                        let _ = view.reload();
                    }
                    self.editing = false;
                } else if go {
                    match address(&self.address) {
                        Some(url) => self.navigate(url),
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

    /// Lets the user click what a comment is about. A right click does the same, except in a page
    /// that shows a menu of its own.
    fn comment_button(&mut self, ui: &mut Ui<'_>) {
        let stopped = ui.key_pressed(cpui::Key::Escape);
        if (self.picking.as_ref()).is_some_and(|picking| stopped || picking.over()) {
            self.picking = None;
        }
        let picking = self.picking.is_some();
        let Some(view) = &self.view else {
            return;
        };
        let (label, ink) = if picking {
            let info = &assets::current_palette()["info"];
            (assets::t("links.pickStop"), assets::color(info))
        } else {
            (assets::t("links.pick"), ui.theme().muted_foreground)
        };
        let icon = assets::icon_color_at(ui, "message-square-text", false, ink, 16.);
        let button = ui.button(label).icon(&icon).icon_only().small().ghost();
        let button = button.disabled(self.input_blocked && !picking);
        if !button.tooltip(label).clicked() {
            return;
        }
        if picking {
            self.picking = None;
        } else {
            match comments::Picking::start(view, self.comment.clone(), ui.waker()) {
                Ok(picking) => self.picking = Some(picking),
                Err(error) => self.error = Some(format!("{} · {error}", assets::t("review.add"))),
            }
        }
        ui.request_repaint();
    }

    /// The page's controls. Returns the preview file to show as source, if asked.
    fn toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        zh: bool,
        previews: &preview::Previews,
    ) -> Option<String> {
        let tr = |cn, en| if zh { cn } else { en };
        let mut current = None;
        if let Some(view) = &self.view {
            let interval = std::time::Duration::from_millis(750);
            if !self.source_events {
                ui.request_repaint_after(interval);
            }
            if ui.key_pressed(cpui::Key::Escape) || !self.editing {
                let queued = self.updates.borrow_mut().take();
                let refresh = self.source_dirty.replace(false)
                    || ui.key_pressed(cpui::Key::Escape)
                    || (!self.source_events
                        && self.checked_at.is_none_or(|t| t.elapsed() >= interval));
                current = if refresh {
                    self.checked_at = Some(std::time::Instant::now());
                    view.url().ok().filter(|url| allowed(url)).or(queued)
                } else {
                    queued
                };
            }
        }
        if let Some(url) = current {
            self.show_url(&url, previews);
        }
        let mut source = None;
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
                self.comment_button(ui);
                if self.external.is_none() {
                    self.pair_button(ui, zh);
                }
                self.browser_tools(ui, zh);
                if let Some(page) = &self.page
                    && assets::button(ui, "code", tr("查看源码", "View source"))
                {
                    source = Some(page.path.clone());
                }
                // A preview opens its file in the system browser only when it is an HTML file on
                // this PC: the default handler of another kind of file might run it.
                let external = self
                    .page
                    .as_ref()
                    .is_none_or(|page| page.local && preview::is_page(&page.path));
                if external
                    && assets::button(ui, "external-link", assets::t("open.browser"))
                    && let Some(url) = match &self.page {
                        Some(page) => Some(page.path.clone()),
                        None => self.view.as_ref().map_or_else(
                            || address(&self.address),
                            |v| v.url().ok().filter(|s| allowed(s)),
                        ),
                    }
                    && let Err(error) = shell::open_url(&url)
                {
                    self.error = Some(error);
                }
            });
        source
    }

    fn navigate(&mut self, url: String) {
        self.restoring = false;
        self.waiting_for_slot = false;
        self.pending = Some(url);
    }

    fn take_pending(&mut self) -> Option<(String, bool)> {
        let url = self.pending.take()?;
        let focus = !std::mem::take(&mut self.restoring);
        Some((url, focus))
    }

    fn sync(
        &mut self,
        ui: &mut Ui<'_>,
        context: &mut Option<Runtime>,
        previews: &preview::Previews,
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
            self.cdp.fit(view);
        }
        self.restore_visibility()?;
        let Some((url, focus)) = self.take_pending() else {
            return Ok(());
        };
        self.error = None;
        self.stop_pairing();
        self.cdp.reset();
        self.editing = false;
        self.updates.borrow_mut().take();
        self.show_url(&url, previews);
        let navigation = self.navigation.get_or_insert_default();
        if let Some(view) = &self.view {
            navigation.load(view, &url, self.source_events)?;
        } else {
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
            let title_waker = ui.waker();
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
                .with_focused(focus)
                .with_initialization_script(background::TRACK_EDITS)
                .with_autoplay(false)
                .with_permission_handler(|_| wry::PermissionResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_navigation_handler(move |url| {
                    navigated.fetch_add(1, std::sync::atomic::Ordering::Release);
                    allowed(&url)
                })
                .with_document_title_changed_handler(move |value| {
                    let value: String = value.chars().take(128).collect();
                    if *title.borrow() != value {
                        *title.borrow_mut() = value;
                        title_waker.wake();
                    }
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_on_page_load_handler(move |_, url| {
                    if allowed(&url) {
                        *updates.borrow_mut() = Some(url);
                        wake.wake();
                    }
                })
                // Every tab serves previews, but only from the tokens its browser handed out.
                .with_https_scheme(true)
                .with_asynchronous_custom_protocol(
                    preview::SCHEME.into(),
                    preview::handler(previews.inbox(), self.id, ui.waker()),
                )
                .build_as_child(ui)
                .map_err(|e| e.to_string())?;
            // Wry's Started is ContentLoading, after the initial request. Navigations
            // can overlap, and a redirect repeats NavigationStarting with the same ID.
            let page = view.webview();
            let starting = navigation.clone();
            let completed = navigation.clone();
            let mut token = 0;
            // SAFETY: the controller owns these callbacks and runs them on this UI thread.
            unsafe {
                page.add_NavigationStarting(
                    &webview2_com::NavigationStartingEventHandler::create(Box::new(
                        move |_, args| {
                            if let Some(args) = args {
                                let mut id = 0;
                                args.NavigationId(&mut id)?;
                                starting.start(id);
                            }
                            Ok(())
                        },
                    )),
                    &mut token,
                )
                .map_err(|e| e.to_string())?;
                page.add_NavigationCompleted(
                    &webview2_com::NavigationCompletedEventHandler::create(Box::new(
                        move |_, args| {
                            if let Some(args) = args {
                                let mut id = 0;
                                args.NavigationId(&mut id)?;
                                completed.finish(id);
                            }
                            Ok(())
                        },
                    )),
                    &mut token,
                )
                .map_err(|e| e.to_string())?;
            }
            let dirty = self.source_dirty.clone();
            let epoch = self.navigated.clone();
            let source = navigation.clone();
            let wake = ui.waker();
            // The controller owns this subscription until the tab closes. Same-document
            // navigation changes Source even when it produces no page-load callback.
            self.source_events = unsafe {
                page.add_SourceChanged(
                    &webview2_com::SourceChangedEventHandler::create(Box::new(move |_, args| {
                        if source.queued.get()
                            && let Some(args) = args
                        {
                            let mut new_document = windows::core::BOOL::default();
                            if args.IsNewDocument(&mut new_document).is_ok()
                                && !new_document.as_bool()
                            {
                                source.queued.set(false);
                            }
                        }
                        epoch.fetch_add(1, std::sync::atomic::Ordering::Release);
                        if !dirty.replace(true) {
                            wake.wake();
                        }
                        Ok(())
                    })),
                    &mut token,
                )
            }
            .is_ok();
            navigation.load(&view, &url, self.source_events)?;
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
        if focus && let Some(view) = &self.view {
            let _ = view.focus();
        }
        Ok(())
    }
}

#[derive(Default)]
struct Navigation {
    queued: std::cell::Cell<bool>,
    active: RefCell<Vec<u64>>,
}

impl Navigation {
    fn load(&self, view: &WebView, url: &str, source_events: bool) -> Result<(), String> {
        // Navigate returns before NavigationStarting. A fragment-only change may
        // produce only SourceChanged on runtimes that support it.
        self.queued.set(source_events);
        view.load_url(url).map_err(|e| {
            self.queued.set(false);
            e.to_string()
        })
    }

    fn start(&self, id: u64) {
        self.queued.set(false);
        let mut active = self.active.borrow_mut();
        if !active.contains(&id) {
            active.push(id);
        }
    }

    fn finish(&self, id: u64) {
        self.active.borrow_mut().retain(|active| *active != id);
    }

    fn busy(&self) -> bool {
        self.queued.get() || !self.active.borrow().is_empty()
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
        assert_eq!(
            address("localhost:443").as_deref(),
            Some("http://localhost:443/")
        );
        assert_eq!(
            address("localhost:3000/?next=https://example.com").as_deref(),
            Some("http://localhost:3000/?next=https://example.com")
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
    fn lines_beside_a_page_stay_light() {
        for theme in [cpui::Theme::light(), cpui::Theme::dark()] {
            let theme = chrome_theme(theme);
            assert_eq!(theme.border.a, 1.);
            // Dividers thin the border out. A translucent one would get darker instead.
            let far = |line: cpui::Color| (line.r - theme.background.r).abs();
            let divider = theme.background.mix(theme.border, 0.65);
            assert!(far(divider) < far(theme.border));
            assert!(far(theme.border) < 0.25 * far(theme.foreground));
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
