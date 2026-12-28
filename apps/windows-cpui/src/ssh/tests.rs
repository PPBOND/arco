#[test]
fn open_terminal_footer_uses_the_original_accent_fill_in_every_palette_and_mode() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    for palette in assets::product()["themes"].as_array().unwrap() {
        for mode in ["light", "dark"] {
            let mut app = crate::Conversation::default();
            app.product.prefs =
                serde_json::json!({"themeId":palette["id"],"theme":mode,"language":"zh"});
            app.ssh.open = true;
            app.ssh.tabs.push(tab(1));
            let app = crate::render_tests::unscaled(app);
            let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
            d.frame();
            let button = d.node(Role::Button, "SSH 终端");
            assert_eq!(button.is_expanded(), Some(true));
            let bounds = button.bounds().unwrap();
            let sample = d.r.snapshot();
            let pixel = sample.pixels
                [(bounds.y0 as usize + 14) * sample.width as usize + bounds.x0 as usize + 4]
                & 0xffffff;
            let accent = &palette[mode]["accent"];
            let expected = (accent[0].as_u64().unwrap() as u32) << 16
                | (accent[1].as_u64().unwrap() as u32) << 8
                | accent[2].as_u64().unwrap() as u32;
            assert_eq!(pixel, expected, "{} {mode}", palette["id"]);
            d.ctx.input.pointer = Some((
                (bounds.x0 + bounds.x1) as f32 / 2.,
                (bounds.y0 + bounds.y1) as f32 / 2.,
            ));
            d.frame();
            let hovered = d.r.snapshot();
            let pixel = hovered.pixels
                [(bounds.y0 as usize + 14) * hovered.width as usize + bounds.x0 as usize + 4]
                & 0xffffff;
            assert_eq!(pixel, expected, "{} {mode} hovered", palette["id"]);
        }
    }
}
#[test]
fn terminal_footer_keeps_the_original_right_hand_entry_and_first_connection_flow() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let app = crate::render_tests::unscaled(crate::Conversation::default());
    let label = assets::text(&app.product.prefs, "ssh.title");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    let bounds = d.node(Role::Button, &label).bounds().unwrap();
    assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(false));
    assert_eq!(
        (bounds.x0, bounds.y0, bounds.width(), bounds.height()),
        (1107., 711. - (f64::from(FOOTER) + 28.) / 2., 28., 28.)
    );
    d.click(Role::Button, &label);
    d.frame();
    assert!(d.app.0.ssh.open);
    assert!(d.app.0.ssh.picker.open);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.role() == Role::Dialog && !n.is_modal())
    );
    d.key(Key::Escape);
    d.frame();
    assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(true));
    d.click(Role::Button, &label);
    d.frame();
    assert!(!d.app.0.ssh.open);
    assert_eq!(d.node(Role::Button, &label).is_expanded(), Some(false));
}
#[test]
fn a_long_draft_stays_visible_and_its_real_send_button_sends_every_line() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.ssh.open = true;
    app.ssh.height = 364.;
    app.ssh.tabs.push(tab(1));
    let draft = (1..=10)
        .map(|i| format!("line {i} 中文"))
        .collect::<Vec<_>>()
        .join("\n");
    app.drafts.insert(app.selected.clone(), draft.clone());
    let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
    for _ in 0..4 {
        d.frame();
    }
    let input = d
        .node(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel"),
        )
        .bounds()
        .unwrap();
    let send = d
        .node(Role::Button, crate::assets::t("composer.send"))
        .bounds()
        .unwrap();
    assert!(
        input.y0 >= 48. && input.y1 <= CHAT_ROOM as f64,
        "input={input:?}"
    );
    assert!(
        input.height() > 30.,
        "The compact composer keeps its two-line default: {input:?}"
    );
    assert!(
        send.y0 >= input.y0 && send.y1 <= CHAT_ROOM as f64,
        "send={send:?}"
    );
    d.click(Role::Button, crate::assets::t("composer.send"));
    let mut sent = None;
    while let Ok(command) = commands.try_recv() {
        if let crate::backend::Command::Rpc(_, "threads.send", params) = command {
            sent = Some(params);
        }
    }
    let params = sent.expect("The visible send button reaches the real RPC boundary");
    assert_eq!(params["content"][0]["text"], draft);
}
#[test]
fn search_keeps_its_own_toggle_shortcut_while_other_overlays_block_application_keys() {
    use cpui::{App, accesskit::Role};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut d =
        crate::test_driver::Driver::with_size(Page(crate::Conversation::default()), 900., 600.);
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::Dialog)
            .count(),
        1
    );
    d.ctx.input.shortcuts.push(cpui::Shortcut::command('k'));
    d.frame();
    d.frame();
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
}
#[test]
fn a_loaded_conversation_keeps_its_composer_beside_ssh_and_a_narrow_workspace() {
    use cpui::accesskit::Role;
    let mut app = crate::render_tests::unscaled(crate::render_tests::conversation_fixture());
    app.product.prefs["chatFontSize"] = serde_json::json!(15.5);
    app.ssh.open = true;
    app.ssh.height = 364.;
    app.ssh.tabs.push(tab(1));
    app.drafts
        .insert(app.selected.clone(), "keep draft 中文".into());
    let mut d = crate::test_driver::Driver::with_size(WorkspacePage(app), 900., 600.);
    d.frame();
    let editor = d.id(
        Role::MultilineTextInput,
        crate::assets::t("native.messageLabel"),
    );
    assert_editor_visible(&mut d);
    exercise_workspace_sheet(&mut d);
    assert_eq!(
        d.id(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel")
        ),
        editor
    );
    assert_eq!(d.app.0.drafts[&d.app.0.selected], "keep draft 中文");
    let send = d
        .node(Role::Button, crate::assets::t("composer.send"))
        .bounds()
        .unwrap();
    assert!(send.y1 <= CHAT_ROOM as f64, "send={send:?}");
    d.app.0.ssh.height = 160.;
    d.app.0.workspace.open = true;
    for _ in 0..3 {
        d.frame();
    }
    assert!(!d.app.0.workspace.sheet_opened);
    assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::Dialog));
    let send = d
        .node(Role::Button, crate::assets::t("composer.send"))
        .bounds()
        .unwrap();
    assert!(
        send.y1 <= (600. - FOOTER - 160.) as f64 * 0.58,
        "send={send:?}"
    );
}

struct WorkspacePage(crate::Conversation);
impl cpui::App for WorkspacePage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

fn assert_editor_visible(d: &mut crate::test_driver::Driver<WorkspacePage>) {
    use cpui::accesskit::Role;
    let input = d
        .node(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel"),
        )
        .bounds()
        .unwrap();
    let send = d
        .node(Role::Button, crate::assets::t("composer.send"))
        .bounds()
        .unwrap();
    assert!(
        input.y0 >= 48. && input.y1 <= CHAT_ROOM as f64,
        "input={input:?}"
    );
    assert!(
        send.y0 >= input.y0 && send.y1 <= CHAT_ROOM as f64,
        "send={send:?}"
    );
}

fn exercise_workspace_sheet(d: &mut crate::test_driver::Driver<WorkspacePage>) {
    use cpui::accesskit::Role;
    d.app.0.workspace.open = true;
    d.app.0.workspace.tab = "changes".into();
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.0.workspace.sheet_opened);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.role() == Role::Dialog && n.is_modal())
    );
    let collapsed = d.app.0.product.prefs["sidebarCollapsed"].clone();
    for key in ['b', 'k'] {
        d.ctx.input.shortcuts.push(cpui::Shortcut::command(key));
        d.frame();
        d.frame();
        assert!(d.app.0.workspace.sheet_opened);
        assert_eq!(d.app.0.product.prefs["sidebarCollapsed"], collapsed);
        assert_eq!(
            d.nodes()
                .iter()
                .filter(|(_, n)| n.role() == Role::Dialog)
                .count(),
            1
        );
    }
    d.key(Key::Escape);
    for _ in 0..3 {
        d.frame();
    }
    assert!(!d.app.0.workspace.open);
}
#[test]
fn cancelled_terminal_resizing_preserves_the_previous_height() {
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
    d.ctx.input.cancel = true;
    d.ctx.input.down = false;
    d.frame();
    assert_eq!(d.app.0.ssh.height, 280.);
    assert_eq!(d.app.0.ssh.shown_height, 280.);
}

#[test]
fn copy_shortcuts_preserve_interrupt_without_a_selection() {
    let interrupt = cpui::Shortcut::new('c').ctrl();
    assert!(!copies_selection(interrupt, false));
    assert_eq!(shortcut_bytes(interrupt, false).as_deref(), Some("\x03"));
    assert!(copies_selection(interrupt, true));
    assert!(copies_selection(interrupt.shift(), false));
    assert!(!copies_selection(interrupt.alt(), true));
}
#[test]
fn paste_shortcuts_never_add_a_control_character_to_the_clipboard_text() {
    for shortcut in [
        cpui::Shortcut::new('v').ctrl(),
        cpui::Shortcut::new('v').ctrl().shift(),
        cpui::Shortcut::new(Key::Insert).shift(),
        cpui::Shortcut::new('v').ctrl().alt(),
        cpui::Shortcut::new(Key::Insert).shift().alt(),
    ] {
        assert_eq!(shortcut_bytes(shortcut, false), None);
    }
    assert_eq!(
        shortcut_bytes(cpui::Shortcut::new('c').ctrl(), false).as_deref(),
        Some("\x03")
    );
    assert_eq!(
        shortcut_bytes(cpui::Shortcut::new('v').alt(), false).as_deref(),
        Some("\x1bv")
    );
    assert_eq!(
        shortcut_bytes(cpui::Shortcut::new(Key::Insert).ctrl().shift(), false).as_deref(),
        Some("\x1b[2~")
    );
}
fn tab(id: u64) -> Tab {
    Tab {
        id,
        title: format!("Host {id}"),
        ..Default::default()
    }
}
#[test]
fn closing_tabs_keeps_the_selected_session_identity() {
    for (selected, closed, expected) in [(1, 0, 2), (1, 2, 2), (1, 1, 3), (2, 2, 2), (0, 2, 1)] {
        let mut terminals = Terminals {
            tabs: vec![tab(1), tab(2), tab(3)],
            selected,
            ..Default::default()
        };
        terminals.close_tab(closed);
        assert_eq!(terminals.tabs[terminals.selected].id, expected);
    }
}
#[test]
fn hidden_terminals_drain_late_connection_results_without_restoring_closed_tabs() {
    let mut terminals = Terminals {
        tabs: vec![tab(1), tab(2)],
        ..Default::default()
    };
    terminals.close_tab(0);
    terminals.open = false;
    terminals
        .tx
        .send(Event::Connected(1, Err("closed connection".into())))
        .unwrap();
    terminals
        .tx
        .send(Event::Connected(2, Err("active connection failed".into())))
        .unwrap();
    terminals.poll();
    assert!(terminals.rx.try_recv().is_err());
    assert_eq!(terminals.tabs.len(), 1);
    assert_eq!(terminals.tabs[0].exited, Some(1));
    assert_eq!(terminals.picker.error, "active connection failed");
}
#[test]
fn precise_wheels_accumulate_and_fullscreen_wheels_use_the_original_arrow_protocol() {
    let mut fraction = 0.;
    assert_eq!(wheel_lines(&mut fraction, 4., 18.), 0);
    assert_eq!(wheel_lines(&mut fraction, 4., 18.), 0);
    assert_eq!(wheel_lines(&mut fraction, 10., 18.), 1);
    assert_eq!(fraction, 0.);
    assert_eq!(wheel_keys(-2, true).as_deref(), Some("\x1bOA\x1bOA"));
    assert_eq!(wheel_keys(2, false).as_deref(), Some("\x1b[B\x1b[B"));
    assert_eq!(wheel_keys(5000, false).unwrap().len(), 12 * 3);
}
#[test]
fn terminal_wheel_input_is_scoped_to_its_canvas() {
    use cpui::{App, Ui};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::Conversation::default();
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    let rect = d.app.0.ssh.tabs[0].viewport.unwrap();
    d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
    d.ctx.input.scroll = 9.;
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
    d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
    d.ctx.input.command = true;
    d.ctx.input.scroll = 9.;
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
    d.ctx.input.pointer = Some((rect.x + 20., 20.));
    d.ctx.input.scroll = 9.;
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[0].wheel, 0.5);
}
#[test]
fn a_modal_dialog_blocks_terminal_scrollback() {
    use cpui::App;
    struct Page {
        app: crate::Conversation,
        modal: bool,
    }
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.modal {
                ui.open_dialog("wheel-blocker");
            }
            self.app.ssh_ui(ui);
            ui.dialog("wheel-blocker").title("Blocker").children(|ui| {
                ui.button("OK");
            });
        }
    }
    let mut app = crate::Conversation::default();
    app.ssh.open = true;
    app.ssh.tabs.push(tab(1));
    let mut d = crate::test_driver::Driver::with_size(Page { app, modal: false }, 600., 500.);
    let rect = d.app.app.ssh.tabs[0].viewport.unwrap();
    d.app.modal = true;
    d.ctx.input.pointer = Some((rect.x + 20., rect.y + 20.));
    d.ctx.input.scroll = 18.;
    d.frame();
    assert_eq!(d.app.app.ssh.tabs[0].wheel, 0.);
    assert_eq!(d.app.app.ssh.tabs[0].scroll, 0);
}
#[test]
fn application_shortcuts_leave_a_focused_terminal_alone() {
    use cpui::{App, Ui};
    struct Page(crate::Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::Conversation::default();
    app.ssh.open = true;
    app.ssh.tabs.push(super::Tab {
        id: 1,
        title: "fixture".into(),
        session: None,
        revision: None,
        lines: vec![],
        cursor: None,
        app_cursor: false,
        exited: None,
        ..Default::default()
    });
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    let terminal = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.label() == Some("SSH 终端"))
        .expect("terminal canvas")
        .1;
    d.click_node(&terminal);
    assert!(d.app.0.ssh.focused);
    let tab = cpui::Shortcut::new(Key::Tab);
    d.ctx.input.push_shortcut(tab);
    d.ctx.input.push_shortcut(tab);
    d.ctx.input.text.push_str("next");
    d.frame();
    assert!(d.app.0.ssh.focused);
    d.ctx.input.push_shortcut(tab.shift());
    d.frame();
    assert_eq!(
        d.app.0.ssh.tabs[0].inputs,
        [
            ("\t".into(), false),
            ("\t".into(), false),
            ("next".into(), false),
            ("\x1b[Z".into(), false),
        ]
    );
    assert!(d.app.0.ssh.focused);
    for key in ['k', 'b'] {
        d.ctx.input.shortcuts.push(cpui::Shortcut::command(key));
        d.frame();
        d.frame();
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
        );
        assert_ne!(d.app.0.product.prefs["sidebarCollapsed"], true);
    }
    d.ctx.input.push_shortcut(tab.ctrl());
    d.frame();
    d.frame();
    assert_eq!(
        d.ctx.accessibility().focus,
        d.id(cpui::accesskit::Role::Button, assets::t("ssh.switchHost"))
    );
}
use super::*;
#[test]
fn terminal_keys_keep_application_cursor_and_modifiers() {
    assert_eq!(
        key_bytes(Key::Up, true, false, false, false).as_deref(),
        Some("\x1bOA")
    );
    assert_eq!(
        key_bytes(Key::Left, false, true, true, false).as_deref(),
        Some("\x1b[1;6D")
    );
    assert_eq!(
        key_bytes(Key::Enter, false, false, false, false).as_deref(),
        Some("\r")
    );
}

#[path = "tests/geometry.rs"]
mod geometry;
