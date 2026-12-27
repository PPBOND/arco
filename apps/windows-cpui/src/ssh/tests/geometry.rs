use super::*;

/// The panel ends this far from the edges of the window.
const EDGE: f32 = crate::surface::MARGIN + 1.;

#[test]
fn a_short_terminal_window_keeps_the_minimum_pane_inside_the_viewport() {
    use cpui::App;
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::unscaled(crate::Conversation::default());
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 350.);
    d.frame();
    assert_eq!(d.app.0.ssh.height, DEFAULT_HEIGHT);
    assert_eq!(d.app.0.ssh.shown_height, 76.);
    let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
    assert!(
        (rect.y + rect.h + INSET + FOOTER + EDGE - 350.).abs() < 0.1,
        "{rect:?}"
    );
}

#[test]
fn terminal_height_keys_match_original_steps_bounds_and_accessible_values() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::unscaled(crate::Conversation::default());
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let label = assets::text(&app.product.prefs, "ssh.resize");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    assert_eq!(d.node(Role::Splitter, &label).numeric_value(), Some(280.));
    d.click(Role::Splitter, &label);
    for (key, expected) in [
        (Key::Up, 304.),
        (Key::Down, 280.),
        (Key::Home, 160.),
        (Key::End, 446.),
    ] {
        d.key(key);
        assert_eq!(d.app.0.ssh.height, expected);
        assert_eq!(d.app.0.ssh.shown_height, expected);
        assert_eq!(
            d.node(Role::Splitter, &label).numeric_value(),
            Some(expected as f64)
        );
        let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
        assert!(
            (rect.h - (expected - HEADER - INSET * 2.)).abs() < 0.1,
            "{rect:?}"
        );
    }
    d.app.0.ssh.open = false;
    d.frame();
    d.app.0.ssh.open = true;
    d.frame();
    assert_eq!(d.app.0.ssh.height, 446.);
}

#[test]
fn terminal_drag_commits_on_release_and_double_click_resets_the_height() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::Conversation::default();
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let label = assets::text(&app.product.prefs, "ssh.resize");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    let (x, y) = crate::test_driver::center(&d.node(Role::Splitter, &label));
    d.ctx.input.pointer = Some((x, y));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.frame();
    d.ctx.input.pointer = Some((x, y - 60.));
    d.frame();
    assert_eq!(d.app.0.ssh.height, 280.);
    d.ctx.input.down = false;
    d.ctx.input.released = true;
    d.frame();
    d.frame();
    assert_eq!(d.app.0.ssh.height, 340.);
    d.click(Role::Splitter, &label);
    d.click(Role::Splitter, &label);
    d.frame();
    assert_eq!(d.app.0.ssh.height, DEFAULT_HEIGHT);
}

#[test]
fn terminal_geometry_keeps_original_header_actions_and_screen_insets() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::unscaled(crate::Conversation::default());
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
    assert!((rect.x - 265.).abs() < 0.1, "{rect:?}");
    assert!((rect.y - (480. - FOOTER - EDGE)).abs() < 0.1, "{rect:?}");
    assert!((rect.h - 232.).abs() < 0.1, "{rect:?}");
    let label = assets::t("ssh.newSessionTo").replace("{target}", "Host 1");
    let button = d.node(Role::Button, &label).bounds().unwrap();
    assert_eq!((button.width(), button.height()), (24., 24.));
    d.app.0.ssh.tabs[0].error = "bounded error ".repeat(200);
    d.frame();
    d.frame();
    // The error floats over the terminal, so the screen keeps its height.
    assert!((d.app.0.ssh.tabs[0].viewport.unwrap().h - 232.).abs() < 0.1);
}

struct TerminalPage(Terminals);
impl cpui::App for TerminalPage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.show(ui, &serde_json::json!({}));
    }
}

#[test]
fn terminal_paints_frame_background_underline_and_strikeout() {
    let mut terminals = Terminals::default();
    let mut terminal = tab(1);
    terminal.frame_background = Some(0x102030);
    terminal.lines = vec![vec![
        Span(0, 6, 0xffffff, 0x102030, 12, "      ".into()),
        Span(6, 12, 0xffffff, 0x304050, 0, "            ".into()),
    ]];
    terminals.tabs.push(terminal);
    let mut d = crate::test_driver::Driver::with_size(TerminalPage(terminals), 700., 500.);
    d.frame();
    let rect = d.app.0.tabs[0].viewport.unwrap();
    let image = d.r.snapshot();
    let pixel = |x: usize, y: usize| {
        image.pixels[(rect.y as usize + y) * image.width as usize + rect.x as usize + x] & 0xffffff
    };
    assert_eq!(pixel(250, 4), 0x102030);
    assert_eq!(pixel(10, 4), 0x102030);
    assert!((20..200).any(|x| pixel(x, 4) == 0x304050));
    for y in [9, 16] {
        assert!((y - 1..=y).any(|row| pixel(10, row) != 0x102030));
    }
}

#[test]
fn rejected_paste_suppresses_a_same_frame_enter_and_preserves_resize_errors() {
    let mut terminals = Terminals::default();
    terminals.tabs.push(tab(1));
    terminals.tabs[0].focus_on_show = true;
    let mut d = crate::test_driver::Driver::with_size(TerminalPage(terminals), 700., 500.);
    d.frame();
    d.app.0.tabs[0].resize_error = Some("resize".into());
    d.app.0.tabs[0].reject_input = Some(std::io::Error::other("queue full"));
    d.ctx.input.push_shortcut(cpui::Shortcut::new('v').ctrl());
    d.ctx.input.text = "paste".into();
    d.ctx.input.push_shortcut(cpui::Shortcut::new(Key::Enter));
    d.frame();
    assert_eq!(d.app.0.tabs[0].inputs, [("paste".into(), true)]);
    assert_eq!(d.app.0.tabs[0].error, "queue full");
    d.type_text("next");
    assert!(d.app.0.tabs[0].error.is_empty());
    assert_eq!(d.app.0.tabs[0].resize_error.as_deref(), Some("resize"));
}

#[test]
fn a_terminal_context_menu_blocks_text_wheel_and_the_escape_that_dismisses_it() {
    use cpui::accesskit::Role;
    let mut terminals = Terminals::default();
    terminals.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(TerminalPage(terminals), 700., 500.);
    let terminal = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.label() == Some(assets::t("ssh.title")))
        .expect("The localized SSH terminal canvas is accessible")
        .1;
    d.click_node(&terminal);
    d.type_text("before");
    assert_eq!(d.app.0.tabs[0].inputs, [("before".into(), false)]);
    let rect = d.app.0.tabs[0].viewport.unwrap();
    d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
    d.ctx.input.secondary = true;
    d.frame();
    d.frame();
    assert!(d.nodes().iter().any(|(_, n)| n.role() == Role::Menu));
    d.ctx.input.text = "blocked".into();
    d.ctx.input.scroll = 18.;
    d.ctx.input.shortcuts.push(cpui::Shortcut::new('v').ctrl());
    d.frame();
    d.ctx.input.keys.push(Key::Escape);
    d.ctx.input.shortcuts.push(cpui::Shortcut::new(Key::Escape));
    d.frame();
    d.frame();
    assert_eq!(d.app.0.tabs[0].inputs, [("before".into(), false)]);
    assert_eq!(d.app.0.tabs[0].wheel, 0.);
    d.click_node(&terminal);
    d.type_text("after");
    assert_eq!(
        d.app.0.tabs[0].inputs.last(),
        Some(&("after".into(), false))
    );
}

#[test]
fn text_and_interrupt_in_the_same_frame_ignore_an_old_selection_flag() {
    let mut terminals = Terminals::default();
    terminals.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(TerminalPage(terminals), 700., 500.);
    let terminal = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.label() == Some(assets::t("ssh.title")))
        .expect("The localized SSH terminal canvas is accessible")
        .1;
    d.click_node(&terminal);
    d.app.0.tabs[0].has_selection = true;
    d.ctx.input.text = "x".into();
    d.ctx.input.shortcuts.push(cpui::Shortcut::new('c').ctrl());
    d.frame();
    assert_eq!(
        d.app.0.tabs[0].inputs,
        [("x".into(), false), ("\x03".into(), false)]
    );
}

#[test]
fn selection_drag_stops_on_release_and_overlay_without_moving_other_surfaces() {
    use cpui::App;
    struct Page {
        terminals: Terminals,
        modal: bool,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.modal {
                ui.open_dialog("selection-blocker");
            }
            self.terminals.show(ui, &serde_json::json!({}));
            ui.dialog("selection-blocker").children(|ui| {
                ui.button("OK");
            });
        }
    }
    let mut terminals = Terminals::default();
    terminals.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(
        Page {
            terminals,
            modal: false,
        },
        700.,
        500.,
    );
    let rect = d.app.terminals.tabs[0].viewport.unwrap();
    d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.frame();
    assert!(d.app.terminals.tabs[0].dragging);
    d.ctx.input.pointer = Some((rect.x + 20., rect.y - 20.));
    d.frame();
    assert!(d.app.terminals.tabs[0].drag_scroll.is_some());
    d.app.modal = true;
    d.frame();
    d.frame();
    assert!(!d.app.terminals.tabs[0].dragging);
    d.ctx.input.down = false;
    d.ctx.input.released = true;
    d.frame();
    assert!(d.app.terminals.tabs[0].drag_scroll.is_none());
}

#[test]
fn selection_pointer_positions_clamp_to_cells_and_keep_half_cell_sides() {
    let rect = Rect::new(10., 20., 640., 216.);
    assert_eq!(
        selection_cell(rect, (27., 57.), 8., 18., 80, 12),
        (2, 2, false)
    );
    assert_eq!(
        selection_cell(rect, (30., 57.), 8., 18., 80, 12),
        (2, 2, true)
    );
    assert_eq!(
        selection_cell(rect, (-50., -100.), 8., 18., 80, 12),
        (0, 0, false)
    );
    assert_eq!(
        selection_cell(rect, (900., 800.), 8., 18., 80, 12),
        (11, 79, true)
    );
}
