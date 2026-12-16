use super::*;

use crate::test_driver::Driver;
use cpui::{App, Context, Offscreen, Theme, accesskit::Role};
use serde_json::json;
pub(super) struct Page(pub(super) crate::Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
pub(super) fn composer() -> crate::Conversation {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.connected = true;
    app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
    app.product.options = [
        (
            "model",
            ConfigCategory::Model,
            "Observer fixture model with a deliberately long capability label",
        ),
        ("thinking", ConfigCategory::ThoughtLevel, "low"),
        ("sandbox", ConfigCategory::Mode, "Read only"),
        ("approvalPolicy", ConfigCategory::Mode, "On request"),
    ]
    .into_iter()
    .map(|(id, category, label)| ConfigOption {
        id: id.into(),
        name: id.into(),
        category,
        current_value: "current".into(),
        description: None,
        choices: vec![ConfigChoice {
            value: "current".into(),
            name: label.into(),
            description: None,
            group: None,
            danger: false,
        }],
    })
    .collect();
    app
}
pub(super) fn render(window: f32, app: crate::Conversation) -> Driver<Page> {
    let fonts = assets::fonts(&app.product.prefs);
    let mut driver = Driver {
        r: Offscreen::with_fonts(window, 820.8, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: Page(app),
    };
    for _ in 0..5 {
        driver.frame();
    }
    driver
}
pub(super) fn verify_bounds(driver: &Driver<Page>, window: f32, fresh: bool) {
    let input = driver
        .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
        .bounds()
        .unwrap();
    let chip = "Observer fixture model with a deliberately long capability label Low";
    let captions = [
        chip,
        "Observer fixture model with a deliberately long capability label",
        "Low",
        "Read only",
        "On request",
        "Codex",
        assets::t("composer.add"),
        assets::t("composer.send"),
        assets::t("voice.dictate"),
        assets::t("composer.moreOptions"),
    ];
    for (_, node) in driver.nodes().into_iter().filter(|(_, n)| {
        n.role() == Role::Button
            && n.label().is_some_and(|label| captions.contains(&label))
            && n.bounds().is_some_and(|r| r.y0 >= input.y0)
    }) {
        let rect = node.bounds().unwrap();
        assert!(
            rect.x0 >= input.x0 - 12. && rect.x1 <= input.x1 + 12. && rect.y1 <= 820.8,
            "window={window},fresh={fresh},{}: {input:?} {rect:?}",
            node.label().unwrap_or_default()
        );
    }
    let model = driver.nodes().into_iter().find(|(_, n)| {
        n.role() == Role::Button
            && n.label() == Some("Observer fixture model with a deliberately long capability label")
    });
    if let Some((_, node)) = model {
        assert!(node.bounds().unwrap().width() <= 208.1);
    }
    assert!(driver.node(Role::Button, chip).bounds().unwrap().width() < 240.5);
}
pub(super) fn check_overflow(driver: &mut Driver<Page>, window: f32, fresh: bool) {
    let more = assets::t("composer.moreOptions");
    if driver
        .nodes()
        .iter()
        .any(|(_, n)| n.role() == Role::Button && n.label() == Some(more))
    {
        let buttons = driver.nodes();
        let hidden: Vec<_> = driver
            .app
            .0
            .product
            .options
            .iter()
            .filter(|option| {
                !matches!(
                    option.category,
                    ConfigCategory::Model | ConfigCategory::ThoughtLevel
                )
            })
            .map(label)
            .filter(|label| {
                !buttons
                    .iter()
                    .any(|(_, node)| node.role() == Role::Button && node.label() == Some(*label))
            })
            .map(str::to_owned)
            .collect();
        assert!(
            !hidden.is_empty(),
            "The overflow must contain omitted options"
        );
        driver.click(Role::Button, more);
        for caption in hidden {
            let choice = driver.node(Role::MenuItemCheckBox, &caption);
            assert_eq!(
                choice.toggled(),
                Some(cpui::accesskit::Toggled::True),
                "window={window},fresh={fresh},caption={caption}"
            );
        }
    }
}

pub(super) fn verify_controls(driver: &Driver<Page>, case: &str) {
    let model = "Observer fixture model with a deliberately long capability label";
    let chip = "Observer fixture model with a deliberately long capability label Low";
    let captions = [model, "Low", "Read only", "On request"];
    let input = driver
        .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
        .bounds()
        .unwrap();
    let sends = [
        assets::t("composer.send"),
        assets::t("composer.queue"),
        assets::t("composer.steer"),
    ];
    let labels: Vec<&str> = captions
        .into_iter()
        .chain(sends)
        .chain([
            chip,
            assets::t("composer.add"),
            assets::t("composer.stop"),
            assets::t("composer.sendOptions"),
            assets::t("composer.moreOptions"),
            assets::t("voice.dictate"),
        ])
        .collect();
    let controls: Vec<_> = driver
        .nodes()
        .into_iter()
        .filter(|(_, n)| n.role() == Role::Button)
        .filter_map(|(_, n)| {
            let label = n.label()?;
            let rect = n.bounds()?;
            (labels.contains(&label) && rect.y0 >= input.y1 - 1.).then(|| (label.to_owned(), rect))
        })
        .collect();
    verify_spacing(&controls, &sends, input, case, chip);
}
fn verify_spacing(
    controls: &[(String, cpui::accesskit::Rect)],
    sends: &[&str],
    input: cpui::accesskit::Rect,
    case: &str,
    chip: &str,
) {
    assert!(
        controls
            .iter()
            .any(|(label, _)| sends.contains(&label.as_str())),
        "{case}: the send control must stay on the card: {controls:?}"
    );
    for (label, rect) in controls {
        assert!(
            rect.x0 >= input.x0 - 12.5 && rect.x1 <= input.x1 + 12.5,
            "{case}: {label} leaves the composer card: input={input:?}, control={rect:?}"
        );
    }
    for (at, (label, rect)) in controls.iter().enumerate() {
        for (other, next) in &controls[at + 1..] {
            let same_line = rect.y0 < next.y1 - 1. && next.y0 < rect.y1 - 1.;
            assert!(
                !same_line || rect.x1 <= next.x0 + 0.5 || next.x1 <= rect.x0 + 0.5,
                "{case}: {label} overlaps {other}: {rect:?} {next:?}"
            );
        }
    }
    let (_, rect) = (controls.iter().find(|(label, _)| label == chip))
        .unwrap_or_else(|| panic!("{case}: the model control stays on the card"));
    assert!(
        (95.5..=240.5).contains(&rect.width()),
        "{case}: the model control keeps 96 to 240 pixels: {rect:?}"
    );
}
