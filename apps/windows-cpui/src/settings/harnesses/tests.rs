use super::custom::slug;
use super::*;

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
    let removes: Vec<bool> = d
        .nodes()
        .iter()
        .filter(|(_, node)| {
            node.role() == Role::Button && node.label() == Some(assets::t("custom.remove"))
        })
        .map(|(_, node)| node.is_disabled())
        .collect();
    assert_eq!(removes, [true, false]);
}
