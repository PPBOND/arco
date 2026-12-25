use super::*;

#[test]
fn delegated_start_returns_to_parent_and_keeps_its_draft() {
    let (mut d, mut rx) = existing_picker(false);
    let owner = d.app.0.selected.clone();
    d.app
        .0
        .drafts
        .insert(String::new(), "ordinary draft".into());
    d.app.0.product.composer.attachments.insert(
        String::new(),
        vec![arco_proto::ContentBlock::File {
            name: Some("ordinary.txt".into()),
            path: "ordinary.txt".into(),
        }],
    );
    let mut parent = d.app.0.product.thread.clone().unwrap();
    parent.title = "工作流重设计与调研".into();
    parent.cwd = Some(CWD.into());
    d.app.0.upsert(vec![parent.clone()]);
    settle(&mut d);
    d.click(Role::Button, t("thread.more"));
    settle(&mut d);
    d.click(Role::MenuItem, t("thread.newChild"));
    settle(&mut d);
    assert_eq!(d.app.0.product.new_parent(), Some(owner.as_str()));
    assert!(d.app.0.product.composer.focused);
    let key = d.app.0.draft_owner().to_owned();
    assert!(d.app.0.drafts.get(&key).is_none_or(String::is_empty));
    let prefs = d.app.0.product.prefs.clone();
    let product = &mut d.app.0.product;
    product
        .new_options
        .accept(&prefs, "codex", CWD, &mut product.options, false);
    d.app
        .0
        .drafts
        .insert(key.clone(), "独立评审 · 子会话弹窗".into());
    settle(&mut d);
    save(&mut d, "delegate-new");
    d.app.0.send_draft();
    let (id, _, params) = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "threads.start")
        .unwrap();
    assert_eq!(params["parentId"], owner);
    assert_eq!(params["cwd"], CWD);
    assert_eq!(
        params["content"],
        json!([{"type":"text","text":"独立评审 · 子会话弹窗"}])
    );
    let mut child = parent.clone();
    child.id = "codex:review".into();
    child.native_id = "review".into();
    child.title = "独立评审 · 子会话弹窗".into();
    child.child_count = 0;
    child.parent = Some(arco_proto::ThreadParent::delegated(owner.clone()));
    child.preview = Some("已检查弹窗，草稿与阅读位置均已保留。".into());
    d.app.0.receive_reply(id, json!({"thread":child}));
    assert_eq!(d.app.0.selected, owner);
    assert_eq!(d.app.0.drafts[&owner], "  继续上一步  ");
    assert!(d.app.0.product.new_parent().is_none());
    assert!(!d.app.0.drafts.contains_key(&key));
    assert_eq!(d.app.0.drafts[""], "ordinary draft");
    assert_eq!(
        d.app.0.product.composer.attachments.get("").unwrap().len(),
        1
    );
    d.app.0.product.prefs["sidebarCollapsed"] = json!(false);
    d.app.0.product.sidebar.children_open.insert(owner.clone());
    d.app.0.product.sidebar.dirty = true;
    d.app.0.snapshot_ready = true;
    d.app.0.opening = false;
    settle(&mut d);
    save(&mut d, "delegate-result");
    // It is done already. The sidebar and the header lead to it.
    assert_eq!(d.app.0.product.catalogue.delegated[&owner], [child.id]);
    assert!(d.app.0.child_in_hand().is_none());
    d.app.0.new_thread(Some(CWD.into()));
    assert!(d.app.0.product.new_parent().is_none());
}

#[test]
fn sent_chips_leave_the_composer_and_new_attachments_survive_the_receipt() {
    let (mut d, mut rx) = existing_picker(true);
    let owner = d.app.0.selected.clone();
    let file = |name: &str| arco_proto::ContentBlock::File {
        name: Some(name.into()),
        path: name.into(),
    };
    let remove = t("composer.removeAttachment");
    d.app
        .0
        .product
        .composer
        .attachments
        .insert(owner.clone(), vec![file("first.txt")]);
    settle(&mut d);
    assert!(has(&d, Role::Button, remove));
    d.click(Role::Button, t("composer.send"));
    let (id, _, _) = rpcs(&mut rx)
        .into_iter()
        .find(|(_, method, _)| *method == "threads.send")
        .unwrap();
    d.frame();
    assert!(!has(&d, Role::Button, remove));
    d.app
        .0
        .product
        .composer
        .attachments
        .entry(owner.clone())
        .or_default()
        .push(file("next.txt"));
    d.frame();
    assert!(has(&d, Role::Button, remove));
    d.app.0.receive_reply(id, json!({}));
    assert_eq!(
        d.app.0.product.composer.attachments[&owner],
        [file("next.txt")]
    );
}

#[test]
fn continuation_is_opt_in_and_never_submits_existing_draft_content() {
    use arco_proto::{Item, ItemKind, StopReason};
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let owner = app.selected.clone();
    app.timeline.set(Item {
        id: "end".into(),
        ordinal: 10,
        ts: None,
        turn_id: Some("stopped".into()),
        kind: ItemKind::TurnEnd {
            stop_reason: StopReason::Error,
            usage: None,
            duration_ms: Some(15000),
        },
    });
    settle(&mut d);
    assert!(!has(&d, Role::Button, "继续任务"));
    assert_eq!(d.app.0.drafts[&owner], "  继续上一步  ");
    d.app.0.drafts.clear();
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Running;
    settle(&mut d);
    assert!(!has(&d, Role::Button, "继续任务"));
    d.app.0.product.thread.as_mut().unwrap().status = arco_proto::ThreadStatus::Error;
    settle(&mut d);
    d.app.0.product.queue.push(arco_proto::QueuedMessage {
        id: "held".into(),
        content: vec![arco_proto::ContentBlock::Text {
            text: "held".into(),
        }],
    });
    settle(&mut d);
    assert!(!has(&d, Role::Button, "继续任务"));
    d.app.0.product.queue.clear();
    settle(&mut d);
    save(&mut d, "turn-resume");
    assert!(has(&d, Role::Button, "继续任务"));
    assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "threads.send"));
    d.click(Role::Button, "继续任务");
    settle(&mut d);
    let sends = rpcs(&mut rx)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.send")
        .collect::<Vec<_>>();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].2["threadId"], owner);
    assert!(
        sends[0].2["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("避免重复")
    );
}

/// A stop leaves the queue in place, and the task can go on before that.
#[test]
fn a_stopped_task_can_go_on_before_what_was_queued() {
    use arco_proto::{Item, ItemKind, StopReason};
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    app.drafts.clear();
    app.timeline.set(Item {
        id: "end".into(),
        ordinal: 10,
        ts: None,
        turn_id: Some("stopped".into()),
        kind: ItemKind::TurnEnd {
            stop_reason: StopReason::Cancelled,
            usage: None,
            duration_ms: Some(15000),
        },
    });
    app.product.queue.push(arco_proto::QueuedMessage {
        id: "later".into(),
        content: vec![arco_proto::ContentBlock::Text {
            text: "later".into(),
        }],
    });
    settle(&mut d);
    d.click(Role::Button, "继续任务");
    settle(&mut d);
    let sends = rpcs(&mut rx).into_iter();
    assert_eq!(sends.filter(|(_, m, _)| *m == "threads.send").count(), 1);
}

#[test]
fn blank_space_in_editor_focuses_the_draft() {
    for (offset_x, offset_y) in [(0., 18.), (8., 6.), (-8., 6.)] {
        let (mut d, _rx) = existing_picker(true);
        d.app.0.drafts.clear();
        let owner = d.app.0.selected.clone();
        settle(&mut d);
        d.click_at((600., 84.));
        d.frame();
        assert!(!d.app.0.product.composer.focused);
        let bounds = d
            .node(Role::MultilineTextInput, t("native.messageLabel"))
            .bounds()
            .unwrap();
        let x = if offset_x == 0. {
            (bounds.x0 + bounds.x1) * 0.5
        } else if offset_x > 0. {
            bounds.x1 + offset_x
        } else {
            bounds.x0 + offset_x
        };
        d.click_at((x as f32, (bounds.y1 + offset_y) as f32));
        d.type_text("继续");
        assert_eq!(
            d.app.0.drafts.get(&owner).map(String::as_str),
            Some("继续"),
            "{bounds:?} {offset_x}"
        );
    }
}

#[test]
fn slash_shows_agy_skills_after_switch_even_without_cached_commands() {
    for cache_first in [true, false] {
        let (mut d, mut rx) = existing_picker(true);
        let app = &mut d.app.0;
        app.drafts.clear();
        let owner = app.selected.clone();
        let mut agent = app.product.agents[0].clone();
        agent.id = "antigravity".into();
        agent.name = "Antigravity".into();
        agent.installed = true;
        agent.capabilities.mention_targets = true;
        app.product.agents.push(agent);
        app.product.commands = serde_json::from_value(json!([{"name":"old-codex"}])).unwrap();
        let target = serde_json::from_value(json!({"agentId":"antigravity","optionId":"model","model":"neon","label":"Neon","version":"fixture"})).unwrap();
        app.product.continuity.routes.insert(
            owner.clone(),
            crate::completions::Selection::new(target, 0, String::new()),
        );
        app.product.composer.request_focus = true;
        settle(&mut d);
        d.type_text("/");
        settle(&mut d);
        let calls = rpcs(&mut rx);
        let request = |method: &str| {
            let (id, _, params) = calls.iter().find(|(_, m, _)| *m == method).unwrap();
            assert_eq!(params["agentId"], "antigravity");
            *id
        };
        let cache = request("conversations.cachedCommands");
        let skills = request("agents.mentions");
        assert!(!calls.iter().any(|(_, m, _)| matches!(
            *m,
            "agents.options" | "threads.start" | "threads.send" | "conversations.submit"
        )));
        let mut replies = [
            (
                cache,
                json!({"targets":[],"commands":if cache_first {json!([])} else {json!([{"name":"draw-diagram","description":"绘制图表"},{"name":"draw-diagram"},{"name":"help"}])}}),
            ),
            (
                skills,
                json!({"targets":[{"kind":"skill","name":"draw-diagram","insert":"/draw-diagram"}]}),
            ),
        ];
        if !cache_first {
            replies.reverse();
        }
        for (id, reply) in replies {
            d.app.0.receive_reply(id, reply);
            settle(&mut d);
        }
        assert!(!has(&d, Role::Button, "/old-codex"));
        d.click(Role::Button, "技能");
        settle(&mut d);
        assert!(!has(&d, Role::Button, "/help"));
        if !cache_first {
            save(&mut d, "agy-slash-skills");
        }
        d.click(Role::Button, "/draw-diagram");
        settle(&mut d);
        assert_eq!(d.app.0.drafts[&owner], "/draw-diagram ");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "agents.mentions"
                | "agents.options"
                | "threads.start"
                | "threads.send"
                | "conversations.submit"
        )));
    }
}

#[test]
fn slash_discovers_native_skills_and_inserts_the_provider_spelling() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    app.drafts.clear();
    app.product.agents[0].capabilities.mention_targets = true;
    app.product.composer.request_focus = true;
    let owner = app.selected.clone();
    settle(&mut d);
    d.type_text("/");
    settle(&mut d);
    let entries = rpcs(&mut rx);
    assert!(!entries.iter().any(|(_, m, _)| matches!(
        *m,
        "agents.options" | "agents.mentions" | "threads.start" | "threads.send"
    )));
    let cached = entries
        .iter()
        .find(|(_, m, _)| *m == "conversations.cachedCommands")
        .unwrap();
    d.app
        .0
        .receive_reply(cached.0, json!({"targets":[],"commands":[]}));
    settle(&mut d);
    d.click(Role::Button, "加载命令");
    settle(&mut d);
    let entries = rpcs(&mut rx);
    let req = entries
        .iter()
        .find(|(_, name, _)| *name == "agents.mentions")
        .expect("explicit command discovery");
    assert_eq!(req.2["agentId"], "codex");
    d.app.0.receive_reply(req.0,json!({"targets":[
        {"kind":"skill","name":"review","description":"检查当前改动，列出需要修复的问题","insert":"$review"},
        {"kind":"skill","name":"docs","description":"查找项目文档","insert":"$docs"}
    ]}));
    settle(&mut d);
    save(&mut d, "slash-skills");
    d.click(Role::Button, "/review");
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&owner], "$review ");
}

#[test]
fn mentions_show_grouped_models_files_and_skills() {
    let (mut d, mut rx) = existing_picker(true);
    d.app.0.drafts.clear();
    d.app.0.product.agents[0].capabilities.mention_targets = true;
    d.app.0.product.composer.request_focus = true;
    settle(&mut d);
    d.type_text("@");
    std::thread::sleep(std::time::Duration::from_millis(100));
    settle(&mut d);
    for (req, method, _) in rpcs(&mut rx) {
        let response = match method {
            "conversations.cachedCommands" => {
                json!({"targets":[{"kind":"skill","name":"review","description":"检查当前改动","insert":"$review"}]})
            }
            "conversations.targets" => {
                json!([{"agentId":"claude","account":"Work","label":"Opus","model":"opus","optionId":"model","version":"fixture"}])
            }
            "fs.find" => json!({"paths":["assets","src/main.rs","docs/README.md"]}),
            _ => continue,
        };
        d.app.0.receive_reply(req, response);
    }
    settle(&mut d);
    save(&mut d, "mentions");
    assert!(has(&d, Role::Button, "main.rs"));
    d.click(Role::Button, "模型");
    settle(&mut d);
    save(&mut d, "mentions-models");
    assert!(!has(&d, Role::Button, "main.rs"));
    d.click(Role::Button, "Opus");
    settle(&mut d);
    assert_eq!(
        d.app.0.product.continuity.routes[&d.app.0.selected]
            .target
            .model,
        "opus"
    );
}

pub(super) fn existing_picker(with_model: bool) -> (Driver<Page>, UnboundedReceiver<Command>) {
    let (mut app, rx) = fixture(false, "zh");
    let example = crate::render_tests::conversation_fixture();
    app.product.thread = example.product.thread.clone();
    app.selected = example.selected.clone();
    app.product.new_thread_open = false;
    app.snapshot_ready = true;
    app.drafts
        .insert(app.selected.clone(), "  继续上一步  ".into());
    let mut other = app.product.agents[0].clone();
    other.id = "claude".into();
    other.name = "Claude Code".into();
    app.product.agents.push(other);
    if with_model {
        picker_options(&mut app)
    } else {
        app.product.options = example.product.options.clone();
    }
    (driver(app, 1152., 760.), rx)
}

#[test]
fn file_tree_resize_stays_below_window_controls() {
    use crate::assets::t;
    for width in [850., 998., 1152.] {
        let mut d = open_preview(width);
        d.app.0.product.prefs["fileTreeWidth"] = json!(120);
        d.app.0.workspace.path =
            "docs/long_project_ordered_metadata_analysis_and_recovery.md".into();
        d.ctx.set_text_scale(cpui::TextScale::Fixed(1.5));
        settle(&mut d);
        let bounds = |d: &Driver<Page>, role, key| d.node(role, t(key)).bounds().unwrap();
        let minimize = bounds(&d, Role::Button, "window.minimize");
        let divider = bounds(&d, Role::Splitter, "files.resizeTree");
        let close = bounds(&d, Role::Button, "common.close");
        let toggle = bounds(&d, Role::Button, "preview.source");
        assert!(divider.y0 >= minimize.y1, "{divider:?} {minimize:?}");
        assert!(toggle.x1 < close.x0, "{toggle:?} {close:?}");
        // Only the pane in the top-right corner shares a row with the
        // caption. The narrow preview is stacked below the conversation.
        let panel = bounds(&d, Role::Button, "panel.switch");
        if width == 850. {
            assert!(close.y0 >= minimize.y1 && close.x1 < width as f64 / 1.1);
            assert!(panel.x1 < minimize.x0, "{panel:?} {minimize:?}");
        } else {
            assert!(
                close.y0 < minimize.y1 && close.x1 < minimize.x0,
                "{close:?} {minimize:?}"
            );
            assert!(panel.x1 < toggle.x0, "{panel:?} {toggle:?}");
        }
        save(&mut d, &format!("preview-caption-{width}"));

        let x = ((divider.x0 + divider.x1) * 0.5) as f32;
        let y = (divider.y0 + 72.) as f32;
        d.ctx.input.pointer = Some((x, y));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pointer = Some((x - 36., y));
        d.frame();
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        settle(&mut d);
        let resized = bounds(&d, Role::Splitter, "files.resizeTree");
        assert!(
            resized.x0 < divider.x0 - 15. && resized.y0 >= minimize.y1,
            "{resized:?} {divider:?}"
        );
        let after = bounds(&d, Role::Button, "common.close");
        assert!((after.x1 - close.x1).abs() < 1., "{after:?} {close:?}");
        d.click(Role::Button, t("common.close"));
        settle(&mut d);
        assert!(!d.app.0.workspace.open);
    }
}

#[test]
fn markdown_preview_preserves_toolbar_spacing_and_existing_split() {
    for width in [850., 1152.] {
        let mut d = open_preview(width);
        let menu = d
            .nodes()
            .into_iter()
            .filter(|(_, n)| {
                n.role() == Role::Button && n.label() == Some(crate::assets::t("thread.more"))
            })
            .filter_map(|(_, n)| n.bounds())
            .max_by(|a, b| a.x0.total_cmp(&b.x0))
            .unwrap();
        d.click_at((
            ((menu.x0 + menu.x1) / 2.) as f32,
            ((menu.y0 + menu.y1) / 2.) as f32,
        ));
        settle(&mut d);
        assert!(has(
            &d,
            Role::MenuItem,
            crate::assets::t("open.copyFilePath")
        ));
        save(
            &mut d,
            if width < 900. {
                "markdown-more-small"
            } else {
                "markdown-more-wide"
            },
        );
        d.key(Key::Escape);
        settle(&mut d);
        d.click(Role::Button, crate::assets::t("preview.source"));
        settle(&mut d);
        assert!(has(&d, Role::Button, crate::assets::t("preview.rendered")));
    }
}

fn open_preview(width: f32) -> crate::test_driver::Driver<crate::project_picker_tests::Page> {
    use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};
    let (host, _rx) = existing_picker(true);
    let mut app = host.app.0;
    app.product.prefs["workspaceChatWidth"] = json!(640.);
    app.workspace.open = true;
    app.workspace.tab = "files".into();
    app.workspace.cwd = CWD.into();
    app.workspace.status = json!({"root":CWD});
    let path = "docs/conversation-takeover.md";
    app.read_file(path.into());
    app.receive_reply(app.product.next,json!(WorkspaceFileResult{
            path:path.into(),resolved_path:format!("{CWD}/{path}"),size_bytes:114*1024,
            content:FilePreviewContent::Text{
                text:"# 会话接管与用量控制\n\n在同一个会话里切换模型，原始消息和附件保持不变。\n\n## 上下文交接\n\n- 可编辑的预览\n- 保留原始记录".into(),language:Some("markdown".into()),truncated:false
            },review:None
        }));
    let mut d = driver(app, width, 760.);
    settle(&mut d);
    save(
        &mut d,
        if width < 900. {
            "markdown-small"
        } else {
            "markdown-wide"
        },
    );
    let back = d
        .node(Role::Button, crate::assets::t("files.back"))
        .bounds()
        .unwrap();
    let toggle = d
        .node(Role::Button, crate::assets::t("preview.source"))
        .bounds()
        .unwrap();
    let close = d
        .node(Role::Button, crate::assets::t("common.close"))
        .bounds()
        .unwrap();
    assert!(
        toggle.x0 - back.x1 > 60. && close.x0 - toggle.x1 > 18.,
        "{back:?} {toggle:?} {close:?}"
    );
    assert_eq!(d.app.0.product.prefs["workspaceChatWidth"], 640.);
    if width == 1152. {
        assert!((back.x0 - 537.).abs() < 10., "{back:?}");
    }
    d
}

#[test]
fn quota_windows_group_on_hover_and_click_without_refreshing_the_agent() {
    for dark in [false, true] {
        let (mut d, mut rx) = existing_picker(true);
        d.app.0.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        d.app.0.product.prefs["usageDisplay"] = json!("remaining");
        let when = now();
        let limits = vec![
            ("Gemini Models (7d)", 51., Some(when + 9 * 3600000)),
            ("Gemini Models (5h)", 0., Some(when + 5 * 3600000)),
            ("Claude and GPT models (7d)", 50., Some(when + 48 * 3600000)),
            ("Claude and GPT models (5h)", 0., None),
        ]
        .into_iter()
        .map(|(label, used_percent, resets_at)| arco_proto::RateLimit {
            label: label.into(),
            used_percent,
            resets_at,
            detail: None,
        })
        .collect::<Vec<_>>();
        d.app.0.product.agents[0].rate_limits = limits.clone();
        d.app.0.product.usage.rate_limits = limits;
        settle(&mut d);
        let label = "Gemini Models (7d) 49%";
        let bounds = d.node(Role::Button, label).bounds().unwrap();
        if !dark {
            d.ctx.input.pointer = Some((
                ((bounds.x0 + bounds.x1) / 2.) as f32,
                ((bounds.y0 + bounds.y1) / 2.) as f32,
            ));
            settle(&mut d);
            std::thread::sleep(std::time::Duration::from_millis(550));
            settle(&mut d);
            save(&mut d, "quota-hover");
            assert!(has(&d, Role::RadioButton, "已用"));
        }
        d.click(Role::Button, label);
        settle(&mut d);
        save(&mut d, if dark { "quota-dark" } else { "quota-light" });
        assert!(has(&d, Role::RadioButton, "已用"));
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, n)| n.label().is_some_and(|v| v.contains("剩余 %")))
        );
        d.click(Role::RadioButton, "已用");
        settle(&mut d);
        assert_eq!(d.app.0.product.prefs["usageDisplay"], "used");
        assert!(has(&d, Role::Button, "Gemini Models (7d) 51%"));
        d.key(Key::Escape);
        settle(&mut d);
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "agents.options" | "conversations.usage" | "threads.send"
        )));
    }
}

#[test]
fn image_and_text_leave_in_one_frame_before_ack_by_click_or_enter() {
    use arco_proto::ContentBlock;
    use base64::{Engine, engine::general_purpose::STANDARD};
    let png = |bytes: &[u8]| ContentBlock::Image {
        mime_type: "image/png".into(),
        data: Some(STANDARD.encode(bytes)),
        uri: None,
    };
    let first = png(include_bytes!("../../../desktop/icons/128x128.png"));
    let next = png(include_bytes!("../../../desktop/icons/32x32.png"));
    for enter in [false, true] {
        let (mut d, mut rx) = existing_picker(true);
        let owner = d.app.0.selected.clone();
        let label = t("native.messageLabel");
        let remove = t("composer.removeAttachment");
        let text = "请检查这张图";
        d.app.0.drafts.insert(owner.clone(), text.into());
        d.app
            .0
            .product
            .composer
            .attachments
            .insert(owner.clone(), vec![first.clone()]);
        settle(&mut d);
        assert!(has(&d, Role::Button, remove));
        if enter {
            d.click(Role::MultilineTextInput, label);
            d.frame();
            d.key(Key::Enter);
        } else {
            save(&mut d, "image-send-before");
            d.click(Role::Button, t("composer.send"));
        }
        d.frame();
        let mut sends = rpcs(&mut rx)
            .into_iter()
            .filter(|(_, m, _)| *m == "threads.send");
        let (id, _, params) = sends.next().expect("one pending send");
        assert!(sends.next().is_none());
        assert_eq!(params["content"][0]["text"], text);
        assert_eq!(params["content"][1], json!(first));
        assert!(
            d.node(Role::MultilineTextInput, label)
                .value()
                .unwrap_or_default()
                .is_empty()
        );
        assert!(!has(&d, Role::Button, remove));
        if !enter {
            save(&mut d, "image-send-pending");
        }
        d.app.0.drafts.insert(owner.clone(), text.into());
        d.app
            .0
            .product
            .composer
            .attachments
            .entry(owner.clone())
            .or_default()
            .push(next.clone());
        d.frame();
        assert!(has(&d, Role::Button, remove));
        assert!(has(&d, Role::Button, &format!("{} 1", t("item.image"))));
        if enter {
            d.app
                .0
                .reject_reply(id, "not_sent".into(), "offline".into());
            assert_eq!(d.app.0.drafts[&owner], format!("{text}\n\n{text}"));
            assert_eq!(
                d.app.0.product.composer.attachments[&owner],
                [first.clone(), next.clone()]
            );
        } else {
            d.app.0.receive_reply(id, json!({}));
            assert_eq!(d.app.0.drafts[&owner], text);
            assert_eq!(d.app.0.product.composer.attachments[&owner], [next.clone()]);
        }
    }
}

/// Withhold both the draft acknowledgement and the network receipt. The
/// first redraw must already show an empty editor and no sent thumbnails.
#[test]
fn image_send_redraws_before_the_durable_write_is_acknowledged() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir().unwrap();
    let (mut d, mut rx) = existing_picker(true);
    let owner = d.app.0.selected.clone();
    let wake = cpui::Waker::new(|| {});
    d.app.0.attach_drafts(crate::drafts::Worker::start(
        dir.path().to_owned(),
        wake.clone(),
    ));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while d.app.0.drafts_loading() {
        d.app.0.poll_drafts(wake.clone());
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 768, 512);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::NoCompression);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![80; 768 * 512 * 4])
            .unwrap();
    }
    let data = STANDARD.encode(bytes);
    d.app.0.product.composer.attachments.insert(
        owner.clone(),
        vec![arco_proto::ContentBlock::Image {
            data: Some(data.clone()),
            uri: None,
            mime_type: "image/png".into(),
        }],
    );
    d.app
        .0
        .drafts
        .insert(owner.clone(), "image with text".into());
    settle(&mut d);
    let label = t("native.messageLabel");
    d.click(Role::MultilineTextInput, label);
    d.frame();
    d.ctx.input.keys.push(Key::Enter);
    let started = std::time::Instant::now();
    let output = d.frame();
    assert!(output.repaint);
    assert!(d.app.0.has_deferred_draft_rpcs());
    d.frame();
    eprintln!(
        "image send: {} Base64 bytes, two offscreen frames {:?} before draft acknowledgement",
        data.len(),
        started.elapsed()
    );
    assert!(!has(&d, Role::Button, t("composer.removeAttachment")));
    assert!(
        d.node(Role::MultilineTextInput, label)
            .value()
            .unwrap_or_default()
            .is_empty()
    );
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, method, _)| *method == "threads.send")
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while d.app.0.has_deferred_draft_rpcs() {
        d.app.0.poll_drafts(wake.clone());
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut sent = rpcs(&mut rx)
        .into_iter()
        .filter(|(_, method, _)| *method == "threads.send");
    let (id, _, params) = sent.next().unwrap();
    assert!(sent.next().is_none());
    assert_eq!(params["content"][1]["data"], data);
    d.app.0.receive_reply(id, json!({}));
}
