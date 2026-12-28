//! The tool chooser and the browser share one resizable slot. Existing
//! workspace and side-question panes retain their own navigation state.
use super::{Conversation, Ui, assets, browser, chrome};
use cpui::{Color, Rect};

impl Conversation {
    pub(crate) fn side_panel_needs_room(&self, width: f32) -> bool {
        (self.panel_picker || self.browser_open())
            && width - (self.product.prefs["sidebarWidth"].as_f64().unwrap_or(256.) as f32) < 704.
    }

    pub(crate) fn split_side_panel(&mut self, ui: &mut Ui<'_>) {
        if !self.panel_picker {
            self.prepare_browser_pane(ui);
        }
        let width = ui.available_width();
        let right_min = (width * 0.52).clamp(240., 340.);
        let max = (width - right_min - 1.).max(0.);
        let default = (width * 0.48).round().min(736.);
        let before = (width
            - 1.
            - self.product.prefs["browserWidth"]
                .as_f64()
                .map_or(default, |v| v as f32))
        .clamp(320_f32.min(max), max);
        let mut chat = before;
        let (_, divider) = ui
            .resizable(&mut chat)
            .aria_label(assets::t("panel.resize"))
            .keyboard_step(16.)
            .divider_width(1.)
            .min(320_f32.min(max))
            .min_rest(right_min)
            .resize_on_release()
            .first(|ui| self.conversation_beside_panel(ui))
            .second_with_response(|ui| {
                if self.panel_picker {
                    self.panel_launcher(ui);
                } else {
                    self.browser_pane(ui);
                }
            });
        if divider.double_clicked() {
            self.pref("browserWidth", serde_json::Value::Null);
        } else if (chat - before).abs() > 0.01 {
            self.pane_pref(
                "browserWidth",
                serde_json::json!((width - chat - 1.).round()),
            );
        }
    }
}

#[derive(Clone, Copy, Hash)]
enum Tool {
    Web,
    Files,
    Git,
    Ask,
}

impl Conversation {
    pub(crate) fn side_panel_button(&mut self, ui: &mut Ui<'_>) {
        let showing = self.panel_picker;
        let occupied =
            self.browser_open() || self.workspace.open || self.side_open() || self.child.visible();
        let label = assets::t(if showing {
            "panel.hide"
        } else if occupied {
            "panel.switch"
        } else {
            "panel.show"
        });
        let mut theme = browser::chrome_theme(ui.theme());
        theme.control_height_sm = crate::HEADER_BUTTON;
        theme.radius = 8.;
        theme.radius_sm = 8.;
        let icon = assets::icon_color_at(
            ui,
            if showing {
                "panel-right-close"
            } else {
                "panel-right-open"
            },
            false,
            theme.foreground,
            17.,
        );
        if ui.with_theme(theme, |ui| {
            ui.button(label)
                .icon(&icon)
                .icon_size(17.)
                .icon_only()
                .small()
                .when(!showing, |b| b.ghost())
                .tooltip(label)
                .clicked()
        }) {
            self.panel_picker = !showing;
            ui.request_repaint();
        }
    }

    pub(crate) fn panel_launcher(&mut self, ui: &mut Ui<'_>) {
        let theme = browser::chrome_theme(ui.theme());
        let web = self.link_ui.available != Some(false);
        let mut chosen = None;
        let mut dismiss = false;
        ui.with_theme(theme, |ui| {
            ui.column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .h(48)
                        .pl(16)
                        .pr(chrome::CAPTION_WIDTH)
                        .items_center()
                        .gap(6)
                        .drag_window()
                        .children(|ui| {
                            ui.text(assets::t("panel.name"))
                                .font_medium()
                                .text_size(13.)
                                .muted()
                                .truncate()
                                .w_fill();
                            dismiss = assets::button(ui, "x", assets::t("common.close"));
                        });
                    let width = (ui.available_width() - 48.).clamp(208., 324.);
                    // The launcher can be shorter than the conversation in a stacked split.
                    chosen = ui.scroll().fill().center().pb(36).children(|ui| {
                        choices(
                            ui,
                            width,
                            self.side_supported(),
                            self.has_browser_tabs(),
                            web,
                        )
                    });
                });
        });
        match chosen {
            Some(Tool::Web) => self.show_browser(ui, None),
            Some(Tool::Files) => self.show_workspace("files"),
            Some(Tool::Git) => self.show_workspace("changes"),
            Some(Tool::Ask) => self.open_side_chat(),
            None if dismiss => self.panel_picker = false,
            None => return,
        }
        ui.request_repaint();
    }
}

fn choices(ui: &mut Ui<'_>, width: f32, ask: bool, resume: bool, web: bool) -> Option<Tool> {
    let theme = ui.theme();
    let mut chosen = None;
    ui.column()
        .w(width)
        .py(12)
        .gap(0)
        .items_center()
        .children(|ui| {
            illustration(ui);
            ui.column()
                .w_fill()
                .pt(12)
                .pb(22)
                .items_center()
                .gap(6)
                .children(|ui| {
                    ui.text(assets::t("panel.title"))
                        .font_semibold()
                        .text_size(19.);
                    ui.text(assets::t("panel.hint"))
                        .text_size(12.5)
                        .muted()
                        .w_fill()
                        .text_align(cpui::Align::Center);
                });
            ui.column()
                .w_fill()
                .p(6)
                .gap(2)
                .rounded(16)
                .bg(theme.surface)
                .border(1, theme.border)
                .shadow_sm()
                .children(|ui| {
                    for tool in [Tool::Web, Tool::Files, Tool::Git, Tool::Ask] {
                        if matches!(tool, Tool::Ask) && !ask || matches!(tool, Tool::Web) && !web {
                            continue;
                        }
                        if ui.key(tool, |ui| tool.row(ui, resume)) {
                            chosen = Some(tool);
                        }
                    }
                });
        });
    chosen
}

impl Tool {
    fn row(self, ui: &mut Ui<'_>, resume: bool) -> bool {
        let theme = ui.theme();
        let (glyph, name, detail, light, dark) = match self {
            Self::Web => (
                "globe",
                assets::t("panel.web"),
                if resume {
                    "panel.resume"
                } else {
                    "panel.browse"
                },
                0x27735f,
                0x91d9bf,
            ),
            Self::Files => (
                "folder",
                assets::t("files.title"),
                "panel.files",
                0x9b651e,
                0xe9ba7e,
            ),
            Self::Git => ("git-branch", "Git", "panel.git", 0xa15642, 0xf0ac97),
            Self::Ask => (
                "message-square",
                assets::t("side.title"),
                "panel.ask",
                0x76598f,
                0xcfb1e6,
            ),
        };
        let tint = Color::hex(if theme.is_dark() { dark } else { light });
        let icon = assets::icon_color_at(ui, glyph, false, tint, 18.);
        let arrow = assets::icon_color_at(ui, "chevron-right", false, theme.muted_foreground, 14.);
        ui.action_row(name, None, |ui, hit| {
            let fill = if hit.pressed() {
                0.09
            } else if hit.hovered() || hit.focused() {
                0.05
            } else {
                0.
            };
            ui.row()
                .w_fill()
                .min_h(60)
                .px(10)
                .py(9)
                .gap(12)
                .items_center()
                .rounded(10)
                .bg(theme.foreground.alpha(fill))
                .children(|ui| {
                    ui.row()
                        .w(34)
                        .h(34)
                        .items_center()
                        .justify_center()
                        .rounded(10)
                        .bg(tint.alpha(if theme.is_dark() { 0.14 } else { 0.095 }))
                        .children(|ui| {
                            ui.image(&icon).size(18, 18);
                        });
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(name).font_medium().text_size(14.).w_fill();
                        ui.text(assets::t(detail)).text_size(12.).muted().w_fill();
                    });
                    ui.image(&arrow).size(14, 14);
                });
        })
        .clicked()
    }
}

fn illustration(ui: &mut Ui<'_>) {
    let theme = ui.theme();
    let ink = theme.foreground;
    let sage = Color::hex(if theme.is_dark() { 0x92c7b2 } else { 0x417962 });
    ui.canvas(76, 54).paint(|p| {
        p.rounded(Rect::new(5., 6., 66., 47.), 10., ink.alpha(0.045));
        p.rounded(Rect::new(4., 2., 68., 48.), 10., ink.alpha(0.22));
        p.rounded(Rect::new(5., 3., 66., 46.), 9., theme.surface);
        p.rounded(Rect::new(43., 7., 24., 38.), 6., sage.alpha(0.15));
        for (i, w) in [23., 18., 11.].into_iter().enumerate() {
            p.rounded(
                Rect::new(12., 16. + i as f32 * 6., w, 2.5),
                1.25,
                ink.alpha(if i == 0 { 0.42 } else { 0.18 }),
            );
        }
        p.rounded(Rect::new(12., 37., 24., 4.), 2., ink.alpha(0.10));
        for y in [16., 25., 34.] {
            p.rounded(Rect::new(48., y, 3., 3.), 1.5, sage);
            p.rounded(Rect::new(53., y, 9., 3.), 1.5, sage.alpha(0.55));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;
    use serde_json::json;
    struct Fixture(Conversation);
    impl cpui::App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    fn fixture(width: f32, dark: bool) -> Driver<Fixture> {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        app.product.thread.as_mut().unwrap().title = "会话与侧边工具".into();
        app.product.agents.push(serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}})).unwrap());
        app.timeline = Default::default();
        app.timeline.set(arco_proto::Item {
            id: "q".into(),
            ordinal: 0,
            ts: None,
            turn_id: None,
            kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: "能一边聊天，一边查看项目文档吗？".into(),
            }]),
        });
        app.timeline.set(arco_proto::Item{id:"a".into(),ordinal:1,ts:None,turn_id:None,kind:arco_proto::ItemKind::AgentMessage{streaming:false,text:"可以。点击右上角的 **侧边面板**，选择「网页」就能在右侧打开文档。\n\n你可以拖动中间的分隔线调整宽度，也可以选中网页文字添加批注。".into()}});
        app.drafts
            .insert(app.selected.clone(), "保留当前草稿".to_owned());
        if dark {
            app.product.prefs["theme"] = json!("dark");
        }
        let mut d = Driver::with_size(Fixture(app), width, if width < 1000. { 600. } else { 740. });
        d.frame();
        d
    }
    #[test]
    fn header_actions_stay_outside_the_caption_when_resizing() {
        let mut d = fixture(1260., false);
        let t = d.app.0.product.thread.as_mut().unwrap();
        t.title = "long title ".repeat(50);
        t.cwd = Some("D:/this-is-a-very-long-folder-name".into());
        for (width, zoom, dpi, maximized) in [
            (1260., 1., 1., false),
            (1280., 1.1, 1.5, true),
            (740., 1.1, 1.5, false),
            (530., 1.1, 1.5, false),
            (512., 1.1, 1.5, false),
            (900., 1.5, 1.25, true),
            (640., 1.5, 1.25, false),
            (480., 1.5, 1.25, false),
            (1260., 1., 1., false),
        ] {
            d.app.0.product.prefs["uiZoom"] = json!(zoom);
            d.r = cpui::Offscreen::with_fonts(
                width,
                460.,
                dpi,
                &assets::fonts(&d.app.0.product.prefs),
            )
            .unwrap();
            d.ctx.set_window_maximized(maximized);
            for _ in 0..3 {
                d.frame();
            }
            let button = |key| d.node(Role::Button, assets::t(key));
            let panel = button("panel.show").bounds().unwrap();
            let more = button("thread.more").bounds().unwrap();
            let minimize = button("window.minimize").bounds().unwrap();
            let maximize = button(if maximized {
                "window.restore"
            } else {
                "window.maximize"
            });
            crate::render_tests::save(&d.r, &format!("hdr-{width}-{zoom}"));
            assert!(
                more.x1 <= panel.x0 + 0.5 && panel.x1 + 10. <= minimize.x0,
                "{width} at {zoom}: {more:?}, {panel:?}, {minimize:?}"
            );
            let usage = d.node(Role::Button, "用量").bounds().unwrap();
            assert!(
                usage.x1 <= f64::from(width / zoom) - 20.,
                "{width}: {usage:?}"
            );
            let output = d.click_at(crate::test_driver::center(&maximize));
            assert_eq!(output.window_maximized, Some(!maximized));
            assert!(!d.app.0.panel_picker);
        }
    }

    #[test]
    fn compact_header_keeps_panel_and_moves_shortcuts_to_more() {
        let mut d = fixture(530., false);
        d.click(Role::Button, assets::t("thread.more"));
        d.frame();
        for key in ["changes.title", "files.title", "find.placeholder"] {
            d.node(Role::MenuItem, assets::t(key));
        }
        d.click(Role::MenuItem, assets::t("find.placeholder"));
        assert!(d.app.0.product.finder.open);
        d.frame();
        open(&mut d);
    }

    fn open(d: &mut Driver<Fixture>) {
        d.click(Role::Button, assets::t("panel.show"));
        assert!(d.frame().open_windows.is_empty());
        d.frame();
        assert!(d.app.0.panel_picker);
        assert!(d.app.0.browser.is_none());
    }

    #[test]
    fn losing_the_web_tool_does_not_transfer_its_press_to_files() {
        let mut d = fixture(1280., false);
        open(&mut d);
        let web = d.node(Role::Button, assets::t("panel.web"));
        d.ctx.input.pointer = Some(crate::test_driver::center(&web));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.app.0.link_ui.available = Some(false);
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        assert!(d.app.0.panel_picker && !d.app.0.workspace.open);
    }

    #[test]
    fn launcher_scrolls_to_the_last_tool_with_large_system_text() {
        let mut d = fixture(900., false);
        open(&mut d);
        d.ctx.set_system_text_scale(2.);
        for _ in 0..3 {
            d.frame();
        }
        d.ctx.input.pointer = Some((740., 300.));
        d.ctx.input.scroll = 10_000.;
        for _ in 0..4 {
            d.frame();
        }
        let ask = d.node(Role::Button, assets::t("side.title"));
        assert!(ask.bounds().unwrap().y1 <= 600.);
        d.click_node(&ask);
        assert!(d.app.0.side_open());
    }

    #[test]
    fn launcher_opens_existing_tools_and_preserves_the_draft() {
        for (tool, tab) in [
            ("panel.web", "web"),
            ("files.title", "files"),
            ("Git", "changes"),
            ("side.title", "side"),
        ] {
            let mut d = fixture(1280., false);
            open(&mut d);
            if tab == "web" {
                crate::render_tests::save(&d.r, "side-panel");
            }
            let row = d
                .nodes()
                .into_iter()
                .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some(assets::t(tool)))
                .unwrap()
                .1;
            d.click_node(&row);
            assert!(d.frame().open_windows.is_empty());
            let app = &d.app.0;
            assert!(!app.panel_picker, "{tab}");
            match tab {
                "web" => {
                    assert!(app.browser_open());
                    crate::render_tests::save(&d.r, "side-panel-web");
                }
                "side" => assert!(app.side_open()),
                _ => {
                    assert!(app.workspace.open);
                    assert_eq!(app.workspace.tab, tab);
                }
            }
            assert_eq!(app.drafts[&app.selected], "保留当前草稿");
        }
    }
    #[test]
    fn picker_closes_and_returns_to_the_open_page() {
        for (width, dark, name) in [
            (900., false, "side-panel-small"),
            (1280., true, "side-panel-dark"),
        ] {
            let mut d = fixture(width, dark);
            open(&mut d);
            crate::render_tests::save(&d.r, name);
            d.key(cpui::Key::Escape);
            d.frame();
            assert!(!d.app.0.panel_picker);
            open(&mut d);
            d.click(Role::Button, assets::t("panel.web"));
            d.frame();
            d.type_text("example.org");
            d.click(Role::Button, assets::t("panel.switch"));
            d.frame();
            assert!(d.app.0.panel_picker);
            d.click(Role::Button, assets::t("panel.web"));
            d.frame();
            assert!(d.app.0.browser_open());
            assert_eq!(d.node(Role::TextInput, "网址").value(), Some("example.org"));
        }
    }
}
