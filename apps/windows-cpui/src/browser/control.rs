//! Pairing and tab ownership are separate from browser navigation. Keep the
//! handoff controls in native UI, outside the page's hit-test area.
use super::{Browser, Tab, Ui, WebViewExtWindows, allowed, assets, mcp};
use mcp::Control;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    View,
    Handoff,
    Stop,
}

impl Browser {
    pub(super) fn control_bar(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let Some(index) = self.target else { return };
        let tab = &mut self.tabs[index];
        let Some(grant) = &tab.grant else { return };
        let background = index != self.active;
        let active = grant.recently_active();
        if active {
            ui.request_repaint_after(std::time::Duration::from_secs(4));
        }
        let action = control_pill(ui, zh, grant.control(), active, background);
        tab.apply_control(ui, action);
        if background && matches!(action, Some(Action::View | Action::Handoff)) {
            self.activate(index);
            // The page area above was laid out for the previous tab's controls.
            self.viewport = None;
        }
    }

    pub(super) fn sync_target(&mut self, ui: &mut Ui<'_>, open: bool) {
        let Some(index) = self.target else { return };
        let tab = &mut self.tabs[index];
        if index != self.active || !open {
            tab.sync_control(ui, open);
        }
        if tab.grant.is_none() {
            self.target = None;
            if index != self.active {
                self.background(index);
            }
        }
    }
}

impl Tab {
    /// Overlays block the child HWND, but the toolbar above it still belongs to the user.
    pub(super) fn agent_controls_view(&self) -> bool {
        matches!(&self.grant, Some(g) if g.control() == Control::Agent) && self.external.is_none()
    }

    pub(super) fn approved(&self) -> bool {
        self.grant
            .as_ref()
            .is_some_and(|grant| matches!(grant.control(), Control::Agent | Control::User))
    }

    pub(super) fn pair_button(&mut self, ui: &mut Ui<'_>, zh: bool) {
        if self.grant.is_some() || self.paired_elsewhere {
            return;
        }
        let label = if zh {
            "连接 AI 助手"
        } else {
            "Connect AI assistant"
        };
        let icon = assets::icon_color_at(ui, "sparkles", false, ui.theme().muted_foreground, 16.);
        if !ui
            .button(label)
            .icon(&icon)
            .icon_only()
            .small()
            .ghost()
            .tooltip(label)
            .clicked()
        {
            return;
        }
        let (url, epoch) = if let Some(target) = &self.external {
            let Some(url) = target
                .url()
                .filter(|url| allowed(url) && !super::preview::preview_address(url))
            else {
                self.error = Some(
                    if zh {
                        "请等待外部网页加载完成"
                    } else {
                        "Wait for the external page to load"
                    }
                    .into(),
                );
                return;
            };
            (url, target.epoch())
        } else {
            let Some(url) = self
                .view
                .as_ref()
                .and_then(|v| v.url().ok())
                .filter(|s| allowed(s))
            else {
                return;
            };
            // A preview keeps showing its file, never its private address.
            if !super::preview::preview_address(&url) {
                self.address.clone_from(&url);
            }
            (url, self.navigated.clone())
        };
        self.editing = false;
        match mcp::Grant::start(url, ui.waker(), epoch) {
            Ok(grant) => {
                self.error = None;
                self.grant = Some(grant);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        ui.request_repaint();
    }

    pub(super) fn pairing_bar(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let Some(grant) = &self.grant else {
            return;
        };
        let pending = match grant.control() {
            Control::Pairing => false,
            Control::AwaitingApproval => true,
            _ => return,
        };
        let tr = |cn, en| if zh { cn } else { en };
        let mut action = None;
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .px(12)
            .py(10)
            .gap(6)
            .bg(theme.surface)
            .children(|ui| {
                let label = if pending {
                    tr(
                        "允许 AI 在此页执行任意脚本？切到其他标签后，它仍可读取此页并以登录身份操作。",
                        "Allow arbitrary JavaScript? AI can read this page and act as you even after you switch tabs.",
                    )
                } else {
                    tr(
                        "将配对码交给你信任的 Arco Browser MCP 客户端",
                        "Share the code with a trusted Arco Browser MCP client.",
                    )
                };
                if let Some(target) = &self.external {
                    ui.text(target.kind().label()).font_medium().text_size(13.);
                }
                ui.text(&grant.origin).font_medium().text_size(13.).w_fill();
                ui.text(label).text_size(12.).muted().w_fill();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    if pending {
                        ui.spacer();
                        if ui
                            .button(tr("允许脚本", "Allow scripts"))
                            .small()
                            .primary()
                            .clicked()
                        {
                            action = Some(Action::Handoff);
                        }
                    } else {
                        ui.text(&grant.code)
                            .mono()
                            .text_size(12.)
                            .selectable()
                            .w_fill();
                        if assets::button(ui, "copy", tr("复制配对码", "Copy code")) {
                            ui.copy_text(&grant.code);
                        }
                    }
                    if ui
                        .button(assets::t("common.cancel"))
                        .small()
                        .ghost()
                        .clicked()
                    {
                        action = Some(Action::Stop);
                    }
                });
            });
        self.apply_control(ui, action);
    }

    fn apply_control(&mut self, ui: &mut Ui<'_>, action: Option<Action>) {
        match action {
            Some(Action::View) => (),
            Some(Action::Handoff) => {
                if let Some(grant) = &mut self.grant {
                    grant.handoff();
                    if grant.control() == Control::User {
                        self.stop_external_tools();
                    }
                }
            }
            Some(Action::Stop) => self.stop_pairing(),
            None => return,
        }
        ui.request_repaint();
    }

    pub(super) fn stop_pairing(&mut self) {
        if self.grant.take().is_some() {
            self.stop_external_tools();
        }
    }

    fn stop_external_tools(&mut self) {
        if let Some(target) = &self.external {
            target.reset();
        }
    }

    pub(super) fn sync_control(&mut self, ui: &mut Ui<'_>, open: bool) {
        let Some(view) = &self.view else {
            self.stop_pairing();
            return;
        };
        if let Some(grant) = &mut self.grant
            && (!open
                || self.pending.is_some()
                || !grant.poll(view, &mut self.cdp, self.external.as_ref(), || {
                    ui.request_repaint()
                }))
        {
            self.stop_pairing();
            ui.request_repaint();
        }
        let blocked = self.agent_controls_view() || self.cutout.is_some();
        if self.input_blocked != blocked
            && let Some(view) = &self.view
        {
            if blocked {
                let _ = view.focus_parent();
            }
            // SAFETY: Wry exposes its own live child HWND, never the Arco
            // top-level window. The chat and takeover button remain enabled.
            unsafe {
                let _ = EnableWindow(view.hwnd(), !blocked);
            }
            self.input_blocked = blocked;
        }
    }
}

fn control_pill(
    ui: &mut Ui<'_>,
    zh: bool,
    control: Control,
    active: bool,
    background: bool,
) -> Option<Action> {
    let tr = |cn, en| if zh { cn } else { en };
    let (glyph, label, button) = match control {
        Control::Agent => (
            "sparkles",
            if background && active {
                tr("AI 正在操作后台标签", "AI active in another tab")
            } else if background {
                tr("AI 已连接后台标签", "AI idle in another tab")
            } else if active {
                tr("AI 正在使用此标签", "AI is using this tab")
            } else {
                tr("AI 已连接 · 待命中", "AI connected · idle")
            },
            tr("接管", "Take over"),
        ),
        Control::User => (
            "hand",
            if background {
                tr("后台标签 · AI 已暂停", "AI paused in another tab")
            } else {
                tr("你已接管 · AI 已暂停", "You have control · AI paused")
            },
            tr("交还", "Hand back"),
        ),
        _ => return None,
    };
    let mut theme = super::chrome_theme(ui.theme());
    theme.radius = 7.;
    theme.control_height_sm = 26.;
    theme.font_size_sm = 12.;
    let tint = match (control, active, theme.is_dark()) {
        (Control::User, _, true) => cpui::Color::hex(0xf3c68c),
        (Control::User, _, false) => cpui::Color::hex(0x945818),
        (_, true, true) => cpui::Color::hex(0x89ddba),
        (_, true, false) => cpui::Color::hex(0x187554),
        _ => theme.muted_foreground,
    };
    let mut action = None;
    ui.with_theme(theme, |ui| {
        ui.row()
            .h(52)
            .w_fill()
            .px(8)
            .justify_center()
            .items_center()
            .bg(theme.background)
            .children(|ui| {
                let width = ui.available_width();
                ui.row()
                    .h(40)
                    .w(width.min(if background { 408. } else { 340. }))
                    .pl(8)
                    .pr(4)
                    .gap(if width < 320. { 4 } else { 9 })
                    .items_center()
                    .rounded(13)
                    .bg(theme.surface)
                    .border(1, theme.border)
                    .shadow_sm()
                    .children(|ui| {
                        let icon = assets::icon_color_at(ui, glyph, false, tint, 15.);
                        ui.row()
                            .w(24)
                            .h(24)
                            .rounded(8)
                            .items_center()
                            .justify_center()
                            .bg(tint.alpha(0.11))
                            .children(|ui| {
                                ui.image(&icon).size(15, 15);
                            });
                        ui.text(label)
                            .w_fill()
                            .font_medium()
                            .text_size(12.5)
                            .truncate()
                            .tooltip(label);
                        if background
                            && assets::button(ui, "eye", tr("查看 AI 标签页", "View AI tab"))
                        {
                            action = Some(Action::View);
                        }
                        if ui.button(button).small().primary().clicked() {
                            action = Some(Action::Handoff);
                        }
                        let stop = tr("停止并撤销授权", "Stop and revoke access");
                        let close =
                            assets::icon_color_at(ui, "x", false, theme.muted_foreground, 14.);
                        if ui
                            .button(stop)
                            .icon(&close)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip(stop)
                            .clicked()
                        {
                            action = Some(Action::Stop);
                        }
                    });
            });
    });
    action
}

#[test]
fn background_ai_controls_remain_reachable_in_a_narrow_pane() {
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;
    struct Pill(Option<Action>);
    impl cpui::App for Pill {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if let Some(action) = control_pill(ui, false, Control::Agent, true, true) {
                self.0 = Some(action);
            }
        }
    }
    let mut d = Driver::with_size(Pill(None), 260., 58.);
    d.frame();
    let mut right = 0.;
    for (button, expected) in [
        ("View AI tab", Action::View),
        ("Take over", Action::Handoff),
        ("Stop and revoke access", Action::Stop),
    ] {
        let node = d.node(Role::Button, button);
        let bounds = node.bounds().unwrap();
        assert!(
            bounds.x0 >= right && bounds.x1 <= 260. && bounds.x1 > bounds.x0,
            "{button} {bounds:?}"
        );
        right = bounds.x1;
        d.click_node(&node);
        assert_eq!(d.app.0.take(), Some(expected), "{button} {bounds:?}");
    }
}
