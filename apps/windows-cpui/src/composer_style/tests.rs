use super::*;
use arco_proto::ConfigChoice;

#[cfg(windows)]
fn caption_pixels(label: &str, size: f32, dark: bool, truncate: bool, delta: f32) -> Vec<u32> {
    use cpui::{App, Context, IconName, Offscreen, Theme};
    struct Page {
        label: String,
        truncate: bool,
        delta: f32,
        width: f32,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.width = width(ui, &self.label, 208.) + self.delta;
            if self.truncate {
                trigger(ui, &self.label, IconName::Cpu, self.width, None);
            } else {
                ui.with_theme(trigger_theme(ui), |ui| {
                    ui.button(&self.label)
                        .icon(IconName::Cpu)
                        .icon_size(ICON_SIZE)
                        .ghost()
                        .small()
                        .align_start()
                        .w(self.width)
                        .tooltip(&self.label);
                });
            }
        }
    }
    let prefs = serde_json::json!({"language":"en","themeId":"default"});
    assets::set_current(&prefs, dark);
    let theme = Theme {
        font_size: size,
        motion: 0.,
        ..assets::theme(&prefs, dark)
    };
    let mut context = Context::new(theme);
    let scale = 1.25;
    let mut target = Offscreen::with_fonts(320., 48., scale, &assets::fonts(&prefs)).unwrap();
    let mut page = Page {
        label: label.into(),
        truncate,
        delta,
        width: 0.,
    };
    for _ in 0..4 {
        context.frame(&mut target, &mut page);
    }
    let snapshot = target.snapshot();
    let start = (32. * scale).ceil() as usize;
    // Up to the trigger's end, where an ellipsis would show.
    let end = ((page.width - 2.) * scale).floor() as usize;
    (0..(28. * scale).ceil() as usize)
        .flat_map(|y| {
            snapshot.pixels[y * snapshot.width as usize + start..y * snapshot.width as usize + end]
                .iter()
                .copied()
        })
        .collect()
}

#[cfg(windows)]
#[test]
fn short_trigger_captions_paint_without_ellipsis_at_real_dpi_and_decimal_sizes() {
    for size in [14., 15.5] {
        for dark in [false, true] {
            for label in [
                "Codex",
                "low",
                "Read only",
                "On request",
                "只读",
                "按需审批",
            ] {
                assert_eq!(
                    caption_pixels(label, size, dark, true, 0.),
                    caption_pixels(label, size, dark, false, 0.),
                    "{label}, size={size}, dark={dark}"
                );
            }
            // Wider than the 72-pixel least width, so the deficit reaches the caption.
            assert_ne!(
                caption_pixels("On request", size, dark, true, -4.),
                caption_pixels("On request", size, dark, false, -4.),
                "The pixel assertion must detect the original four-pixel deficit"
            );
        }
    }
    let long = "Observer fixture model with a deliberately long capability label";
    assert_ne!(
        caption_pixels(long, 14., false, true, 0.),
        caption_pixels(long, 14., false, false, 0.)
    );
}

#[cfg(windows)]
#[test]
fn corrected_trigger_widths_keep_real_composer_neighbors_and_overflow_inside_narrow_cards() {
    for window in [700., 900., 1281.6] {
        for fresh in [false, true] {
            let mut app = fixture::composer();
            app.product.prefs["chatFontSize"] = serde_json::json!(15.5);
            if fresh {
                app.selected.clear();
                app.product.thread = None;
                app.product.new_thread_open = true;
            }
            let mut driver = fixture::render(window, app);
            fixture::verify_bounds(&driver, window, fresh);
            fixture::check_overflow(&mut driver, window, fresh);
            assert_eq!(driver.app.0.product.prefs["chatFontSize"], 15.5);
        }
    }
}

#[cfg(windows)]
#[path = "tests/fixture.rs"]
mod fixture;

#[cfg(windows)]
#[test]
fn a_running_steerable_composer_keeps_one_control_line_and_its_usage_below_the_card() {
    use crate::test_driver::Driver;
    use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let captions = ["GPT-6.1-Sol", "Low", "Full access", "Never ask"];
    // Steps under the 10-pixel error the send-options estimate once had, so a width where
    // the last shown option no longer fits on the control line cannot be skipped.
    for window in (760..=1000).step_by(6).map(|w| w as f32) {
        let (app, fonts) = composer_fixture(&captions);
        let mut driver = Driver {
            r: Offscreen::with_fonts(window, 820.8, 1.25, &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..Theme::light()
            }),
            app: Page(app),
        };
        for _ in 0..4 {
            driver.frame();
        }
        let bounds = |role, label: &str| driver.node(role, label).bounds().unwrap();
        let input = bounds(Role::MultilineTextInput, assets::t("native.messageLabel"));
        let add = bounds(Role::Button, assets::t("composer.add"));
        let options = bounds(Role::Button, assets::t("composer.sendOptions"));
        let queue = bounds(Role::Button, assets::t("composer.queue"));
        for (_, node) in driver.nodes().into_iter().filter(|(_, n)| {
            n.role() == Role::Button
                && n.label().is_some_and(|label| {
                    captions.contains(&label)
                        || label == "GPT-6.1-Sol Low"
                        || label == assets::t("composer.moreOptions")
                })
        }) {
            let rect = node.bounds().unwrap();
            assert!(
                (rect.y0 - add.y0).abs() < 1.,
                "window={window},{}: {add:?} {rect:?}",
                node.label().unwrap_or_default()
            );
        }
        assert!(
            options.x1 <= input.x1 + 12.,
            "window={window}: {input:?} {options:?}"
        );
        let context = bounds(
            Role::Button,
            &assets::t("composer.contextUsed").replace("{n}", "45"),
        );
        assert!(
            context.y0 >= queue.y1 + 8. - 0.5 && context.x1 <= input.x1 + 12.,
            "window={window}: {queue:?} {context:?}"
        );
    }
}

#[cfg(windows)]
fn composer_fixture(captions: &[&str; 4]) -> (crate::Conversation, cpui::FontSet) {
    use serde_json::json;
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["runningSendMode"] = json!("queue");
    app.product.connected = true;
    app.product.agents = serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}}])).unwrap();
    if let Some(thread) = app.product.thread.as_mut() {
        thread.status = arco_proto::ThreadStatus::Running;
        thread.live = true;
    }
    app.drafts.insert(app.selected.clone(), "Next step".into());
    app.product.usage.last_turn = Some(arco_proto::TokenUsage {
        input: Some(450),
        context_window: Some(1000),
        ..Default::default()
    });
    app.product.usage.output_speed = Some(arco_proto::OutputSpeed {
        tokens: 286,
        ms: 10_000,
        approximate: true,
        basis: Some(arco_proto::OutputSpeedBasis::TurnAverage),
        elapsed_micros: None,
    });
    app.product.options = [
        ("model", ConfigCategory::Model, captions[0]),
        ("thinking", ConfigCategory::ThoughtLevel, captions[1]),
        ("sandbox", ConfigCategory::Mode, captions[2]),
        ("approvalPolicy", ConfigCategory::Mode, captions[3]),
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
    let fonts = assets::fonts(&app.product.prefs);
    (app, fonts)
}

#[cfg(windows)]
#[test]
fn narrow_composers_shrink_the_first_trigger_and_never_clip_the_send_controls() {
    let mut cases: Vec<_> = (360..=760)
        .step_by(20)
        .flat_map(|window| [(window as f32, false, false), (window as f32, true, false)])
        .collect();
    // A conversation beside the workspace panel is narrow in a wide window.
    cases.extend([
        (1100., false, true),
        (1100., true, true),
        (1300., true, true),
    ]);
    for (window, running, split) in cases {
        let mut app = fixture::composer();
        app.product.prefs["sidebarCollapsed"] = serde_json::json!(true);
        if running {
            if let Some(thread) = app.product.thread.as_mut() {
                thread.status = arco_proto::ThreadStatus::Running;
            }
            app.drafts.insert(app.selected.clone(), "Next step".into());
        }
        if split {
            app.workspace.open = true;
            app.workspace.tab = "files".into();
        }
        app.product.options[1].choices[0].name = "Low".into();
        let driver = fixture::render(window, app);
        let case = format!("window={window},running={running},split={split}");
        fixture::verify_controls(&driver, &case);
    }
}

#[test]
fn planning_is_independent_of_access_and_requires_a_safe_default() {
    let option = |id: &str, category, value: &str, danger| ConfigOption {
        id: id.into(),
        name: id.into(),
        category,
        current_value: value.into(),
        description: None,
        choices: ["default", value]
            .into_iter()
            .map(|value| ConfigChoice {
                value: value.into(),
                name: value.into(),
                description: None,
                group: None,
                danger: danger && value != "default",
            })
            .collect(),
    };
    let options = vec![
        option("mode", ConfigCategory::Mode, "default", false),
        option("speed", ConfigCategory::Other, "fast", false),
        option("approvalPolicy", ConfigCategory::Mode, "never", true),
        option("model", ConfigCategory::Model, "m", false),
        option("sandbox", ConfigCategory::Mode, "workspace-write", false),
    ];
    check_independent_access(options)
}

fn check_independent_access(mut options: Vec<arco_proto::ConfigOption>) {
    let modes = access(&options, plan(&options));
    assert_eq!(modes, [4, 2, 0]);
    assert_eq!(access_shown(&options, &modes), Some(2), "danger names it");
    options[0].current_value = "plan".into();
    options[0].choices[1].value = "plan".into();
    let planning = plan(&options).unwrap();
    assert_eq!(planning.index, 0);
    assert_eq!(planning.target().value, "default");
    let modes = access(&options, Some(planning));
    assert_eq!(modes, [4, 2]);
    assert_eq!(access_shown(&options, &modes), Some(2));
    assert_eq!(switch_parts(&options[0]), None);
    assert_eq!(switch_parts(&options[1]), Some((0, 1)));
    assert_eq!(switch_parts(&options[2]), None);
    let chip = chip(&options);
    assert_eq!((chip.model, chip.effort), (Some(3), None));
    assert_eq!(chip.settings, [1]);
    assert!(!modes.iter().any(|&index| chip.contains(index)));
    assert_eq!(level_icon(&options[2].choices[1]), "triangle-alert");
    assert_eq!(level_icon(&options[4].choices[1]), "pencil");
    assert_eq!(level_icon(&options[0].choices[1]), "list-todo");
    assert_eq!(level_icon(&options[0].choices[0]), "hand");
    let mut mode = options[0].clone();
    mode.choices[0].danger = true;
    assert!(plan(std::slice::from_ref(&mode)).is_none());
    mode.choices[0].danger = false;
    mode.choices[0].value = "auto".into();
    assert!(plan(std::slice::from_ref(&mode)).is_none());
    mode.choices[0].value = "default".into();
    mode.current_value = "unknown".into();
    assert!(plan(std::slice::from_ref(&mode)).is_none());
    mode.current_value = "default".into();
    assert!(plan(&[mode.clone(), mode.clone()]).is_none());
    mode.category = ConfigCategory::Other;
    assert!(plan(&[mode]).is_none());
}
