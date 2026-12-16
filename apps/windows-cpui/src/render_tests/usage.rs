use super::*;

#[test]
fn usage_preferences_control_the_visible_limits_and_context() {
    for (limits, context, display, expected) in [
        (true, true, "remaining", "5h 20%"),
        (true, false, "used", "5h 80%"),
        (false, true, "remaining", ""),
        (false, false, "used", ""),
    ] {
        let mut app = fixture();
        app.0.product.prefs["composerShowLimits"] = json!(limits);
        app.0.product.prefs["composerShowContext"] = json!(context);
        app.0.product.prefs["usageDisplay"] = json!(display);
        app.0.product.usage.last_turn = Some(arco_proto::TokenUsage {
            input: Some(300),
            context_window: Some(1000),
            ..Default::default()
        });
        app.0.product.usage.rate_limits =
            serde_json::from_value(json!([{"label":"5h","usedPercent":80}])).unwrap();
        let (state, _) = render(&mut app, 1152., 720.);
        let tree = state.accessibility();
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == cpui::accesskit::Role::Button)
            .filter_map(|(_, node)| node.label())
            .collect();
        assert_eq!(labels.iter().any(|label| label.starts_with("5h ")), limits);
        if limits {
            assert!(labels.contains(&expected));
        }
        assert_eq!(labels.iter().any(|label| label.contains("30%")), context);
    }
}

#[test]
fn a_new_agent_never_inherits_the_previous_threads_usage() {
    let mut app = fixture();
    app.0.product.usage.last_turn = Some(arco_proto::TokenUsage {
        input: Some(300),
        context_window: Some(1000),
        ..Default::default()
    });
    app.0.product.usage.rate_limits =
        serde_json::from_value(json!([{"label":"OLD","usedPercent":80}])).unwrap();
    app.0.new_thread(None);
    assert_eq!(app.0.product.usage, arco_proto::ThreadUsage::default());
    app.0.product.agent = "new-agent".into();
    app.0.product.agents=serde_json::from_value(json!([{"id":"new-agent","name":"New","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true},"rateLimits":[{"label":"NEW","usedPercent":50}]}])).unwrap();
    let (state, _) = render(&mut app, 1152., 720.);
    let tree = state.accessibility();
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    assert!(labels.contains(&"NEW 50%"));
    assert!(
        !labels
            .iter()
            .any(|label| label.contains("OLD") || label.contains("30%"))
    );
}

#[test]
fn the_composer_shows_the_agents_newest_limits_over_the_conversations_older_reading() {
    let mut app = fixture();
    app.0.product.prefs["usageDisplay"] = json!("used");
    app.0.product.usage.rate_limits =
        serde_json::from_value(json!([{"label":"5h","usedPercent":80}])).unwrap();
    app.0.product.agents=serde_json::from_value(json!([{"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true},"rateLimits":[{"label":"5h","usedPercent":30,"resetsAt":null}]}])).unwrap();
    let (state, _) = render(&mut app, 1152., 720.);
    let tree = state.accessibility();
    let labels: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .collect();
    assert!(labels.contains(&"5h 30%"), "{labels:?}");
    assert!(!labels.contains(&"5h 80%"));
}

#[test]
fn output_speed_footer_uses_the_precise_window_and_describes_its_basis() {
    for basis in [
        arco_proto::OutputSpeedBasis::CounterWindow,
        arco_proto::OutputSpeedBasis::TurnAverage,
    ] {
        let mut app = fixture();
        app.0.product.usage.output_speed = Some(arco_proto::OutputSpeed {
            tokens: 100,
            ms: 1000,
            approximate: true,
            basis: Some(basis),
            elapsed_micros: Some(2_000_000),
        });
        let (context, target) = render(&mut app, 1000., 720.);
        let tree = context.accessibility();
        let label = tree
            .nodes
            .iter()
            .find(|(_, n)| n.value() == Some("50.0 t/s") || n.label() == Some("50.0 t/s"))
            .expect("microsecond counter rate")
            .1
            .clone();
        assert!(
            label
                .description()
                .is_some_and(|text| text.contains(match basis {
                    arco_proto::OutputSpeedBasis::CounterWindow => "对应观测时段",
                    _ => "整轮耗时",
                }))
        );
        save(
            &target,
            match basis {
                arco_proto::OutputSpeedBasis::CounterWindow => "speed-counter",
                _ => "speed-turn",
            },
        );
    }
}

#[test]
fn overlay_tokens_follow_the_popover_palette_in_every_theme() {
    let custom = json!({"id":"custom-tip","light":{"background":"#ffffff","foreground":"#111111"},"overrides":{"light":{"popover":"#fafafa"}}});
    let mut cases: Vec<(serde_json::Value, serde_json::Value, bool)> = Vec::new();
    for theme in assets::product()["themes"].as_array().unwrap() {
        for dark in [false, true] {
            let palette = theme[if dark { "dark" } else { "light" }].clone();
            cases.push((json!({"themeId":theme["id"]}), palette, dark));
        }
    }
    let palette = crate::colors::tokens(&custom, false).unwrap();
    cases.push((
        json!({"themeId":"custom-tip","customThemes":[custom]}),
        palette,
        false,
    ));
    assert_eq!(cases.len(), 21);
    for (prefs, palette, dark) in cases {
        let theme = assets::theme(&prefs, dark);
        let token = |name: &str| assets::color(&palette[name]);
        let id = format!("{} dark={dark}", prefs["themeId"]);
        assert_eq!(theme.tooltip, token("popover"), "{id}");
        assert_eq!(theme.tooltip_foreground, token("foreground"), "{id}");
        assert_eq!(theme.tooltip_border, token("border"), "{id}");
        assert_eq!(theme.selection, token("primary").alpha(0.28), "{id}");
        assert_eq!(theme.scrim, token("background").alpha(0.6), "{id}");
        assert_eq!(theme.is_dark(), dark, "{id}");
    }
}

#[test]
fn a_scoped_control_tooltip_draws_popover_colors_at_the_window_text_size() {
    struct Page {
        label: &'static str,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let mut scoped = ui.theme();
            scoped.font_size_sm = 24.;
            scoped.foreground = scoped.foreground.alpha(0.8);
            ui.column().p(40).children(|ui| {
                ui.with_theme(scoped, |ui| {
                    ui.button(self.label).ghost().small().tooltip(self.label);
                });
            });
        }
    }
    let label = "Tooltip HHHH";
    for dark in [false, true] {
        // Grove separates the popover, card and border tokens clearly in both modes.
        let prefs = json!({"language":"en","themeId":"grove"});
        let theme = assets::theme(&prefs, dark);
        let mut target = Offscreen::with_fonts(400., 200., 1., &assets::fonts(&prefs)).unwrap();
        let mut context = Context::new(theme);
        let mut page = Page { label };
        context.frame(&mut target, &mut page);
        let bounds = |context: &Context, role| {
            context
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| n.role() == role)
                .and_then(|(_, n)| n.bounds())
        };
        let button = bounds(&context, cpui::accesskit::Role::Button).expect("button");
        let start = Instant::now();
        context.input.pointer = Some((
            ((button.x0 + button.x1) / 2.) as f32,
            ((button.y0 + button.y1) / 2.) as f32,
        ));
        context.input.time = Some(start);
        context.frame(&mut target, &mut page);
        context.input.time = Some(start + std::time::Duration::from_millis(300));
        for _ in 0..2 {
            context.frame(&mut target, &mut page);
        }
        let tip = bounds(&context, cpui::accesskit::Role::Tooltip).expect("tooltip");
        verify_tooltip(target, dark, button, tip, theme);
    }
}

fn verify_tooltip(
    target: cpui::Offscreen,
    dark: bool,
    button: cpui::accesskit::Rect,
    tip: cpui::accesskit::Rect,
    theme: cpui::Theme,
) {
    save(
        &target,
        &format!("tooltip-{}", if dark { "dark" } else { "light" }),
    );
    assert!((button.y0 - tip.y1 - 6.).abs() < 0.5, "{tip:?} {button:?}");
    let centers = ((tip.x0 + tip.x1) / 2., (button.x0 + button.x1) / 2.);
    assert!((centers.0 - centers.1).abs() < 1., "{tip:?} {button:?}");
    assert!(tip.y1 - tip.y0 < 32., "window text size, not 24px: {tip:?}");
    let snapshot = target.snapshot();
    let pixel = |x: f64, y: f64| {
        let value = snapshot.pixels[y as usize * snapshot.width as usize + x as usize];
        [(value >> 16) & 255, (value >> 8) & 255, value & 255].map(|c| c as i32)
    };
    let rgb = |color: cpui::Color| [color.r, color.g, color.b].map(|c| (c * 255.).round() as i32);
    let distance = |a: [i32; 3], b: [i32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap();
    let middle = ((tip.y0 + tip.y1) / 2.).floor();
    assert!(
        distance(pixel(tip.x0 + 4., middle), rgb(theme.tooltip)) <= 2,
        "background {:?}",
        pixel(tip.x0 + 4., middle)
    );
    // A dark tooltip keeps its border; a light one is outlined by a ring of shadow just
    // outside it.
    let (edge, expected) = if dark {
        (tip.x0, rgb(theme.border))
    } else {
        (tip.x0 - 1., rgb(theme.background))
    };
    let edge = distance(pixel(edge, middle), expected);
    assert!(
        if dark { edge <= 4 } else { edge >= 3 },
        "edge {:?}",
        pixel(tip.x0 - 1., middle)
    );
    let ink = (tip.y0 as usize + 3..tip.y1 as usize - 3)
        .flat_map(|y| (tip.x0 as usize + 9..tip.x1 as usize - 9).map(move |x| (x, y)))
        .map(|(x, y)| distance(pixel(x as f64, y as f64), rgb(theme.foreground)))
        .min()
        .unwrap();
    assert!(ink < 80, "text should use the foreground token: {ink}");
}
