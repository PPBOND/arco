use super::*;
use crate::backend::Command;
use arco_proto::{Item, ItemKind, ThreadSummary};

fn summary(id: &str, parent: Option<&str>) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"nativeId":id,"agentId":"codex","title":id,"cwd":format!("C:/{id}"),"createdAt":1,"updatedAt":2,"source":"cli","status":"idle","live":false,"resumable":true,"childCount":1,"archived":false,"parent":parent.map(|id|json!({"threadId":id,"callId":null,"confidence":"heuristic"}))})).unwrap()
}
fn app() -> Conversation {
    let mut app = Conversation::default();
    app.product.connected = true;
    app.product.ready = true;
    app.product.prefs =
        json!({"language":"en","theme":"light","themeId":"default","chatFontSize":14.});
    app.product.settings = serde_json::to_value(arco_proto::rpc::Settings::default()).unwrap();
    app.selected = "parent".into();
    app.generation = 7;
    let thread = summary("parent", None);
    app.product.thread = Some(thread.clone());
    app.upsert(vec![thread]);
    app.drafts.insert("parent".into(), "keep draft 中文".into());
    app
}
fn opened(id: &str, seq: u64, items: Value, more: bool) -> Value {
    json!({"thread":summary(id,Some("parent")),"seq":seq,"items":items,"hasMore":more,"options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()})
}
fn answer(id: &str, ordinal: u64, text: &str) -> Item {
    Item {
        id: id.into(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming: true,
        },
    }
}
fn tool(status: ToolStatus) -> ToolCall {
    serde_json::from_value(json!({"callId":"launch","kind":"agent","title":"spawn","status":status,"content":[],"locations":[],"childThreadIds":["child"]})).unwrap()
}

#[test]
fn outcome_precedence_never_infers_completion_from_idle() {
    assert_eq!(outcome(Some(ThreadStatus::Idle), None, false), None);
    assert_eq!(
        outcome(
            Some(ThreadStatus::Running),
            Some(&tool(ToolStatus::Failed)),
            true
        ),
        Some(Outcome::Failed)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Error),
            Some(&tool(ToolStatus::Cancelled)),
            true
        ),
        Some(Outcome::ChildError)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Running),
            Some(&tool(ToolStatus::Cancelled)),
            true
        ),
        Some(Outcome::Cancelled)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::AwaitingInput),
            Some(&tool(ToolStatus::Completed)),
            false
        ),
        Some(Outcome::Running)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Idle),
            Some(&tool(ToolStatus::Completed)),
            true
        ),
        Some(Outcome::Running)
    );
    assert_eq!(
        outcome(
            Some(ThreadStatus::Idle),
            Some(&tool(ToolStatus::Completed)),
            false
        ),
        Some(Outcome::Completed)
    );
}
#[test]
fn stale_peeks_and_gapped_streams_preserve_the_primary_conversation() {
    let mut app = app();
    app.bookmarks.insert("parent".into(), (9, 0, -4.));
    app.open_child("old".into(), None);
    let old = app.product.next;
    app.open_child("child".into(), Some("parent".into()));
    let current = app.product.next;
    app.receive_reply(
        old,
        opened("old", 1, json!([answer("old", 1, "wrong")]), false),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.id, "child");
    assert!(app.child.timeline.rows.is_empty());
    app.receive_reply(
        current,
        opened("child", 10, json!([answer("a", 1, "first")]), true),
    );
    app.finish_history_for_test();
    app.child_event(
        11,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " second".into(),
        },
    );
    assert_eq!(app.child.seq, 11);
    app.child.bookmark = Some((1, 0, -3.));
    app.child.disclosures.insert(
        "launch".into(),
        work_log::Disclosure {
            expanded: true,
            raw: true,
        },
    );
    let epoch = app.child.epoch;
    app.child_event(
        13,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " gap".into(),
        },
    );
    assert!(app.child.epoch > epoch && app.child.opening);
    assert_eq!(app.child.restore, Some((1, 0, -3.)));
    assert!(app.child.disclosures["launch"].expanded);
    assert_eq!(app.selected, "parent");
    assert_eq!(app.generation, 7);
    assert_eq!(app.drafts["parent"], "keep draft 中文");
    assert_eq!(app.bookmarks["parent"], (9, 0, -4.));
    let pending = app.product.next;
    app.close_child();
    app.receive_reply(pending, opened("child", 20, json!([]), false));
    app.finish_history_for_test();
    assert!(!app.child.visible());
    assert!(app.child.timeline.rows.is_empty());
}
#[test]
fn snapshot_replay_deduplicates_events_and_bounds_the_opening_queue() {
    let mut app = app();
    app.open_child("child".into(), None);
    let request = app.product.next;
    app.child_event(
        10,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " duplicate".into(),
        },
    );
    app.child_event(
        11,
        ThreadEvent::TextDelta {
            item_id: "a".into(),
            delta: " next".into(),
        },
    );
    app.receive_reply(
        request,
        opened("child", 10, json!([answer("a", 1, "first")]), false),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.seq, 11);
    assert!(app.child.pending.is_empty());
    assert_eq!(app.child.pending_bytes, 0);
    let text = app.child.timeline.selection_text(cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [1, 0, 0],
            byte: usize::MAX,
        },
    });
    assert_eq!(text, "first next");
    for large in [false, true] {
        app.reload_child();
        let epoch = app.child.epoch;
        let request = app.product.next;
        if large {
            app.child_event(
                1,
                ThreadEvent::TextDelta {
                    item_id: "a".into(),
                    delta: "x".repeat(4 * 1024 * 1024),
                },
            );
        } else {
            for seq in 0..513 {
                app.child_event(seq, ThreadEvent::Options { options: vec![] });
            }
        }
        assert!(app.child.resync);
        assert!(app.child.pending.is_empty());
        app.receive_reply(request, opened("child", 999, json!([]), false));
        app.finish_history_for_test();
        assert!(app.child.epoch > epoch && app.child.opening);
        assert!(!app.child.resync);
    }
}
#[test]
fn directory_resync_replaces_members_and_drops_late_pages() {
    let mut app = app();
    app.open_children("parent".into());
    let old = app.product.next;
    app.receive_reply(
        old,
        json!({"threads":[summary("old",Some("parent"))],"nextCursor":"next"}),
    );
    assert_eq!(app.child.cursor.as_deref(), Some("next"));
    app.child_directory_page();
    let late = app.product.next;
    app.reload_child();
    let current = app.product.next;
    app.receive_reply(
        current,
        json!({"threads":[summary("new",Some("parent"))],"nextCursor":null}),
    );
    app.receive_reply(
        late,
        json!({"threads":[summary("late",Some("parent"))],"nextCursor":"stale"}),
    );
    app.child.directory.refresh(
        "parent",
        app.product.catalog_clock,
        app.generation,
        app.child.directory_started,
        &app.product.catalog_changes,
        &app.catalog,
        &app.timeline,
    );
    assert_eq!(app.child.directory.children, vec!["new"]);
    assert!(app.child.cursor.is_none());
    assert!(!app.child.loading);
    assert_eq!(app.selected, "parent");
}
#[test]
fn child_relative_links_use_its_working_directory() {
    let mut app = app();
    app.open_child("child".into(), None);
    app.open_link_at("src/main.rs", "C:/child".into());
    assert_eq!(app.workspace.cwd, "C:/child");
    assert!(!app.child.visible());
    assert_eq!(
        app.product.thread.as_ref().unwrap().cwd.as_deref(),
        Some("C:/parent")
    );
    assert_eq!(app.selected, "parent");
    assert_eq!(app.drafts["parent"], "keep draft 中文");
}
#[test]
fn inspector_width_uses_the_original_independent_drawer_preference() {
    assert_eq!(drawer_width(1280., 1024., None), 480.);
    assert_eq!(drawer_width(800., 544., None), 480.);
    assert_eq!(drawer_width(1280., 1024., Some(f32::NAN)), 480.);
    assert_eq!(drawer_width(1280., 1024., Some(10000.)), 921.);
    assert_eq!(drawer_width(1280., 1024., Some(10.)), 340.);
}

#[test]
fn old_live_updates_do_not_skip_unloaded_history_in_either_view() {
    let mut app = app();
    app.open_child("child".into(), None);
    let request = app.product.next;
    app.receive_reply(
        request,
        opened("child", 10, json!([answer("recent", 801, "tail")]), true),
    );
    app.finish_history_for_test();
    app.child_event(
        11,
        ThreadEvent::ItemUpdated {
            item: answer("old", 10, "old update"),
        },
    );
    assert_eq!(app.child.history_before, Some(801));
    assert_eq!(app.child.timeline.oldest, Some(10));
    app.child_reply(
        app.child.epoch,
        Read::Earlier,
        json!({"items":[answer("middle",601,"earlier")],"hasMore":true}),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.history_before, Some(601));
    let opened: arco_proto::rpc::ThreadOpenResult = serde_json::from_value(opened(
        "parent",
        10,
        json!([answer("recent", 801, "tail")]),
        true,
    ))
    .unwrap();
    app.update_model(crate::Update::Opened(app.generation, opened));
    app.finish_history_for_test();
    app.set_item(answer("old", 10, "old update"));
    assert_eq!(app.history_before, Some(801));
    app.update_model(crate::Update::Earlier(
        app.generation,
        serde_json::from_value(json!({"items":[answer("middle",601,"earlier")],"hasMore":true}))
            .unwrap(),
    ));
    app.finish_history_for_test();
    assert_eq!(app.history_before, Some(601));
}

#[test]
fn a_failed_response_does_not_unlock_an_unrelated_history_read() {
    let mut app = app();
    app.open_child("child".into(), None);
    app.child.loading = true;
    app.child.responding.insert("request".into());
    app.child_rejected(
        app.child.epoch,
        Read::Respond {
            id: "request".into(),
        },
        "fixture",
        "Response failed".into(),
    );
    assert!(app.child.loading && app.child.opening);
    assert!(app.child.responding.is_empty());
    assert_eq!(app.child.error, "Response failed");
    app.child_reply(
        app.child.epoch,
        Read::Earlier,
        json!({"items":[],"hasMore":false}),
    );
    app.finish_history_for_test();
    assert_eq!(app.child.error, "Response failed");
    app.child_reply(
        app.child.epoch,
        Read::Respond {
            id: "request".into(),
        },
        json!({}),
    );
    app.finish_history_for_test();
    assert!(app.child.error.is_empty());
}

#[test]
fn child_relative_time_matches_the_original_rounding_boundaries() {
    let prefs = json!({"language":"en"});
    let now = 100_000_000;
    for (ms, expected) in [
        (44_499, "now"),
        (44_500, "1m"),
        (3_570_000, "1h"),
        (84_600_000, "1d"),
    ] {
        assert_eq!(relative_time(now - ms, now, &prefs), expected);
    }
    assert!(relative_time(0, now, &prefs).is_empty());
}

#[test]
fn directory_call_cache_is_invalidated_when_the_primary_timeline_is_rebuilt() {
    let mut app = app();
    let mut first = tool(ToolStatus::Failed);
    first.child_thread_ids = vec!["child".into()];
    app.timeline.set(Item {
        id: "first".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(first),
    });
    app.child
        .directory
        .refresh("parent", 1, 1, 0, &HashMap::new(), &[], &app.timeline);
    assert_eq!(app.child.directory.calls["child"].1, "first");
    let mut timeline = Timeline::default();
    timeline.set(Item {
        id: "second".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(tool(ToolStatus::Completed)),
    });
    assert_eq!(app.timeline.tool_revision, timeline.tool_revision);
    app.child
        .directory
        .refresh("parent", 1, 2, 0, &HashMap::new(), &[], &timeline);
    assert_eq!(app.child.directory.calls["child"].1, "second");
}

#[cfg(windows)]
mod ui_tests {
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
}
