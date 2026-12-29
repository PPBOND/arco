use super::custom::slug;
use super::*;

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn magpie_download_only_starts_on_an_explicit_click() {
    use crate::backend::{Backend, Command};
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.harnesses_page(ui);
        }
    }
    let (backend, mut commands) = Backend::recording();
    let mut app = Conversation::default();
    app.backend = Some(backend);
    app.product.connected = true;
    let item = json!({"id":"magpie","name":"Magpie","vendor":"PPBOND","custom":false,
        "agents":[],"installed":false,"outdated":false,"command":"GitHub release"});
    app.product
        .harnesses
        .answered(vec![serde_json::from_value(item).unwrap()], true);
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 640.);
    d.frame();
    let run = |command| match command {
        Command::Rpc(_, "harnesses.run", params) => Some(params),
        _ => None,
    };
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(run)
            .is_none()
    );
    d.click(
        Role::Button,
        &format!("{} Magpie", assets::t("harness.install")),
    );
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(run)
        .collect();
    assert_eq!(sent, [json!({"harness":"magpie","action":"install"})]);
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn magpie_detail_can_install_or_reset_a_missing_manual_path() {
    use crate::backend::{Backend, Command};
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.harness_page(ui, "magpie");
        }
    }
    for manual in [false, true] {
        let (backend, mut commands) = Backend::recording();
        let mut app = Conversation::default();
        app.backend = Some(backend);
        app.product.connected = true;
        if manual {
            app.product.settings =
                json!({"agents":{"magpie":{"binaryPath":"C:/absent/arco-magpie.exe"}}});
        }
        let mut item = HarnessInfo {
            id: "magpie".into(),
            name: "Magpie".into(),
            ..Default::default()
        };
        if !manual {
            item.command = Some("GitHub release".into());
        }
        app.product.harnesses.answered(vec![item], true);
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 740., 740.);
        driver.frame();
        crate::render_tests::save(
            &driver.r,
            if manual {
                "magpie-reset"
            } else {
                "magpie-install"
            },
        );
        driver.click(
            Role::Button,
            assets::t(if manual {
                "harness.detect"
            } else {
                "harness.install"
            }),
        );
        let calls: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Command::Rpc(_, method @ ("harnesses.run" | "settings.update"), params) => {
                    Some((method, params))
                }
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 1);
        if manual {
            assert_eq!(calls[0].0, "settings.update");
            assert_eq!(
                calls[0].1.pointer("/patch/agents/magpie/binaryPath"),
                Some(&Value::Null)
            );
        } else {
            assert_eq!(calls[0].0, "harnesses.run");
            assert_eq!(calls[0].1, json!({"harness":"magpie","action":"install"}));
        }
    }
}

#[test]
fn an_id_is_made_of_the_plain_letters_of_a_name() {
    assert_eq!(slug("  My Agent / 2  "), "my-agent-2");
    assert!(slug("中文").is_empty());
}
#[test]
fn custom_save_receipts_close_only_the_form_that_was_saved() {
    let mut app = Conversation::default();
    app.product
        .dialogs
        .fields
        .insert("custom:open".into(), "yes".into());
    app.product
        .dialogs
        .fields
        .insert("custom:name".into(), "unsaved".into());
    app.save_custom_agents(vec![], false);
    app.custom_agents_saved(json!({"customAcpAgents":[]}));
    assert!(app.product.dialogs.fields.contains_key("custom:open"));
    assert_eq!(app.product.dialogs.fields["custom:name"], "unsaved");
    app.save_custom_agents(vec![], true);
    app.custom_agents_failed();
    assert!(app.product.dialogs.fields.contains_key("custom:open"));
    assert!(!app.product.dialogs.fields.contains_key("custom:pending"));
    app.save_custom_agents(vec![], true);
    app.custom_agents_saved(json!({"customAcpAgents":[]}));
    assert!(!app.product.dialogs.fields.contains_key("custom:open"));
}
#[cfg(windows)]
#[test]
fn the_agent_being_edited_cannot_be_removed_under_its_form() {
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.custom_agents_ui(ui, false);
        }
    }
    let agent = |id: &str| json!({"id":id,"name":id,"command":"run","args":[],"env":{}});
    let mut app = Conversation::default();
    app.product.settings = json!({"customAcpAgents":[agent("one"), agent("two")]});
    app.begin_custom_agent(Some(&agent("one")));
    let d = crate::test_driver::Driver::with_size(Page(app), 700., 900.);
    let disabled = |label| {
        d.nodes()
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .map(|(_, node)| node.is_disabled())
            .collect::<Vec<_>>()
    };
    assert_eq!(disabled(assets::t("custom.remove")), [true, false]);
    assert_eq!(disabled(assets::t("thread.rename")), [true, true]);
}

/// The list is saved as a whole.
#[cfg(windows)]
#[test]
fn an_agent_that_another_client_added_stays_when_one_is_added_here() {
    use crate::backend::{Backend, Command, Update};
    use arco_proto::rpc::ServerEvent;
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.custom_agents_ui(ui, false);
        }
    }
    let agent = |id: &str| json!({"id":id,"name":id,"command":"run","args":[],"env":{}});
    let (backend, mut commands) = Backend::recording();
    let mut app = Conversation::default();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.settings = json!({"customAcpAgents":[agent("one")]});
    app.begin_custom_agent(None);
    for (field, text) in [("custom:name", "Mine"), ("custom:command", "mine")] {
        let fields = &mut app.product.dialogs.fields;
        fields.insert(field.into(), text.into());
    }
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 900.);
    let app = &mut d.app.0;
    app.update_model(Update::event(ServerEvent::SettingsChanged {}));
    let settings = json!({"customAcpAgents":[agent("one"), agent("phone")]});
    app.receive_reply(app.product.next, settings);
    d.frame();
    d.click(Role::Button, assets::t("common.save"));
    let sent = std::iter::from_fn(|| commands.try_recv().ok());
    let saved = sent.filter_map(|command| match command {
        Command::Rpc(_, "settings.update", params) => Some(params),
        _ => None,
    });
    let saved: Vec<_> = saved.collect();
    let list = saved[0]["patch"]["customAcpAgents"].as_array().unwrap();
    let names: Vec<_> = list.iter().map(|agent| agent["name"].as_str()).collect();
    assert_eq!(names, [Some("one"), Some("phone"), Some("Mine")]);
}
