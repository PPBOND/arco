use super::*;
use cpui::{App, accesskit::Role};
struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
#[test]
fn keyboard_navigation_keeps_a_long_host_list_visible_under_a_stationary_pointer() {
    let app = Conversation::default();
    let title = assets::text(&app.product.prefs, "ssh.title");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.click(Role::Button, &title);
    d.frame();
    // Replace the async configuration result with a deterministic long list.
    d.app.0.ssh.picker.epoch += 1;
    let hosts = (0..25)
        .map(|index| arco_ssh_terminal::Host {
            alias: format!("host-{index:02}"),
            detail: String::new(),
        })
        .collect();
    let epoch = d.app.0.ssh.picker.epoch;
    d.app.0.ssh.picker_event(Event::Hosts(epoch, hosts));
    d.frame();
    d.ctx.input.pointer = Some(crate::test_driver::center(&d.node(Role::Button, "host-00")));
    d.frame();
    d.frame();
    d.key(Key::Down);
    assert_eq!(d.app.0.ssh.picker.active, 1);
    for _ in 0..23 {
        d.key(Key::Down);
    }
    d.frame();
    assert_eq!(d.app.0.ssh.picker.active, 24);
    let row = d.node(Role::Button, "host-24").bounds().unwrap();
    assert!(
        row.y0 >= 92. && row.y1 <= 364.,
        "Selected row must be visible: {row:?}"
    );
    d.key(Key::Enter);
    assert_eq!(d.app.0.ssh.picker.form.as_deref(), Some("host-24"));
}
#[test]
fn late_host_details_keep_the_keyboard_target_and_cached_rows_until_an_edit() {
    let mut app = Conversation::default();
    app.ssh.open = true;
    app.ssh.picker.open = true;
    app.ssh.picker.focus = true;
    app.ssh.picker.book.recent = vec!["other".into(), "work-1".into()];
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    d.click_node(&d.last(Role::TextInput));
    d.type_text("work");
    assert_eq!(d.app.0.ssh.picker.query, "work");
    assert_eq!(d.app.0.ssh.host_rows.as_ref().unwrap()[0].target, "work");
    d.key(Key::Down);
    let terminals = &mut d.app.0.ssh;
    assert_eq!(terminals.picker.active, 1);
    assert_eq!(terminals.host_rows.as_ref().unwrap()[1].target, "work-1");
    terminals.picker_event(Event::Hosts(
        terminals.picker.epoch,
        vec![arco_ssh_terminal::Host {
            alias: "other".into(),
            detail: "work-server".into(),
        }],
    ));
    assert_eq!(terminals.picker.active, 2);
    let cached = terminals.host_rows.as_ref().unwrap().as_ptr();
    d.frame();
    let terminals = &d.app.0.ssh;
    assert_eq!(terminals.host_rows.as_ref().unwrap().as_ptr(), cached);
    d.key(Key::Enter);
    assert_eq!(d.app.0.ssh.picker.form.as_deref(), Some("work-1"));
}
#[test]
fn host_navigation_does_not_steal_keys_from_the_main_composer() {
    use cpui::accesskit::{Action, ActionRequest, TreeId};
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["sshRecent"] = serde_json::json!(["first", "last"]);
    let title = assets::text(&app.product.prefs, "ssh.title");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.click(Role::Button, &title);
    d.frame();
    let editor = d.id(
        Role::MultilineTextInput,
        crate::assets::t("native.messageLabel"),
    );
    assert!(d.ctx.accessibility_action(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: editor,
        data: None
    }));
    d.frame();
    let active = d.app.0.ssh.picker.active;
    let recent = d.app.0.ssh.picker.book.recent.clone();
    d.key(Key::Down);
    d.ctx.input.shift = true;
    d.key(Key::Delete);
    assert_eq!(d.app.0.ssh.picker.active, active);
    assert_eq!(d.app.0.ssh.picker.book.recent, recent);
}
#[test]
fn a_collapsed_pane_does_not_reopen_for_a_late_failed_start() {
    let mut app = Conversation::default();
    let id = app.ssh.begin_connection("late").unwrap();
    app.ssh.open = false;
    app.ssh
        .tx
        .send(Event::Connected(id, Err("late failure".into())))
        .unwrap();
    app.poll_ssh();
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    assert!(!d.app.0.ssh.open);
    assert!(!d.app.0.ssh.picker.open);
    assert!(d.app.0.ssh.pending.is_none());
    assert!(d.app.0.ssh.tabs.is_empty());
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog)
    );
}
#[test]
fn failed_or_cancelled_start_returns_to_its_source_unless_the_user_switched() {
    let mut terminals = Terminals {
        open: true,
        tabs: vec![
            Tab {
                id: 1,
                ..Default::default()
            },
            Tab {
                id: 2,
                ..Default::default()
            },
        ],
        next: 2,
        ..Default::default()
    };
    let cancelled = terminals.begin_connection("new").unwrap();
    terminals.finish_close(cancelled);
    assert_eq!(terminals.selected, 0);
    let id = terminals.begin_connection("new").unwrap();
    terminals
        .tx
        .send(Event::Connected(cancelled, Err("late".into())))
        .unwrap();
    terminals.poll();
    assert_eq!(terminals.pending, Some(id));
    assert_eq!(terminals.tabs[terminals.selected].id, id);
    terminals
        .tx
        .send(Event::Connected(id, Err("failed".into())))
        .unwrap();
    terminals.poll();
    assert_eq!(terminals.selected, 0);
    assert!(terminals.picker.open);
    let id = terminals.begin_connection("retry").unwrap();
    terminals.selected = 1;
    terminals.picker.open = false;
    terminals
        .tx
        .send(Event::Connected(id, Err("failed".into())))
        .unwrap();
    terminals.poll();
    assert_eq!(terminals.selected, 1);
    assert!(!terminals.picker.open);
}

#[test]
fn form_escape_leaves_a_higher_modal_in_charge() {
    struct Layered {
        app: Conversation,
        open_above: bool,
    }
    impl App for Layered {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.app.render(ui);
            if std::mem::take(&mut self.open_above) {
                ui.open_dialog("above-ssh");
            }
            ui.dialog("above-ssh").title("Above SSH").children(|ui| {
                ui.button("Above action");
            });
        }
    }
    let mut app = Conversation::default();
    app.product.prefs["sshRecent"] = serde_json::json!(["form-target"]);
    let title = assets::text(&app.product.prefs, "ssh.title");
    let mut d = crate::test_driver::Driver::with_size(
        Layered {
            app,
            open_above: false,
        },
        1152.,
        720.,
    );
    d.click(Role::Button, &title);
    d.frame();
    d.key(Key::Enter);
    d.frame();
    assert_eq!(d.app.app.ssh.picker.form.as_deref(), Some("form-target"));
    d.app.open_above = true;
    d.frame();
    d.frame();
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog && node.is_modal())
    );
    d.key(Key::Escape);
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog && node.is_modal())
    );
    assert_eq!(d.app.app.ssh.picker.form.as_deref(), Some("form-target"));
    assert!(d.app.app.ssh.picker.open);
}
#[test]
fn forgetting_keeps_the_row_for_retry_and_only_patches_after_success() {
    let mut terminals = Terminals::default();
    terminals.picker.epoch = 5;
    terminals.picker.native_pending = true;
    terminals
        .picker
        .book
        .remember("host", Login::Password(true));
    terminals.host_rows = Some(terminals.matching_hosts());
    terminals.picker_event(Event::Forgotten(4, "host".into(), Ok(())));
    assert!(terminals.picker.native_pending);
    assert!(terminals.begin_connection("host").is_none());
    terminals.picker_event(Event::Forgotten(5, "host".into(), Err("retry".into())));
    assert!(!terminals.picker.native_pending);
    assert_eq!(terminals.picker.error, "retry");
    assert_eq!(terminals.picker.book.recent, ["host"]);
    assert_eq!(
        terminals.picker.book.login("host"),
        Some(&Login::Password(true))
    );
    assert!(terminals.preferences.is_empty());
    terminals.picker.native_pending = true;
    terminals.picker_event(Event::Forgotten(5, "host".into(), Ok(())));
    assert!(terminals.picker.book.recent.is_empty());
    assert!(terminals.picker.book.login("host").is_none());
    assert!(terminals.host_rows.is_none());
    assert_eq!(terminals.preferences, terminals.picker.book.patch());
}
#[test]
fn hidden_poll_flushes_preference_updates_without_rendering() {
    let mut app = Conversation::default();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.ready = true;
    app.product.host.visible = false;
    app.product.prefs = serde_json::json!({"language":"zh","futureSetting":{"keep":true}});
    app.ssh.preferences.extend([
        ("sshRecent", serde_json::json!(["saved"])),
        (
            "sshLogins",
            serde_json::json!({"saved":{"auth":"private_key"}}),
        ),
    ]);
    app.poll_ssh();
    assert_eq!(app.product.prefs["sshRecent"], serde_json::json!(["saved"]));
    let mut saved = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let crate::backend::Command::Rpc(id, method, params) = command
            && method == "prefs.set"
        {
            saved.push(params);
            app.receive_reply(id, serde_json::json!({}));
        }
    }
    assert_eq!(saved.len(), 1);
    assert_eq!(saved.last().unwrap()["prefs"]["language"], "zh");
    assert_eq!(
        saved.last().unwrap()["prefs"]["futureSetting"]["keep"],
        true
    );
    assert_eq!(
        saved.last().unwrap()["prefs"]["sshRecent"],
        serde_json::json!(["saved"])
    );
    assert!(
        saved
            .iter()
            .any(|params| params["prefs"]["sshLogins"]["saved"]["auth"] == "private_key")
    );
}
#[test]
fn host_picker_keeps_main_offset_query_navigation_form_back_and_outside_dismissal() {
    let mut app = crate::render_tests::unscaled(Conversation::default());
    app.product.prefs["sshRecent"] = serde_json::json!(["first", "last"]);
    let title = assets::text(&app.product.prefs, "ssh.title");
    let back = assets::text(&app.product.prefs, "ssh.backToHosts");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.frame();
    d.click(Role::Button, &title);
    d.frame();
    assert!(d.app.0.ssh.picker.open);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Dialog && !node.is_modal())
    );
    // Window-local top 48, centered within the main area to the right of 256.
    let input = d
        .nodes()
        .into_iter()
        .find(|(_, node)| node.role() == Role::TextInput)
        .unwrap()
        .1;
    let bounds = input.bounds().unwrap();
    assert!(
        bounds.x0 >= 416. && bounds.y0 >= 48. && bounds.y1 <= 94.,
        "{bounds:?}"
    );
    d.key(Key::Down);
    d.key(Key::Enter);
    assert_eq!(d.app.0.ssh.picker.form.as_deref(), Some("last"));
    d.frame();
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some(back.as_str()))
    );
    d.key(Key::Escape);
    d.frame();
    assert!(d.app.0.ssh.picker.open);
    assert!(d.app.0.ssh.picker.form.is_none());
    d.ctx.input.pointer = Some((300., 200.));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.frame();
    assert!(!d.app.0.ssh.picker.open);
    assert!(d.app.0.ssh.tabs.is_empty());
}
#[test]
fn picker_results_are_epoch_owned_and_a_failed_start_does_not_save_a_login() {
    let mut terminals = Terminals::default();
    terminals.picker.epoch = 4;
    terminals.picker.native_pending = true;
    terminals.picker_event(Event::Identity(3, Some("stale key".into())));
    terminals.picker_event(Event::Hosts(
        3,
        vec![arco_ssh_terminal::Host {
            alias: "stale".into(),
            detail: String::new(),
        }],
    ));
    assert!(terminals.identity.is_empty());
    assert!(terminals.picker.hosts.is_empty());
    assert!(terminals.picker.native_pending);
    terminals.picker_event(Event::Identity(4, Some("current key".into())));
    assert_eq!(terminals.identity, "current key");
    assert!(!terminals.picker.native_pending);
    let id = terminals.begin_connection("missing").unwrap();
    terminals.open = true;
    terminals
        .tx
        .send(Event::Connected(id, Err("identity missing".into())))
        .unwrap();
    terminals.poll();
    assert!(terminals.tabs.is_empty());
    assert_eq!(terminals.pending, None);
    assert!(terminals.preferences.is_empty());
    assert_eq!(terminals.picker.form.as_deref(), Some("missing"));
    assert_eq!(terminals.picker.error, "identity missing");
    assert!(terminals.picker.open);
}
#[test]
fn terminal_default_follows_palette_and_custom_background_is_strict_hex() {
    for dark in [false, true] {
        let prefs = serde_json::json!({"themeId":"default"});
        assets::set_current(&prefs, dark);
        let expected = assets::color(&assets::current_palette()["background"]);
        let actual = Color::hex(terminal_background(&prefs));
        assert!((expected.r - actual.r).abs() < 0.004);
        assert!((expected.g - actual.g).abs() < 0.004);
        assert!((expected.b - actual.b).abs() < 0.004);
        assert_eq!(
            terminal_background(&serde_json::json!({"sshBackground":"#123AbC"})),
            0x123abc
        );
        assert_eq!(
            terminal_background(&serde_json::json!({"sshBackground":"#1234"})),
            terminal_background(&prefs)
        );
    }
}
