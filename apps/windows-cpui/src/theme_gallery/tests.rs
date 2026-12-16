use super::*;
use crate::test_driver::Driver;
use cpui::{
    App, Key,
    accesskit::{Node, Role, Toggled},
};

struct Page {
    conversation: Conversation,
    full: bool,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let prefs = &self.conversation.product.prefs;
        ui.set_themes(assets::theme(prefs, false), assets::theme(prefs, true));
        ui.set_appearance(assets::appearance(prefs));
        assets::set_current(prefs, ui.theme().is_dark());
        ui.column().w_fill().gap(16).children(|ui| {
            if self.full {
                self.conversation.appearance_settings(ui);
            } else {
                self.conversation.appearance_mode(ui);
                self.conversation.theme_gallery(ui);
            }
        });
    }
}

fn page() -> Page {
    let mut conversation = Conversation::default();
    conversation.product.prefs = json!({"language":"en","theme":"system","themeId":"default","chatFontSize":15.5,"codeWrap":true});
    Page {
        conversation,
        full: false,
    }
}

fn name(id: &str) -> String {
    let theme = assets::product()["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|theme| theme["id"] == id)
        .unwrap();
    assets::text(
        &json!({"language":"en"}),
        theme["nameKey"].as_str().unwrap(),
    )
}

fn settled(width: f32, zoom: f32) -> Driver<Page> {
    let mut driver = Driver::with_size(page(), width, 2200.);
    driver.ctx.set_zoom(zoom);
    for _ in 0..4 {
        driver.frame();
    }
    driver
}

fn inside(node: &Node, width: f32) {
    let rect = node.bounds().unwrap();
    assert!(
        rect.x0 >= -0.5 && rect.x1 <= f64::from(width + 0.5),
        "{}: {rect:?} exceeds {width}",
        node.label().unwrap_or_default()
    );
    assert!(rect.y1 > rect.y0 && rect.x1 > rect.x0);
}

#[test]
fn appearance_modes_are_real_radio_buttons_and_apply_only_the_mode() {
    let mut d = settled(700., 1.);
    assert_eq!(
        d.node(Role::RadioButton, "System").toggled(),
        Some(Toggled::True)
    );
    d.click(Role::RadioButton, "Light");
    assert_eq!(d.app.conversation.product.prefs["theme"], "light");
    d.key(Key::Right);
    assert_eq!(d.app.conversation.product.prefs["theme"], "dark");
    d.key(Key::End);
    assert_eq!(d.app.conversation.product.prefs["theme"], "system");
    assert_eq!(d.app.conversation.product.prefs["themeId"], "default");
    assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
}

#[test]
fn gallery_selection_works_by_pointer_and_keyboard_with_pressed_state() {
    let mut d = settled(700., 1.);
    let paper = name("paper");
    d.click(Role::Button, &paper);
    d.frame();
    assert_eq!(d.app.conversation.product.prefs["themeId"], "paper");
    assert_eq!(d.node(Role::Button, &paper).toggled(), Some(Toggled::True));
    let parchment = name("parchment");
    let target = d.id(Role::Button, &parchment);
    for _ in 0..64 {
        if d.ctx.accessibility().focus == target {
            break;
        }
        d.key(Key::Tab);
    }
    assert_eq!(d.ctx.accessibility().focus, target);
    d.key(Key::Space);
    d.frame();
    assert_eq!(d.app.conversation.product.prefs["themeId"], "parchment");
    assert_eq!(d.node(Role::Button, &paper).toggled(), Some(Toggled::False));
    assert_eq!(
        d.node(Role::Button, &parchment).toggled(),
        Some(Toggled::True)
    );
    assert_eq!(d.app.conversation.product.prefs["theme"], "system");
    assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
}

#[test]
fn gallery_balances_columns_and_keeps_header_and_modes_inside_at_zoom() {
    for (width, zoom, columns) in [
        (300., 1., 1),
        (480., 1., 2),
        (600., 1., 2),
        (700., 1., 4),
        (700., 1.5, 2),
        (420., 1.5, 1),
    ] {
        let d = settled(width, zoom);
        let logical_width = width / zoom;
        let cards: Vec<_> = ["paper", "parchment", "solarized", "rose-pine"]
            .map(|id| d.node(Role::Button, &name(id)))
            .into_iter()
            .collect();
        let first = cards[0].bounds().unwrap();
        for (index, card) in cards.iter().enumerate() {
            inside(card, logical_width);
            let rect = card.bounds().unwrap();
            if index < columns {
                assert!((rect.y0 - first.y0).abs() < 0.5);
            } else {
                assert!(rect.y0 > first.y1 + 4.);
            }
            if index % columns == 0 {
                assert!((rect.x0 - first.x0).abs() < 0.5);
            }
            if index % columns != 0 {
                assert!(rect.x0 > cards[index - 1].bounds().unwrap().x1 + 4.);
            }
        }
        for label in ["Light", "Dark", "System"] {
            inside(&d.node(Role::RadioButton, label), logical_width);
        }
        for label in ["Import JSON", "New theme"] {
            inside(&d.node(Role::Button, label), logical_width);
        }
    }
}

#[test]
fn customizing_an_unselected_card_preserves_selection_and_new_copies_active_theme() {
    let mut d = settled(700., 1.);
    let rect = d.node(Role::Button, &name("paper")).bounds().unwrap();
    d.ctx.input.pointer = Some(((rect.x1 - 18.) as f32, (rect.y0 + 18.) as f32));
    d.frame();
    let action = d
        .nodes()
        .into_iter()
        .find(|(_, node)| {
            node.role() == Role::Button
                && node.label() == Some("Customize")
                && node.bounds().is_some_and(|b| {
                    b.x0 >= rect.x0 && b.x1 <= rect.x1 && b.y0 >= rect.y0 && b.y1 <= rect.y1
                })
        })
        .unwrap()
        .1;
    d.click_node(&action);
    assert_eq!(d.app.conversation.product.prefs["themeId"], "default");
    let edit = d.app.conversation.product.theme.editing.as_ref().unwrap();
    assert_ne!(edit["id"], "paper");
    assert_eq!(
        edit["light"]["background"],
        crate::colors::string(assets::color(
            &assets::product()["themes"][0]["light"]["background"]
        ))
    );
    let mut fresh = page();
    fresh.conversation.product.prefs["customThemes"] = json!([{"id":"my-custom","name":"Keep original","appearance":"light","light":{"background":"#ffffff","foreground":"#111111","primary":"#008080","sidebar":"#fafafa","card":"#f0f0f0","messageSurface":"#eeeeee"}}]);
    fresh.conversation.product.prefs["themeId"] = json!("my-custom");
    let mut d = Driver::with_size(fresh, 700., 2200.);
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, "New theme");
    let edit = d.app.conversation.product.theme.editing.as_ref().unwrap();
    assert_ne!(edit["id"], "my-custom");
    assert_eq!(edit["name"], "My theme");
    assert_eq!(edit["dark"], edit["light"]);
    assert_eq!(d.app.conversation.product.prefs["themeId"], "my-custom");
    assert_eq!(
        d.app.conversation.product.prefs["customThemes"][0]["name"],
        "Keep original"
    );
}

#[test]
fn appearance_keeps_reading_controls_below_gallery_without_resetting_decimal_font_size() {
    let mut fixture = page();
    fixture.full = true;
    let mut d = Driver::with_size(fixture, 700., 2200.);
    d.ctx.set_zoom(1.5);
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
    let last_card = d.node(Role::Button, &name("iris")).bounds().unwrap();
    let paper = d
        .node(
            Role::Switch,
            &assets::text(&d.app.conversation.product.prefs, "settings.paperGrain"),
        )
        .bounds()
        .unwrap();
    assert!(paper.y0 > last_card.y1);
    for (_, node) in d
        .nodes()
        .iter()
        .filter(|(_, node)| node.role() == Role::Switch)
    {
        inside(node, 700. / 1.5);
    }
    let font = d.node(
        Role::SpinButton,
        &assets::text(&d.app.conversation.product.prefs, "settings.fontScale"),
    );
    assert_eq!(font.numeric_value(), Some(15.5));
    assert!(font.bounds().unwrap().y0 > paper.y1);
    inside(&font, 700. / 1.5);
}

#[test]
fn gallery_paints_original_palettes_and_honors_a_single_mode_custom_theme() {
    let rgb = |color: &Value| {
        (color[0].as_u64().unwrap() as u32) << 16
            | (color[1].as_u64().unwrap() as u32) << 8
            | color[2].as_u64().unwrap() as u32
    };

    for (width, zoom) in [(700., 1.), (480., 1.), (420., 1.5)] {
        let mut d = settled(width, zoom);
        for dark in [false, true, false] {
            let mode = if dark { "dark" } else { "light" };
            d.app.conversation.product.prefs["theme"] = json!(mode);
            for _ in 0..3 {
                d.frame();
            }
            assert_eq!(d.ctx.theme().is_dark(), dark);
            assert_eq!(d.ctx.theme().motion, 0.);
            assert_eq!(d.app.conversation.product.prefs["chatFontSize"], 15.5);
            for theme in assets::product()["themes"].as_array().unwrap() {
                let id = theme["id"].as_str().unwrap();
                let card = d.node(Role::Button, &name(id));
                inside(&card, width / zoom);
                assert_eq!(
                    sample_pixel(&d, &card, false),
                    rgb(&theme[mode]["background"]),
                    "{id} {mode} background at {width}/{zoom}"
                );
                assert_eq!(
                    sample_pixel(&d, &card, true),
                    rgb(&theme[mode]["sidebar"]),
                    "{id} {mode} sidebar at {width}/{zoom}"
                );
            }
        }
    }
    let mut fixture = page();
    fixture.conversation.product.prefs["theme"] = json!("dark");
    fixture.conversation.product.prefs["customThemes"] = json!([{"id":"one-mode","name":"Light only preview","appearance":"light","light":{"background":"#ffffff","foreground":"#111111","sidebar":"#f8f8f8"},"dark":{"background":"#101010","foreground":"#eeeeee","sidebar":"#161616"}}]);
    let mut d = Driver::with_size(fixture, 700., 2200.);
    for _ in 0..3 {
        d.frame();
    }
    assert!(d.ctx.theme().is_dark());
    assert_eq!(
        sample_pixel(&d, &d.node(Role::Button, "Light only preview"), false),
        0xffffff
    );
}

fn sample_pixel(d: &Driver<Page>, node: &Node, sidebar: bool) -> u32 {
    let bounds = node.bounds().unwrap();
    let x = if sidebar {
        bounds.x0 + 4.
    } else {
        bounds.x0 + (bounds.x1 - bounds.x0) * 0.65
    };
    let y = bounds.y0 + 48.;
    let image = d.r.snapshot();
    let scale = d.ctx.zoom();
    image.pixels
        [(y * f64::from(scale)) as usize * image.width as usize + (x * f64::from(scale)) as usize]
        & 0xffffff
}
