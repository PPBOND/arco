//! Pairing and tab ownership are separate from browser navigation. Keep the
//! handoff controls in native UI, outside the page's hit-test area.
use super::{Tab, Ui, WebViewExtWindows, allowed, assets, mcp};
use mcp::Control;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Handoff,
    Stop,
}

impl Tab {
    pub(super) fn pair_button(&mut self, ui: &mut Ui<'_>, zh: bool) {
        if self.grant.is_some() {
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
        self.editing = false;
        match mcp::Grant::start(url, ui.waker(), self.navigated.clone()) {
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
                        "允许 AI 在此页执行任意脚本？它能读取页面数据并以登录身份操作。",
                        "Allow arbitrary JavaScript? AI can read page data and act as you.",
                    )
                } else {
                    tr(
                        "将配对码交给你信任的 Arco Browser MCP 客户端",
                        "Share the code with a trusted Arco Browser MCP client.",
                    )
                };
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

    pub(super) fn control_bar(&mut self, ui: &mut Ui<'_>, zh: bool) {
        let Some(grant) = &self.grant else {
            return;
        };
        let action = control_pill(ui, zh, grant.control(), grant.recently_active());
        self.apply_control(ui, action);
    }

    fn apply_control(&mut self, ui: &mut Ui<'_>, action: Option<Action>) {
        match action {
            Some(Action::Handoff) => {
                if let Some(grant) = &mut self.grant {
                    grant.handoff();
                }
            }
            Some(Action::Stop) => self.grant = None,
            None => return,
        }
        ui.request_repaint();
    }

    pub(super) fn sync_control(&mut self, ui: &mut Ui<'_>, open: bool) {
        let Some(view) = &self.view else {
            return;
        };
        if let Some(grant) = &mut self.grant {
            let before = (grant.control(), grant.recently_active());
            if !open || self.pending.is_some() || !grant.poll(view) {
                self.grant = None;
                ui.request_repaint();
            } else if before != (grant.control(), grant.recently_active()) {
                ui.request_repaint();
            }
        }
        let agent = self
            .grant
            .as_ref()
            .is_some_and(|g| g.control() == Control::Agent);
        let blocked = agent || self.cutout.is_some();
        if self.input_blocked != blocked {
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

fn control_pill(ui: &mut Ui<'_>, zh: bool, control: Control, active: bool) -> Option<Action> {
    let tr = |cn, en| if zh { cn } else { en };
    let (glyph, label, button) = match control {
        Control::Agent => (
            "sparkles",
            if active {
                tr("AI 正在使用此标签", "AI is using this tab")
            } else {
                tr("AI 已连接 · 待命中", "AI connected · idle")
            },
            tr("接管", "Take over"),
        ),
        Control::User => (
            "hand",
            tr("你已接管 · AI 已暂停", "You have control · AI paused"),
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
                    .max_w(width)
                    .pl(8)
                    .pr(4)
                    .gap(9)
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
                            .font_medium()
                            .text_size(12.5)
                            .truncate()
                            .tooltip(label);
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
