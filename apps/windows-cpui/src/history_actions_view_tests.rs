use super::*;
use crate::test_driver::Driver;
use cpui::{App, Context, Key, Offscreen, accesskit::Role};

const MESSAGE: &str = "Message action geometry stays independent from toolbar controls.";

struct Page {
    prefs: Value,
    index: Index,
    projection: crate::work_projection::Projection,
    caps: Caps,
    math: crate::math::Math,
    images: crate::inline_images::Images,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.prefs, ui.theme().is_dark());
        let background = ui.theme().background;
        ui.column().fill().gap(0).bg(background).children(|ui| {
            ui.button("Header neighbor").small();
            let (_, body) = ui
                .column()
                .w_fill()
                .px(24)
                .py(8)
                .children_with_response(|ui| {
                    crate::paint_block(
                        ui,
                        &crate::document::Block::User(MESSAGE.into()),
                        &mut self.math,
                        &mut self.images,
                        "",
                    );
                });
            row_with_message(ui, &self.index, &self.projection, 1, &self.caps, 0., &body);
            ui.text("Answer neighbor")
                .w_fill()
                .text_size(assets::chat_style().0);
            row(ui, &self.index, &self.projection, 3, &self.caps, 0.);
            ui.button("Footer neighbor").small();
        });
    }
}
fn fixture(font_size: f32, dark: bool) -> Page {
    let item = |ordinal, kind| Item {
        id: format!("actions-{ordinal}"),
        ordinal,
        ts: Some(1_700_000_000_000),
        turn_id: Some("actions-turn".into()),
        kind,
    };
    let mut index = Index::default();
    index.set(&item(
        1,
        ItemKind::user(vec![ContentBlock::Text {
            text: MESSAGE.into(),
        }]),
    ));
    index.set(&item(
        2,
        ItemKind::AgentMessage {
            text: "Answer neighbor".into(),
            streaming: false,
        },
    ));
    index.set(&item(
        3,
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            duration_ms: Some(1500),
            usage: None,
        },
    ));
    Page {
        prefs: json!({"language":"en","themeId":"default","theme":if dark {"dark"} else {"light"},"chatFontSize":font_size}),
        index,
        projection: Default::default(),
        caps: Caps {
            idle: true,
            edit: arco_proto::HistoryEditCapabilities {
                rewind_files: true,
                rollback_conversation: true,
                ..Default::default()
            },
            fork: arco_proto::ForkCapabilities {
                whole: true,
                at_turn: true,
            },
            ..Default::default()
        },
        math: Default::default(),
        images: Default::default(),
    }
}
fn region(d: &Driver<Page>, rect: cpui::accesskit::Rect, scale: f32) -> Vec<u32> {
    let image = d.r.snapshot();
    let left = (rect.x0 as f32 * scale).floor().max(0.) as usize;
    let top = (rect.y0 as f32 * scale).floor().max(0.) as usize;
    let right = (rect.x1 as f32 * scale).ceil().min(image.width as f32) as usize;
    let bottom = (rect.y1 as f32 * scale).ceil().min(image.height as f32) as usize;
    (top..bottom)
        .flat_map(|y| {
            image.pixels[y * image.width as usize + left..y * image.width as usize + right]
                .iter()
                .copied()
        })
        .collect()
}
/// Lets the 120 ms reveal finish in real time.
fn settle(d: &mut Driver<Page>) {
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.frame();
    }
}
#[test]
fn message_actions_keep_shipping_targets_and_reveal_on_whole_body_hover_or_tab_without_layout_changes()
 {
    for (width, dpi, zoom, font_size, dark) in [
        (900., 1., 1., 14., false),
        (900., 1.25, 1., 14., true),
        (420., 1.25, 1., 15.5, false),
        (640., 1.25, 1.5, 15.5, false),
        (640., 1.25, 1.5, 15.5, true),
    ] {
        let app = fixture(font_size, dark);
        let theme = assets::theme(&app.prefs, dark);
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 520., dpi, &assets::fonts(&app.prefs)).unwrap(),
            ctx: Context::new(theme),
            app,
        };
        d.ctx.set_zoom(zoom);
        d.ctx.input.pointer = Some((-20., -20.));
        for _ in 0..5 {
            d.frame();
        }
        let scale = dpi * zoom;
        let copy = d
            .node(Role::Button, assets::t("common.copy"))
            .bounds()
            .unwrap();
        let header = d.node(Role::Button, "Header neighbor").bounds().unwrap();
        let footer = d.node(Role::Button, "Footer neighbor").bounds().unwrap();
        assert_action_layout(&d, width / zoom, copy, header, footer);
        let hidden = region(&d, copy, scale);
        let background = *d.r.snapshot().pixels.last().unwrap();
        check_body_hover(&mut d, copy, footer, scale, &hidden, background);
        assert_icon_pixels(&d, copy, scale, background);
        check_keyboard(&mut d, copy, header, footer, scale, &hidden);
    }
}

fn assert_action_layout(
    d: &Driver<Page>,
    width: f32,
    copy: cpui::accesskit::Rect,
    header: cpui::accesskit::Rect,
    footer: cpui::accesskit::Rect,
) {
    let copy_label = assets::t("common.copy");
    let answer_copy = d
        .node(Role::Button, assets::t("item.copyAnswer"))
        .bounds()
        .unwrap();
    for (label, size) in [
        (copy_label, 20.),
        (assets::t("history.rewindFiles"), 20.),
        (assets::t("history.rollback"), 20.),
        (assets::t("item.copyAnswer"), 24.),
        (assets::t("item.forkFromHere"), 24.),
    ] {
        let r = d.node(Role::Button, label).bounds().unwrap();
        assert!(
            (r.width() - size).abs() < 0.1 && (r.height() - size).abs() < 0.1,
            "{label}: {r:?}"
        );
        // The answer's actions start where its text does, and the user's end where theirs does.
        let inset = f64::from(crate::conversation_view::ROW_PAD);
        assert!(r.x0 >= inset - 0.1 && r.x1 <= f64::from(width) - inset + 0.1);
    }
    assert!(
        (header.height() - 28.).abs() < 0.1 && (footer.height() - 28.).abs() < 0.1,
        "Only message actions get the smaller target"
    );
    assert!(copy.y1 <= answer_copy.y0 && answer_copy.y1 <= footer.y0);
}
fn check_body_hover(
    d: &mut Driver<Page>,
    copy: cpui::accesskit::Rect,
    footer: cpui::accesskit::Rect,
    scale: f32,
    hidden: &[u32],
    background: u32,
) {
    let copy_label = assets::t("common.copy");
    assert!(
        hidden.iter().all(|pixel| *pixel == background),
        "User actions should be visually hidden while still accessible and tabbable"
    );
    let user = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.role() == Role::Label && n.value() == Some(MESSAGE))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(
        user.y1 < copy.y0,
        "The test must hover the bubble, not its action icons"
    );
    d.ctx.input.pointer = Some((
        ((user.x0 + user.x1) * 0.5) as f32,
        ((user.y0 + user.y1) * 0.5) as f32,
    ));
    d.frame();
    let early = region(d, copy, scale);
    settle(d);
    let revealed = region(d, copy, scale);
    assert_ne!(
        hidden, revealed,
        "Hovering message text reveals the complete action strip"
    );
    assert_ne!(
        early, revealed,
        "The strip fades in over 120 ms rather than snapping on"
    );
    assert_eq!(copy, d.node(Role::Button, copy_label).bounds().unwrap());
    assert_eq!(
        footer,
        d.node(Role::Button, "Footer neighbor").bounds().unwrap()
    );
}
fn assert_icon_pixels(d: &Driver<Page>, copy: cpui::accesskit::Rect, scale: f32, background: u32) {
    // The icon is 12px within the 20px target; no pointer is over this target.
    let image = d.r.snapshot();
    let left = (copy.x0 as f32 * scale).floor() as usize;
    let top = (copy.y0 as f32 * scale).floor() as usize;
    let right = (copy.x1 as f32 * scale).ceil() as usize;
    let bottom = (copy.y1 as f32 * scale).ceil() as usize;
    let mut painted = 0;
    for y in top..bottom {
        for x in left..right {
            if image.pixels[y * image.width as usize + x] != background {
                painted += 1;
                assert!(
                    (x as f32) >= copy.x0 as f32 * scale + 3. * scale - 1.
                        && (x as f32) <= copy.x1 as f32 * scale - 3. * scale + 1.
                );
                assert!(
                    (y as f32) >= copy.y0 as f32 * scale + 3. * scale - 1.
                        && (y as f32) <= copy.y1 as f32 * scale - 3. * scale + 1.
                );
            }
        }
    }
    assert!(
        painted > 0,
        "The visible action must paint its real SVG icon"
    );
}
fn check_keyboard(
    d: &mut Driver<Page>,
    copy: cpui::accesskit::Rect,
    header: cpui::accesskit::Rect,
    footer: cpui::accesskit::Rect,
    scale: f32,
    hidden: &[u32],
) {
    let copy_label = assets::t("common.copy");
    let copy_id = d.id(Role::Button, copy_label);
    d.ctx.input.pointer = Some((-20., -20.));
    settle(d);
    assert_eq!(hidden, region(d, copy, scale));
    for _ in 0..12 {
        if d.ctx.accessibility().focus == copy_id {
            break;
        }
        d.key(Key::Tab);
    }
    assert_eq!(
        d.ctx.accessibility().focus,
        copy_id,
        "Tab must reach the initially transparent action"
    );
    assert_ne!(
        hidden,
        region(d, copy, scale),
        "Keyboard focus reveals the strip"
    );
    assert_eq!(copy, d.node(Role::Button, copy_label).bounds().unwrap());
    assert_eq!(
        header,
        d.node(Role::Button, "Header neighbor").bounds().unwrap()
    );
    assert_eq!(
        footer,
        d.node(Role::Button, "Footer neighbor").bounds().unwrap()
    );
    d.ctx.input.keys.push(Key::Enter);
    let copied = d.frame().clipboard.or_else(|| d.frame().clipboard);
    assert_eq!(copied.as_deref(), Some(MESSAGE));
    d.click(Role::Button, "Footer neighbor");
    for _ in 0..3 {
        d.frame();
    }
    assert_eq!(
        hidden,
        region(d, copy, scale),
        "Leaving the message and focus hides actions without removing their layout"
    );
    assert_eq!(copy, d.node(Role::Button, copy_label).bounds().unwrap());
}
