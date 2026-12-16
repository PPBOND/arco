use super::*;
use cpui::{
    App, Key,
    accesskit::{Action, ActionRequest, Role, Toggled, TreeId},
};
struct Fixture(Conversation);
impl App for Fixture {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}
#[test]
fn permission_in_a_peek_replies_to_its_owner_and_resolves_in_place() {
    let mut app = app();
    let (backend, mut commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.open_child("child".into(), None);
    let request = app.product.next;
    let mut permission:Item=serde_json::from_value(json!({"id":"permission","ordinal":2,"type":"request","requestId":"request","title":"Child permission","body":{"type":"permission","options":[{"id":"allow","label":"Allow child","kind":"allow_once"}]},"resolution":null})).unwrap();
    app.receive_reply(
        request,
        opened(
            "child",
            10,
            json!([answer("a", 1, "Before approval"), permission]),
            false,
        ),
    );
    app.finish_history_for_test();
    let mut d = crate::test_driver::Driver::with_size(Fixture(app), 1280., 800.);
    for _ in 0..4 {
        d.frame();
    }
    d.click(Role::Button, "Allow child");
    let mut sent = None;
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(_, "threads.respond", params) = command {
            sent = Some(params);
        }
    }
    let sent = sent.expect("A real response RPC");
    assert_eq!(sent["threadId"], "child");
    assert_eq!(sent["requestId"], "request");
    assert_eq!(
        sent["resolution"],
        json!({"type":"selected","optionId":"allow"})
    );
    assert_eq!(d.app.0.selected, "parent");
    assert_eq!(d.app.0.drafts["parent"], "keep draft 中文");
    let ItemKind::Request(request) = &mut permission.kind else {
        unreachable!()
    };
    request.resolution = Some(arco_proto::RequestResolution::Selected {
        option_id: "allow".into(),
    });
    d.app
        .0
        .child_event(11, ThreadEvent::ItemUpdated { item: permission });
    d.frame();
    d.frame();
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some("Allow child"))
    );
}
#[test]
fn narrow_inspector_is_modal_and_escape_preserves_the_primary_editor_identity() {
    let app = app();
    let mut d = crate::test_driver::Driver::with_size(Fixture(app), 720., 800.);
    let editor = d.id(
        Role::MultilineTextInput,
        crate::assets::t("native.messageLabel"),
    );
    d.app.0.open_child("child".into(), None);
    let request = d.app.0.product.next;
    d.app.0.receive_reply(
        request,
        opened("child", 10, json!([answer("a", 1, "Peek body")]), false),
    );
    d.app.0.finish_history_for_test();
    for _ in 0..4 {
        d.frame();
    }
    let dialogs: Vec<_> = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Dialog)
        .collect();
    assert_eq!(dialogs.len(), 1);
    assert!(dialogs[0].1.is_modal());
    d.key(Key::Escape);
    for _ in 0..4 {
        d.frame();
    }
    assert!(!d.app.0.child.visible());
    assert_eq!(d.app.0.selected, "parent");
    assert_eq!(
        d.id(
            Role::MultilineTextInput,
            crate::assets::t("native.messageLabel")
        ),
        editor
    );
    assert_eq!(d.app.0.drafts["parent"], "keep draft 中文");
}
#[test]
fn peek_keeps_the_primary_editor_and_renders_no_second_composer() {
    let mut app = app();
    app.open_child("child".into(), None);
    let request = app.product.next;
    app.receive_reply(
        request,
        opened(
            "child",
            10,
            json!([answer("a", 1, "Child body 中文")]),
            false,
        ),
    );
    app.finish_history_for_test();
    let mut d = crate::test_driver::Driver::with_size(Fixture(app), 1280., 800.);
    for _ in 0..4 {
        d.frame();
    }
    let editors: Vec<_> = d
        .nodes()
        .into_iter()
        .filter(|(_, n)| n.role() == Role::MultilineTextInput || n.role() == Role::TextInput)
        .collect();
    assert_eq!(editors.len(), 1, "{editors:?}");
    assert_eq!(editors[0].1.value(), Some("keep draft 中文"));
    assert!(
        d.nodes()
            .iter()
            // A streamed tail ends in the caret's spacing.
            .any(|(_, n)| n
                .value()
                .is_some_and(|value| value.starts_with("Child body 中文")))
    );
    d.click(Role::Button, assets::t("common.close"));
    assert_eq!(d.app.0.selected, "parent");
    assert!(!d.app.0.child.visible());
    assert_eq!(d.app.0.drafts["parent"], "keep draft 中文");
}
#[derive(Default)]
struct ActionRow {
    pressed: bool,
    disabled: bool,
    moved: bool,
    text: String,
}
impl App for ActionRow {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let draw = |ui: &mut Ui<'_>| {
            ui.global_key("moving-view", |ui| {
                ui.column().disabled(self.disabled).children(|ui| {
                    if ui
                        .action_row("Inspect", Some(self.pressed), |ui, _| {
                            ui.text("custom content");
                        })
                        .clicked()
                    {
                        self.pressed = !self.pressed;
                    }
                    ui.text_input(&mut self.text).aria_label("Editor");
                });
            });
        };
        if self.moved {
            ui.row().children(draw);
        } else {
            ui.column().children(draw);
        }
    }
}
#[test]
fn action_rows_support_keyboard_accessibility_and_stable_moving_view_ids() {
    let mut d = crate::test_driver::Driver::new(ActionRow::default());
    let id = d.id(Role::Button, "Inspect");
    let editor = d.id(Role::TextInput, "Editor");
    assert_eq!(
        d.node(Role::Button, "Inspect").toggled(),
        Some(Toggled::False)
    );
    d.key(Key::Tab);
    d.key(Key::Space);
    assert!(d.app.pressed);
    d.key(Key::Enter);
    assert!(!d.app.pressed);
    assert!(d.ctx.accessibility_action(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: id,
        data: None
    }));
    d.frame();
    assert!(d.app.pressed);
    d.key(Key::Tab);
    d.type_text("中文abc");
    d.app.moved = true;
    d.frame();
    assert_eq!(d.id(Role::Button, "Inspect"), id);
    assert_eq!(d.id(Role::TextInput, "Editor"), editor);
    assert_eq!(d.ctx.accessibility().focus, editor);
    d.key(Key::Home);
    d.type_text("prefix ");
    assert_eq!(d.app.text, "prefix 中文abc");
    d.app.disabled = true;
    d.frame();
    d.click(Role::Button, "Inspect");
    d.key(Key::Space);
    assert!(d.app.pressed);
}
