use crate::assets;
use cpui::{Color, Key, Rect, Ui, WindowControl};

pub const CAPTION_WIDTH: f32 = 152.;

pub fn controls(ui: &mut Ui<'_>) {
    let width = ui.window_size().0;
    let foreground = ui.theme().foreground;
    let border = ui.theme().border;
    let maximized = ui.window_maximized();
    ui.row()
        .absolute()
        .left(width - 141.)
        .top(0)
        .w(141)
        .h(48)
        .gap(0)
        .items_center()
        .children(|ui| {
            ui.canvas(3, 48).paint(|p| {
                p.rect(Rect::new(0., 16., 1., 16.), border.alpha(border.a * 0.8));
            });
            for (index, label) in [
                "window.minimize",
                if maximized {
                    "window.restore"
                } else {
                    "window.maximize"
                },
                "window.close",
            ]
            .into_iter()
            .enumerate()
            {
                let hovered = ui.pointer().is_some_and(|(x, y)| {
                    x >= width - 138. + index as f32 * 46.
                        && x < width - 138. + (index + 1) as f32 * 46.
                        && (0.0..48.0).contains(&y)
                });
                ui.canvas(46, 48)
                    .focusable()
                    .keys(&[Key::Enter, Key::Space])
                    .aria_role(cpui::accesskit::Role::Button)
                    .aria_label(assets::t(label))
                    .window_control(
                        [
                            WindowControl::Minimize,
                            WindowControl::ToggleMaximize,
                            WindowControl::Close,
                        ][index],
                    )
                    .paint(|p| {
                        let background = if index == 2 && hovered {
                            Color::hex(0xe81123)
                        } else {
                            foreground.alpha(if hovered { 0.08 } else { 0. })
                        };
                        p.rect(Rect::new(0., 0., 46., 48.), background);
                        let color = if index == 2 && hovered {
                            Color::hex(0xffffff)
                        } else {
                            foreground.alpha(foreground.a * 0.8)
                        };
                        let (x, y) = (18., 19.);
                        match index {
                            0 => p.line((x, y + 5.5), (x + 10., y + 5.5), 1., color),
                            1 => {
                                if maximized {
                                    for (a, b) in [
                                        ((0.5, 2.5), (7.5, 2.5)),
                                        ((7.5, 2.5), (7.5, 9.5)),
                                        ((7.5, 9.5), (0.5, 9.5)),
                                        ((0.5, 9.5), (0.5, 2.5)),
                                        ((2.5, 2.5), (2.5, 0.5)),
                                        ((2.5, 0.5), (9.5, 0.5)),
                                        ((9.5, 0.5), (9.5, 7.5)),
                                        ((9.5, 7.5), (7.5, 7.5)),
                                    ] {
                                        p.line((x + a.0, y + a.1), (x + b.0, y + b.1), 1., color);
                                    }
                                } else {
                                    for (a, b) in [
                                        ((0.5, 0.5), (9.5, 0.5)),
                                        ((9.5, 0.5), (9.5, 9.5)),
                                        ((9.5, 9.5), (0.5, 9.5)),
                                        ((0.5, 9.5), (0.5, 0.5)),
                                    ] {
                                        p.line((x + a.0, y + a.1), (x + b.0, y + b.1), 1., color);
                                    }
                                }
                            }
                            _ => {
                                p.line((x + 0.5, y + 0.5), (x + 9.5, y + 9.5), 1., color);
                                p.line((x + 9.5, y + 0.5), (x + 0.5, y + 9.5), 1., color);
                            }
                        }
                    });
            }
        });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_driver::{Driver, center};
    use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

    struct Page;

    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().fill().children(|ui| {
                ui.text("Content remains available after resizing");
            });
            controls(ui);
        }
    }

    #[test]
    fn caption_buttons_keep_their_neighbors_and_actions_after_resize_and_restore() {
        let prefs = serde_json::json!({"language":"en","themeId":"default"});
        assets::set_current(&prefs, false);
        for (dpi, zoom) in [(1., 1.), (1.25, 1.), (1.25, 1.5)] {
            let mut d = Driver {
                r: Offscreen::with_fonts(900., 300., dpi, &assets::fonts(&prefs)).unwrap(),
                ctx: Context::new(Theme {
                    motion: 0.,
                    ..Theme::light()
                }),
                app: Page,
            };
            d.ctx.set_zoom(zoom);
            for (width, maximized) in [(900., false), (1600., true), (360., false), (900., false)] {
                d.r = Offscreen::with_fonts(width, 300., dpi, &assets::fonts(&prefs)).unwrap();
                d.ctx.set_window_maximized(maximized);
                d.frame();
                let labels = [
                    "window.minimize",
                    if maximized {
                        "window.restore"
                    } else {
                        "window.maximize"
                    },
                    "window.close",
                ];
                let buttons: Vec<_> = labels
                    .iter()
                    .map(|label| d.node(Role::Button, &assets::t(label)))
                    .collect();
                assert_eq!(
                    d.nodes()
                        .iter()
                        .filter(|(_, n)| n.role() == Role::Button)
                        .count(),
                    3
                );
                for (index, node) in buttons.iter().enumerate() {
                    let bounds = node.bounds().unwrap();
                    let right = f64::from(width / zoom - (2 - index) as f32 * 46.);
                    assert!((bounds.x1 - right).abs() < 1., "{bounds:?} right={right}");
                    assert!((bounds.x1 - bounds.x0 - 46.).abs() < 1.);
                    assert!(bounds.y0 >= 0. && bounds.y1 <= 48.01);
                }
                let snap = d.ctx.maximize_button().expect("native Snap hit rectangle");
                let maximize = buttons[1].bounds().unwrap();
                assert!((f64::from(snap.x) - maximize.x0).abs() < 1.);
                assert!((f64::from(snap.right()) - maximize.x1).abs() < 1.);
                let out = d.click_at(center(&buttons[0]));
                assert!(out.minimize_window);
                assert_eq!(out.window_maximized, None);
                assert!(!out.request_close);
                let out = d.click_at(center(&buttons[1]));
                assert_eq!(out.window_maximized, Some(!maximized));
                assert!(!out.minimize_window && !out.request_close);
                let out = d.click_at(center(&buttons[2]));
                assert!(out.request_close);
                assert!(!out.minimize_window);
                assert_eq!(out.window_maximized, None);
                for key in [Key::Enter, Key::Space] {
                    d.ctx.input.keys.push(key);
                    assert!(d.frame().request_close);
                }
                assert!(d.nodes().iter().any(|(_, n)| n.value() == Some("Content remains available after resizing")));
            }
        }
    }
}
