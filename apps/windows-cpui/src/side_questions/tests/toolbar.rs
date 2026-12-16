use super::*;

fn settle(d: &mut Driver<Fixture>) {
    let mut now = d.ctx.input.time.unwrap_or_else(std::time::Instant::now);
    for _ in 0..6 {
        now += std::time::Duration::from_millis(60);
        d.ctx.input.time = Some(now);
        d.frame();
    }
}

#[test]
fn only_a_wheel_over_the_history_cancels_its_pending_search() {
    let (mut fixture, _wire) = fixture("en", false);
    fixture.0.open_side_chat();
    let mut d = Driver::with_size(fixture, 1320., 860.);
    settle(&mut d);
    let labels = words(&d.app.0.product.prefs);
    let split = d.node(Role::Splitter, labels.resize).bounds().unwrap();
    let editor = d.node(Role::MultilineTextInput, assets::t("native.messageLabel"));
    let input = crate::test_driver::center(&editor);
    d.app.0.search_jump = Some(("waiting".into(), "match".into()));
    for pointer in [
        None,
        Some((40., 150.)),
        Some((split.x1 as f32 + 25., 150.)),
        Some(input),
    ] {
        d.ctx.input.pointer = pointer;
        d.ctx.input.scroll = -180.;
        d.frame();
        assert!(
            d.app.0.search_jump.is_some(),
            "unrelated wheel at {pointer:?}"
        );
    }
    d.ctx.input.pointer = Some((input.0, 150.));
    d.ctx.input.scroll = -60.;
    d.frame();
    assert!(d.app.0.search_jump.is_none());
}

#[test]
fn main_stream_does_not_add_side_rows_or_request_context() {
    use arco_proto::{Item, ItemKind, ThreadEvent};

    let (mut fixture, mut wire) = fixture("en", false);
    fixture.0.open_side_chat();
    let mut d = Driver::with_size(fixture, 1320., 860.);
    settle(&mut d);
    let labels = words(&d.app.0.product.prefs);
    let divider = d.node(Role::Splitter, labels.resize).bounds().unwrap();
    d.app.0.set_item(Item {
        id: "stream".into(),
        ordinal: 4,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            streaming: true,
            text: "Main".into(),
        },
    });
    for delta in [" stream", " continues"] {
        let app = &mut d.app.0;
        app.event(
            app.seq + 1,
            ThreadEvent::TextDelta {
                item_id: "stream".into(),
                delta: delta.into(),
            },
        );
        settle(&mut d);
        let panel = d.app.0.product.side_questions.panel.as_ref().unwrap();
        assert!(panel.rows.is_empty() && panel.entries.is_empty() && !panel.requested);
        assert!(
            !rpcs(&mut wire)
                .iter()
                .any(|(_, m, _)| *m == "threads.sideChat")
        );
    }
    let main = visible_text(&d, "Main stream continues");
    assert!(main.bounds().unwrap().x1 <= divider.x0);
}

#[test]
fn opening_a_side_pane_never_imports_the_main_transcript() {
    let (mut fixture, mut wire) = fixture("zh", false);
    fixture.0.open_side_chat();
    assert!(rpcs(&mut wire).is_empty());
    let mut d = Driver::with_size(fixture, 1280., 820.);
    for _ in 0..4 {
        d.frame();
    }
    let labels = words(&d.app.0.product.prefs);
    let divider = d.node(Role::Splitter, labels.resize).bounds().unwrap();
    for (_, node) in d.nodes() {
        if node.value() == Some("Inspect the attachment.") || node.value() == Some("Fixture review")
        {
            assert!(node.bounds().unwrap().x1 <= divider.x0);
        }
    }
    assert!(
        d.app
            .0
            .product
            .side_questions
            .panel
            .as_ref()
            .unwrap()
            .rows
            .is_empty()
    );
    in_view(&d.node(Role::Button, labels.effort), 1280., 820.);
    in_view(&d.node(Role::Button, labels.speed), 1280., 820.);
    crate::render_tests::save(&d.r, "side-empty");
    d.click(Role::Button, labels.effort);
    settle(&mut d);
    crate::render_tests::save(&d.r, "side-follow-only");
    assert!(
        d.nodes()
            .iter()
            .any(|(_, n)| n.value().or_else(|| n.label()) == Some(labels.auto_only))
    );
}

#[test]
fn advertised_choices_work_without_a_model_picker_and_never_edit_the_parent() {
    let (mut fixture, mut wire) = fixture("zh", false);
    install_side_options(&mut fixture);
    fixture.0.product.thread.as_mut().unwrap().model = Some("gpt-6.3-astra".into());
    fixture
        .0
        .product
        .options
        .retain(|option| option.id != "model");
    let before = fixture.0.product.options.clone();
    fixture.0.open_side_chat();
    let mut d = Driver::with_size(fixture, 1320., 860.);
    let labels = words(&d.app.0.product.prefs);
    settle(&mut d);
    for (key, value) in [(labels.effort, "High"), (labels.speed, "Fast")] {
        d.click(Role::Button, key);
        settle(&mut d);
        d.click(Role::ListBoxOption, value);
        settle(&mut d);
    }
    assert!(d.app.0.ask_side("优化怎么样了？", None));
    let (id, params) = question(&mut wire);
    assert_eq!(
        params["inference"],
        json!({"effort":"high","serviceTier":"priority"})
    );
    assert_eq!(before, d.app.0.product.options);
    d.app.0.receive_reply(id,json!({"answer":"主要改进在**消息布局**。\n\n| 操作 | 状态 |\n|---|---|\n| 侧聊 | 完成 |\n| 主会话 | 保持原样 |\n\n长段落仍然会自动换行。"}));
    for _ in 0..5 {
        d.frame();
    }
    crate::render_tests::save(&d.r, "side-dialogue");
    let input = d
        .node(Role::MultilineTextInput, assets::t("side.placeholder"))
        .bounds()
        .unwrap();
    let effort = d.node(Role::Button, labels.effort).bounds().unwrap();
    let speed = d.node(Role::Button, labels.speed).bounds().unwrap();
    let send = d
        .node(Role::Button, assets::t("side.ask"))
        .bounds()
        .unwrap();
    assert!(input.y1 <= effort.y0 && effort.x1 <= speed.x0 && speed.x1 <= send.x0);
}
