use super::*;
#[test]
fn voice_fields_reject_credentials_and_bound_terms() {
    assert_eq!(voice_optional("  ", true).unwrap(), Value::Null);
    assert_eq!(
        voice_optional(" https://localhost/v1/audio/transcriptions ", true).unwrap(),
        json!("https://localhost/v1/audio/transcriptions")
    );
    for url in [
        "file:///tmp/a",
        "https://name:secret@host/v1",
        "https://name@host/v1",
        "relative",
    ] {
        assert!(voice_optional(url, true).is_err());
    }
    assert_eq!(
        voice_terms(" a \n\n spoken = written ").unwrap(),
        vec!["a", "spoken = written"]
    );
    assert!(voice_terms(&vec!["term"; 501].join("\n")).is_err());
}
#[test]
fn remote_urls_cover_tailscale_proxy_and_lan() {
    assert_eq!(
        remote_url(&json!({"tailscale":{"serveUrl":"https://tail"}})),
        Some("https://tail")
    );
    assert_eq!(
        remote_url(
            &json!({"externalUrl":"https://proxy","tailscale":{"serveUrl":"https://tail"},"lanUrl":"http://lan"})
        ),
        Some("https://proxy")
    );
    assert_eq!(
        remote_url(&json!({"lanUrl":"http://lan"})),
        Some("http://lan")
    );
    assert_eq!(remote_url(&json!({})), None);
}
#[test]
fn pairing_codes_hide_once_expired_used_or_replaced() {
    let pairing = json!({"code":"1234","url":"https://tail/#pair=1234","expiresAt":2000});
    let remote = json!({"pairingExpiresAt":2000});
    assert_eq!(live_pairing(&pairing, &remote, 1000), pairing);
    assert!(live_pairing(&pairing, &remote, 2000).is_null());
    assert!(live_pairing(&pairing, &json!({}), 1000).is_null());
    assert!(live_pairing(&pairing, &json!({"pairingExpiresAt":3000}), 1000).is_null());
    assert!(live_pairing(&Value::Null, &remote, 1000).is_null());
}
#[cfg(windows)]
#[test]
fn a_failure_reported_again_shows_its_toast_again() {
    use cpui::App;
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.status_toast(ui);
        }
    }
    let mut d = crate::test_driver::Driver::new(Page(Conversation::default()));
    d.app.0.report("Bad argument".into());
    d.frame();
    assert_eq!(d.app.0.toasted_status, ("Bad argument".to_owned(), 1));
    d.app.0.status = "Bad argument".into();
    d.frame();
    assert_eq!(d.app.0.toasted_status.1, 1);
    d.app.0.report("Bad argument".into());
    d.frame();
    assert_eq!(d.app.0.toasted_status, ("Bad argument".to_owned(), 2));
}
#[cfg(windows)]
#[test]
fn keyboard_activation_switches_the_settings_page() {
    use cpui::accesskit::{Action, ActionRequest, Role, TreeId};
    use cpui::{App, Key};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.settings_page = Some("general".into());
    let about = assets::text(&app.product.prefs, "settings.about");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
    let link = d.id(Role::Link, &about);
    assert!(d.ctx.accessibility_action(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: link,
        data: None
    }));
    d.frame();
    d.key(Key::Enter);
    assert_eq!(d.app.0.product.settings_page.as_deref(), Some("about"));
    d.ctx.input.shortcuts.push(cpui::Shortcut::new(Key::Escape));
    d.key(Key::Escape);
    assert_eq!(d.app.0.product.settings_page, None);
    d.app.0.product.settings_page = Some("general".into());
    d.frame();
    let back = assets::text(&d.app.0.product.prefs, "git.back");
    d.click(Role::Button, &back);
    assert_eq!(d.app.0.product.settings_page, None);
}
#[cfg(windows)]
#[test]
fn ssh_background_controls_reset_the_saved_override_without_dropping_other_preferences() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, false);
            self.0.ssh_background_setting(ui);
        }
    }
    let mut app = Conversation::default();
    app.product.ready = true;
    app.product.prefs = json!({"language":"en","sshBackground":"#123456","sshRecent":["saved"]});
    let mut driver = crate::test_driver::Driver::with_size(Page(app), 600., 200.);
    driver.frame();
    assert!(
        !driver
            .nodes()
            .iter()
            .any(|(_, node)| node.role() == Role::TextInput)
    );
    driver.click(Role::Button, assets::t("ssh.followTheme"));
    assert_eq!(driver.app.0.product.prefs["sshBackground"], Value::Null);
    assert_eq!(driver.app.0.product.prefs["sshRecent"], json!(["saved"]));
    driver.frame();
    assert!(
        driver
            .node(Role::Button, assets::t("ssh.followTheme"))
            .is_disabled()
    );
}
