use super::*;
use cpui::{App, accesskit::Role};
struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
fn fixture() -> Conversation {
    let mut app = crate::render_tests::unscaled(Conversation::default());
    app.ssh.open = true;
    app.ssh.tabs = vec![
        Tab {
            id: 1,
            title: "same".into(),
            ordinal: 1,
            error: "first error".into(),
            ..Default::default()
        },
        Tab {
            id: 2,
            title: "same".into(),
            ordinal: 2,
            ..Default::default()
        },
    ];
    app
}
#[test]
fn quit_counts_connecting_tabs_but_not_exited_or_empty_tabs() {
    let mut app = fixture();
    assert!(!app.ssh.has_sessions());
    app.ssh.pending = Some(2);
    assert_eq!(app.ssh.live_titles().collect::<Vec<_>>(), ["same"]);
    app.ssh.tabs[1].exited = Some(0);
    assert!(!app.ssh.has_sessions());
}

#[test]
fn disconnect_dialog_cancel_and_confirm_follow_the_requested_session() {
    struct Prompt(Conversation, bool);
    impl App for Prompt {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if std::mem::take(&mut self.1) {
                ui.open_dialog("ssh-disconnect");
            }
            self.0.ssh.close_dialog(ui);
        }
    }
    let mut app = fixture();
    app.ssh.confirm_close = Some(2);
    let mut d = crate::test_driver::Driver::with_size(Prompt(app, true), 900., 600.);
    d.frame();
    d.click(Role::Button, assets::t("common.cancel"));
    d.frame();
    assert_eq!(d.app.0.ssh.tabs.len(), 2);
    assert!(d.app.0.ssh.confirm_close.is_none());
    d.app.0.ssh.confirm_close = Some(2);
    d.app.1 = true;
    d.frame();
    d.app.0.ssh.tabs.swap(0, 1);
    d.click(Role::Button, assets::t("ssh.disconnect"));
    d.frame();
    assert_eq!(d.app.0.ssh.tabs.len(), 1);
    assert_eq!(d.app.0.ssh.tabs[0].id, 1);
    assert!(d.app.0.ssh.confirm_close.is_none());
}
#[test]
fn switching_sessions_with_enter_does_not_send_it_to_the_new_terminal() {
    use cpui::accesskit::{Action, ActionRequest, TreeId};
    let mut app = fixture();
    app.product.prefs["sshSessionList"] = serde_json::json!(false);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.click(Role::Button, assets::t("ssh.switchHost"));
    d.frame();
    let row = d.id(Role::Button, "same (2)");
    assert!(d.ctx.accessibility_action(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: row,
        data: None,
    }));
    d.frame();
    d.ctx.input.push_shortcut(cpui::Shortcut::new(Key::Enter));
    d.frame();
    assert_eq!(d.app.0.ssh.selected, 1);
    assert!(d.app.0.ssh.tabs[1].inputs.is_empty());
    d.ctx.input.push_shortcut(cpui::Shortcut::new(Key::Enter));
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[1].inputs, [("\r".into(), false)]);
    d.ctx
        .input
        .push_shortcut(cpui::Shortcut::new(Key::Tab).ctrl());
    d.ctx.input.push_shortcut(cpui::Shortcut::new(Key::Enter));
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[1].inputs.len(), 1);
}
#[test]
fn session_ordinals_remain_stable_and_reuse_only_a_closed_slot() {
    let mut app = fixture();
    assert_eq!(app.ssh.free_ordinal("same"), 3);
    assert_eq!(app.ssh.free_ordinal("other"), 1);
    app.ssh.close_tab(0);
    assert_eq!(app.ssh.tabs[0].label(), "same (2)");
    assert_eq!(app.ssh.free_ordinal("same"), 1);
}
#[test]
fn long_host_header_retains_ordinal_and_last_close_restores_footer_focus() {
    for width in [640., 1152.] {
        let mut app = fixture();
        app.product.prefs["sshSessionList"] = serde_json::json!(false);
        for tab in &mut app.ssh.tabs {
            tab.title = "long-host-name".repeat(16);
        }
        app.ssh.selected = 1;
        let mut d = crate::test_driver::Driver::with_size(Page(app), width, 720.);
        d.frame();
        let trigger = d
            .node(Role::Button, assets::t("ssh.switchHost"))
            .bounds()
            .unwrap();
        let (before_width, before_pixels) = {
            let before = d.r.snapshot();
            (before.width, before.pixels.to_vec())
        };
        d.app.0.ssh.tabs[1].ordinal = 3;
        d.frame();
        let after = d.r.snapshot();
        let mut changed = 0;
        // The fixed suffix lies before the count and arrow. With the old
        // whole-label truncation, changing 2 to 3 changed no visible pixels.
        for y in trigger.y0 as usize..trigger.y1 as usize {
            for x in trigger.x1 as usize - 80..trigger.x1 as usize - 24 {
                let at = y * before_width as usize + x;
                changed += usize::from(before_pixels[at] != after.pixels[at]);
            }
        }
        assert!(
            changed > 3,
            "The long-host session ordinal must remain visible: {trigger:?}"
        );
    }
    let mut app = fixture();
    app.ssh.tabs.truncate(1);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    d.click(Role::Button, assets::t("ssh.close"));
    d.frame();
    assert!(d.app.0.ssh.tabs.is_empty());
    assert!(!d.app.0.ssh.open);
    assert_eq!(
        d.ctx.accessibility().focus,
        d.id(Role::Button, assets::t("ssh.title"))
    );
}
/// The panel's edges and the room beside it.
const FRAME: f32 = crate::surface::MARGIN + 2.;

#[test]
fn session_list_and_menu_preserve_independent_errors_and_original_width_breakpoint() {
    let mut d = crate::test_driver::Driver::with_size(Page(fixture()), 1152., 720.);
    d.frame();
    let viewport = d.app.0.ssh.tabs[0].viewport.unwrap();
    assert!((viewport.w + FRAME - 704.).abs() < 0.1, "{viewport:?}");
    let switch = assets::t("ssh.switchHost");
    d.click(Role::Button, switch);
    d.frame();
    // Last matching button is in the session menu above the side list.
    let row = d
        .nodes()
        .into_iter()
        .rfind(|(_, node)| node.role() == Role::Button && node.label() == Some("same (2)"))
        .unwrap()
        .1;
    d.click_node(&row);
    d.frame();
    assert_eq!(d.app.0.ssh.tabs[d.app.0.ssh.selected].id, 2);
    assert_eq!(d.app.0.ssh.tabs[0].error, "first error");
    assert!(d.app.0.ssh.tabs[1].error.is_empty());
    let hide = assets::t("ssh.hideSessions");
    d.click(Role::Button, hide);
    d.frame();
    assert_eq!(d.app.0.product.prefs["sshSessionList"], false);
    let viewport = d.app.0.ssh.tabs[1].viewport.unwrap();
    assert!((viewport.w + FRAME - 880.).abs() < 0.1, "{viewport:?}");
    let mut narrow = crate::test_driver::Driver::with_size(Page(fixture()), 640., 600.);
    narrow.frame();
    let viewport = narrow.app.0.ssh.tabs[0].viewport.unwrap();
    assert!((viewport.w + FRAME - 424.).abs() < 0.1, "{viewport:?}");
    assert!(
        !narrow
            .nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::Button && node.label() == Some(hide))
    );
}
