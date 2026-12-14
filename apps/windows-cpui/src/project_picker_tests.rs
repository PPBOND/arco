//! The new conversation's project picker, worktree switcher and new worktree mode, driven in
//! real rendered frames. With `ARCO_SNAPSHOT_DIR` each state is also written as PNG.
use crate::{Conversation, backend::Command, test_driver::Driver};
use arco_proto::rpc::{AppInfo, WorktreeInfo, WorktreesResult};
use cpui::{App, Context, Key, Offscreen, Theme, Ui, accesskit::Role};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

const HOME: &str = "C:/Users/fixture";
const CWD: &str = "C:/Users/fixture/code/arco";
const DAY: i64 = 86_400_000;

struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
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

#[test]
fn blank_space_in_editor_focuses_the_draft() {
    for (offset_x, offset_y) in [(0., 18.), (8., 6.), (-8., 6.)] {
        let (mut d, _rx) = existing_picker(true);
        d.app.0.drafts.clear();
        let owner = d.app.0.selected.clone();
        settle(&mut d);
        d.click_at((600., 84.));
        d.frame();
        assert!(!d.app.0.product.composer_focused);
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
fn slash_discovers_native_skills_and_inserts_the_provider_spelling() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    app.drafts.clear();
    app.product.agents[0].capabilities.mention_targets = true;
    app.product.focus_composer = true;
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
    d.app.0.product.focus_composer = true;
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
        d.app.0.product.routes[&d.app.0.selected].target.model,
        "opus"
    );
}

fn existing_picker(with_model: bool) -> (Driver<Page>, UnboundedReceiver<Command>) {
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
fn markdown_preview_preserves_toolbar_spacing_and_existing_split() {
    use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};
    for width in [850., 1152.] {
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
        if width > 900. {
            assert!((back.x0 - 537.).abs() < 10., "{back:?}");
        }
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
fn secondary_click_opens_real_sidebar_menus_and_delete_still_requires_confirmation() {
    for dark in [false, true] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut rx) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let cwd = "C:/fixture/workspace";
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        app.product.prefs["projectExpanded"] = json!({(cwd):true});
        app.product.projects =
            serde_json::from_value(json!([project(cwd, "workspace", 2, 0, false)])).unwrap();
        let mut root = app.product.thread.clone().unwrap();
        root.updated_at = now();
        root.title = "会话接管与用量控制".into();
        let mut child = root.clone();
        child.id = "codex:child".into();
        child.native_id = "child".into();
        child.child_count = 0;
        child.title = "检查切换逻辑".into();
        child.parent = Some(arco_proto::ThreadParent {
            thread_id: root.id.clone(),
            call_id: None,
            confidence: arco_proto::LinkConfidence::Exact,
        });
        app.product.children_open.insert(root.id.clone());
        app.upsert(vec![root.clone(), child.clone()]);
        app.product.catalog_loaded = true;
        let mut d = driver(app, 1000., 740.);
        for (key, title) in [
            ("project", "workspace"),
            ("child", child.title.as_str()),
            ("thread", root.title.as_str()),
        ] {
            let nodes = d.nodes();
            let row = nodes
                .iter()
                .filter(|(_, node)| node.label() == Some(title))
                .filter_map(|(_, node)| node.bounds())
                .find(|b| b.x0 < 220. && b.y0 > 60.)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {key} {:?}",
                        nodes
                            .iter()
                            .filter_map(|(_, n)| n.label())
                            .take(24)
                            .collect::<Vec<_>>()
                    )
                });
            d.ctx.input.pointer = Some((
                ((row.x0 + row.x1) / 2.) as f32,
                ((row.y0 + row.y1) / 2.) as f32,
            ));
            d.frame();
            d.ctx.input.secondary = true;
            settle(&mut d);
            assert!(has(&d, Role::MenuItem, t("thread.rename")), "{key}");
            if key == "child" {
                assert!(has(&d, Role::MenuItem, t("thread.parent")));
                assert!(d.node(Role::MenuItem, t("drawer.child")).is_disabled());
            }
            if key == "project" {
                assert!(has(&d, Role::MenuItem, t("sidebar.newThread")));
            }
            save(
                &mut d,
                &format!("context-{key}-{}", if dark { "dark" } else { "light" }),
            );
            if key == "thread" {
                assert!(d.node(Role::MenuItem, t("thread.detach")).is_disabled());
                d.click(Role::MenuItem, t("thread.delete"));
                settle(&mut d);
                assert!(
                    d.nodes()
                        .iter()
                        .any(|(_, n)| matches!(n.role(), Role::Dialog | Role::AlertDialog))
                );
                save(
                    &mut d,
                    &format!("context-delete-{}", if dark { "dark" } else { "light" }),
                );
            }
            d.ctx.input.pointer = None;
            d.key(Key::Escape);
            settle(&mut d);
            assert!(!has(&d, Role::MenuItem, t("thread.rename")));
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, method, _)| matches!(
            *method,
            "threads.setDeleted" | "threads.detach" | "threads.update" | "projects.remove"
        )));
    }
}

#[test]
fn takeover_images_and_side_command_follow_the_destination() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let id = app.selected.clone();
    for agent in &mut app.product.agents {
        agent.capabilities.image_input = agent.id == "claude";
    }
    let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
    app.product.routes.insert(
        id.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    assert!(app.attachment_agent().unwrap().capabilities.image_input);
    app.drafts.insert(id.clone(), "/btw please check".into());
    app.send_draft();
    assert_eq!(app.drafts[&id], "/btw please check");
    assert!(!rpcs(&mut rx).iter().any(|(_, method, _)| matches!(
        *method,
        "threads.send" | "threads.sideQuestion" | "conversations.submit"
    )));
}

#[test]
fn logical_history_appears_above_live_rows_and_ignores_stale_pages() {
    let (host, mut rx) = existing_picker(true);
    let mut d = driver(host.app.0, 1152., 1150.);
    d.app.0.has_more = false;
    let id = d.app.0.selected.clone();
    d.app.0.request_past();
    let query = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.timeline")
        .unwrap()
        .0;
    let response = json!({"root":"claude:first","revision":2,"first":0,"model":"Opus","next":null,
      "page":{"threadId":"claude:first","segment":1,"before":null,
      "rows":[{"role":"User","text":"先保留现有接口"},{"role":"Assistant","text":"已核对旧接口，后续只改显示层。"}]}});
    d.app.0.receive_reply(query, response.clone());
    settle(&mut d);
    assert_eq!(d.app.0.product.past.rows.len(), 3);
    assert_eq!(d.app.0.product.past.rows[1].1, "先保留现有接口");
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    save(&mut d, "logical-history");
    d.app.0.product.past.next = Some(1);
    d.app.0.request_past();
    let stale = d.app.0.product.next;
    d.app
        .0
        .reject_reply(stale, "busy".into(), "Timeline changed".into());
    let retry = d.app.0.product.next;
    assert_ne!(retry, stale);
    assert!(d.app.0.product.past.rebuilding);
    assert_eq!(d.app.0.product.past.rows.len(), 3);
    d.app.0.receive_reply(retry, response.clone());
    assert!(!d.app.0.product.past.rebuilding);
    assert_eq!(d.app.0.product.past.rows.len(), 3);
    assert!(d.nodes().iter().any(|(_, n)| {
        n.label()
            .or(n.value())
            .is_some_and(|s| s.contains("先保留现有接口"))
    }));
    d.app.0.request_past();
    let query = d.app.0.product.next;
    d.app.0.generation += 1;
    d.app.0.product.past = Default::default();
    d.app.0.receive_reply(query, response);
    assert!(d.app.0.product.past.rows.is_empty());
}

#[test]
fn inactive_route_refusal_links_to_active_thread_and_keeps_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    let generation = d.app.0.generation;
    d.app.0.rpc(
        "conversations.activeMember",
        json!({"threadId":id}),
        crate::application::Pending::ActiveMember(id.clone(), generation),
    );
    let request = d.app.0.product.next;
    d.app.0.receive_reply(request, json!("claude:active"));
    settle(&mut d);
    assert!(has(&d, Role::Button, "前往当前会话"));
    d.app.0.rpc(
        "conversations.preview",
        json!({}),
        crate::application::Pending::RoutePreview(id.clone(), json!({})),
    );
    let request = d.app.0.product.next;
    d.app.0.reject_reply(
        request,
        "busy".into(),
        "Inactive conversation member. Open Usage to go to the active member.".into(),
    );
    settle(&mut d);
    let health = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.app.0.receive_reply(health, json!({"status":"ready"}));
    let lookup = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.usage")
        .unwrap()
        .0;
    d.app.0.receive_reply(
        lookup,
        json!({"active":"claude:active","managed":true,"exposure":22}),
    );
    settle(&mut d);
    save(&mut d, "inactive-member");
    d.click(Role::Button, "前往当前会话");
    settle(&mut d);
    assert_eq!(d.app.0.selected, "claude:active");
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "threads.send" | "conversations.submit"))
    );
}

#[test]
fn long_model_budget_list_pages_and_preserves_the_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    d.click(Role::Button, "用量");
    settle(&mut d);
    let health = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.app.0.receive_reply(health, json!({"status":"ready"}));
    let req = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.usage")
        .unwrap()
        .0;
    let policies = (0..24)
        .map(|i| json!({"agent":"codex","model":format!("example-{i}"),"spent":1234,"limit":60000}))
        .collect::<Vec<_>>();
    d.app.0.receive_reply(
        req,
        json!({"active":id,"managed":true,"managedRoots":2,"visibleRoots":9,"exposure":1234,"policies":policies}),
    );
    settle(&mut d);
    d.click(Role::Button, "模型预算");
    settle(&mut d);
    assert!(has(&d, Role::Button, "codex / example-0"));
    for hint in ["仅受管会话", "2 / 9"] {
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.label().or(n.value()).is_some_and(|v| v.contains(hint))),
            "missing {hint}"
        );
    }
    assert!(!has(&d, Role::Button, "codex / example-8"));
    d.click(Role::Button, "模型预算 · 下一页");
    settle(&mut d);
    save(&mut d, "usage-paged");
    assert!(!has(&d, Role::Button, "codex / example-0"));
    assert!(has(&d, Role::Button, "codex / example-8"));
    d.key(Key::Escape);
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
}

#[test]
fn settings_submenus_open_with_visible_choices_and_close_without_changes() {
    for (page, key) in [
        ("general", "settings.language"),
        ("general", "settings.externalEditor"),
        ("notifications", "settings.notificationsMode"),
    ] {
        for (width, dark) in [(1030., false), (690., true)] {
            let (mut app, _rx) = fixture(dark, "zh");
            app.product.settings =
                serde_json::to_value(arco_proto::rpc::Settings::default()).unwrap();
            app.product.settings_page = Some(page.into());
            let mut d = driver(app, width, 790.);
            let before = d.app.0.product.prefs.clone();
            d.click(Role::ComboBox, t(key));
            settle(&mut d);
            save(&mut d, &format!("submenu-{key}-{width}"));
            let choices = d
                .nodes()
                .into_iter()
                .filter(|(_, n)| n.role() == Role::ListBoxOption)
                .collect::<Vec<_>>();
            assert!(
                choices.len() >= 3,
                "{key}: expected choices, got {}",
                choices.len()
            );
            for (_, choice) in choices {
                let b = choice.bounds().unwrap();
                assert!(
                    b.x0 >= 0. && b.x1 <= f64::from(width) + 1. && b.width() >= 90.,
                    "{key} {b:?}"
                );
            }
            d.key(Key::Escape);
            settle(&mut d);
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.role() == Role::ListBoxOption)
            );
            assert_eq!(before, d.app.0.product.prefs);
        }
    }
}

#[test]
fn earlier_handoff_reloads_only_on_request_and_never_sends_the_user_body() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
    d.app.0.product.routes.insert(
        id.clone(),
        crate::completions::Selection::new(target, 0, String::new()),
    );
    d.app.0.send_draft();
    let preview = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.preview")
        .unwrap()
        .0;
    let rows=(0..256).map(|ordinal|json!({"ordinal":ordinal,"source":"Codex","kind":"User","text":format!("第 {ordinal} 条 {}", "交接内容".repeat(100))})).collect::<Vec<_>>();
    let handoff = format!(
        "{}{}\n\n",
        arco_proto::conversation::HANDOFF_HEADER,
        rows.iter()
            .map(|r| json!([r["source"], r["kind"], r["text"]]).to_string())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let tokens = handoff.len() / 2;
    assert!(arco_proto::conversation::split_handoff(&handoff).is_some());
    d.app.0.receive_reply(preview,json!({"source":"Codex","destination":"Claude","digest":"fixture","text":handoff,"tokens":tokens,"available":196000,"spent":14,"warning":false,"truncated":true,"resume":false,"requiresAccess":true,"access":["Target permissions unknown"],"omissions":["Older history outside loaded window"],"sections":rows}));
    settle(&mut d);
    assert!(
        d.nodes()
            .iter()
            .filter(|(_, node)| node.role() == Role::TextInput)
            .count()
            <= 7
    );
    save(&mut d, "long-handoff");
    d.click(Role::Button, "交接片段 · 下一页");
    settle(&mut d);
    assert!(
        d.nodes()
            .iter()
            .any(|(_, node)| node.value().is_some_and(|text| text.contains("第 4 条")))
    );
    d.key(Key::Escape);
    settle(&mut d);
    assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "threads.send" | "conversations.submit"))
    );
}

#[test]
fn selected_target_keeps_the_editor_clean_and_cancellation_restores_the_menu() {
    for (width, dark) in [(1152., false), (408., true)] {
        let (host, mut rx) = existing_picker(true);
        let mut app = host.app.0;
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let id = app.selected.clone();
        let target=serde_json::from_value(json!({"agentId":"claude","optionId":"model","model":"opus","label":"Opus","account":"Work","version":"fixture"})).unwrap();
        app.product.routes.insert(
            id.clone(),
            crate::completions::Selection::new(target, 0, "@Opus".into()),
        );
        app.drafts.insert(id.clone(), String::new());
        let mut d = driver(app, width, 760.);
        settle(&mut d);
        save(&mut d, &format!("composer-selected-{width}"));
        assert!(!has(&d, Role::Button, "交接设置"));
        assert!(has(&d, Role::Button, "取消切换"));
        d.click(Role::Button, "Opus");
        settle(&mut d);
        assert!(has(&d, Role::Button, "撤销 @ 选择"));
        save(&mut d, &format!("composer-change-{width}"));
        d.key(Key::Escape);
        settle(&mut d);
        d.click(Role::Button, "取消切换");
        settle(&mut d);
        assert!(!d.app.0.product.routes.contains_key(&id));
        assert_eq!(d.app.0.drafts[&id], "");
        assert!(has(&d, Role::Button, "GPT-6.1-Sol High"));
        for (name, control) in [("attachments", "composer.add"), ("actions", "thread.more")] {
            d.click(Role::Button, t(control));
            settle(&mut d);
            assert!(
                d.nodes().iter().any(|(_, n)| n.role() == Role::MenuItem),
                "{control}"
            );
            save(&mut d, &format!("submenu-{name}-{width}"));
            d.key(Key::Escape);
            settle(&mut d);
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.send" | "conversations.submit" | "threads.start"
        )));
    }
}

#[test]
fn selected_agent_discovers_models_once_and_never_sends_a_prompt() {
    for dark in [false, true] {
        let (mut d, mut rx) = existing_picker(true);
        if dark {
            d.app.0.product.prefs["theme"] = json!("dark");
            settle(&mut d);
        }
        let thread = d.app.0.selected.clone();
        d.click(Role::Button, "GPT-6.1-Sol High");
        settle(&mut d);
        d.click(Role::Button, "切换智能体");
        settle(&mut d);
        let query = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.targets")
            .unwrap()
            .0;
        if !dark {
            d.app.0.receive_reply(query, json!([]));
            settle(&mut d);
        }
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "agents.options"));
        d.click(Role::Button, "Claude Code");
        settle(&mut d);
        if dark {
            d.app.0.receive_reply(query, json!([]));
            settle(&mut d);
        }
        let list = rpcs(&mut rx);
        let preparations = list
            .iter()
            .filter(|(_, m, _)| *m == "agents.options")
            .collect::<Vec<_>>();
        assert_eq!(preparations.len(), 1);
        let req = preparations[0];
        assert_eq!(req.2["agentId"], "claude");
        assert_eq!(req.2["prepare"], true);
        assert!(!has(&d, Role::Button, "加载模型"));
        if !dark {
            save(&mut d, "switch-auto-loading");
        }
        d.app
            .0
            .receive_reply(req.0, json!({"options":[],"needsSession":false}));
        let refreshed = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.targets")
            .unwrap()
            .0;
        if dark {
            d.app.0.receive_reply(refreshed, json!([]));
            settle(&mut d);
            assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| *m == "agents.options"));
            d.click(Role::Button, crate::assets::t("common.retry"));
            settle(&mut d);
            let retry = rpcs(&mut rx)
                .into_iter()
                .find(|(_, m, _)| *m == "agents.options")
                .unwrap()
                .0;
            d.app
                .0
                .receive_reply(retry, json!({"options":[],"needsSession":false}));
        }
        let request = if dark {
            rpcs(&mut rx)
                .into_iter()
                .find(|(_, m, _)| *m == "conversations.targets")
                .unwrap()
                .0
        } else {
            refreshed
        };
        let rows=[("Fable","claude-fable-5-2[1m]"),("Haiku","haiku"),("Opus","opus"),("Sonnet","sonnet")].map(|(label,id)|json!({"agentId":"claude","optionId":"model","model":id,"label":label,"account":"Claude Ultra","version":"fixture"}));
        d.app.0.receive_reply(request, json!(rows));
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "Opus"));
        save(
            &mut d,
            if dark {
                "switch-auto-dark"
            } else {
                "switch-auto-light"
            },
        );
        d.click(Role::ListBoxOption, "Sonnet");
        settle(&mut d);
        assert_eq!(d.app.0.product.routes[&thread].target.model, "sonnet");
        assert_eq!(d.app.0.drafts[&thread], "  继续上一步  ");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.start" | "threads.send" | "conversations.submit" | "agents.options"
        )));
    }
}

#[test]
fn existing_model_menu_switches_agent_without_sending() {
    for native in [true, false] {
        let (mut d, mut rx) = existing_picker(native);
        let id = d.app.0.selected.clone();
        d.click(
            Role::Button,
            if native {
                "GPT-6.1-Sol High"
            } else {
                "切换模型"
            },
        );
        settle(&mut d);
        if native {
            save(&mut d, "existing-model-menu");
            d.click(Role::Button, "切换智能体");
            settle(&mut d);
        }
        let list = rpcs(&mut rx);
        let request = list
            .iter()
            .find(|(_, method, _)| *method == "conversations.targets")
            .expect("catalogue request")
            .0;
        d.app.0.receive_reply(request,json!([{"agentId":"claude","account":"Work","label":"Opus","model":"opus","optionId":"model","version":"fixture"}]));
        settle(&mut d);
        if native {
            save(&mut d, "existing-agents");
        }
        d.click(Role::Button, "Claude Code");
        settle(&mut d);
        if native {
            save(&mut d, "existing-agent-models");
        }
        d.click(Role::ListBoxOption, "Opus");
        settle(&mut d);
        assert_eq!(d.app.0.selected, id);
        assert_eq!(d.app.0.product.routes[&id].target.agent_id, "claude");
        assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
        assert!(!rpcs(&mut rx).iter().any(|(_, m, _)| matches!(
            *m,
            "threads.start" | "threads.send" | "conversations.submit"
        )));
        if native {
            save(&mut d, "existing-selected");
        }
    }
}

#[test]
fn closed_usage_never_requests_a_ledger_or_follows_a_late_health_reply() {
    let (mut d, mut rx) = existing_picker(true);
    for _ in 0..32 {
        d.frame();
    }
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| matches!(*m, "conversations.capabilities" | "conversations.usage"))
    );
    d.click(Role::Button, "用量");
    settle(&mut d);
    let old = rpcs(&mut rx)
        .into_iter()
        .find(|(_, m, _)| *m == "conversations.capabilities")
        .unwrap()
        .0;
    d.key(Key::Escape);
    settle(&mut d);
    d.click(Role::Button, "用量");
    settle(&mut d);
    d.app.0.receive_reply(old, json!({"status":"ready"}));
    assert!(
        !rpcs(&mut rx)
            .iter()
            .any(|(_, m, _)| *m == "conversations.usage")
    );
    assert!(d.app.0.product.conversation_usage.is_none());
}

#[test]
fn usage_popover_dismisses_without_changing_the_draft() {
    let (mut d, mut rx) = existing_picker(true);
    let id = d.app.0.selected.clone();
    for action in 0..4 {
        d.click(Role::Button, "用量");
        settle(&mut d);
        let health = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.capabilities")
            .unwrap()
            .0;
        d.app.0.receive_reply(health, json!({"status":"ready"}));
        let query = rpcs(&mut rx)
            .into_iter()
            .find(|(_, m, _)| *m == "conversations.usage")
            .unwrap()
            .0;
        let usage = if action == 1 {
            json!({"active":id,"exposure":34260,"limit":60000,"measured":{"input":28920,"output":5340},"models":{"codex / example":{"input":28920,"output":5340}},"policies":[{"agent":"codex","model":"example","spent":34260,"warning":30000,"limit":90000}]})
        } else {
            json!({"active":id,"managed":false,"exposure":0,"turns":[],"segments":[],"estimated":0,"reserved":0})
        };
        if action != 3 {
            d.app.0.receive_reply(query, usage.clone());
        }
        settle(&mut d);
        assert!(has(&d, Role::Button, "关闭用量"));
        assert!(!has(&d, Role::Button, "保存预算"));
        match action {
            0 => {
                save(&mut d, "usage-summary");
                d.click(Role::Button, "设置预算");
                settle(&mut d);
                save(&mut d, "usage-budget");
                assert!(d.nodes().iter().any(|(_, n)| {
                    n.label()
                        .or(n.value())
                        .is_some_and(|v| v.contains("清空预算也不会退出"))
                }));
                assert!(has(&d, Role::Button, "保存预算"));
                d.click(Role::Button, "关闭用量");
            }
            1 => {
                save(&mut d, "usage-recorded");
                d.click(Role::Button, "模型预算");
                settle(&mut d);
                save(&mut d, "usage-models");
                d.click(Role::Button, "codex / example");
                settle(&mut d);
                save(&mut d, "usage-edit-model");
                d.click(Role::Button, "保存预算");
                let (_, _, p) = rpcs(&mut rx)
                    .into_iter()
                    .find(|(_, m, _)| *m == "conversations.setModelBudget")
                    .unwrap();
                assert_eq!(p["warning"], 30000);
                assert_eq!(p["limit"], 90000);
                assert_eq!(p["model"], "example");
                d.click(Role::Button, "用量");
            }
            2 => {
                d.key(Key::Escape);
            }
            _ => {
                d.click_at((200., 170.));
                d.app.0.receive_reply(query, usage);
            }
        }
        settle(&mut d);
        assert!(!has(&d, Role::Button, "关闭用量"), "dismissal {action}");
        assert!(d.app.0.product.conversation_usage.is_none());
        assert_eq!(d.app.0.drafts[&id], "  继续上一步  ");
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn project(path: &str, name: &str, threads: u32, days_ago: i64, pinned: bool) -> Value {
    let at = now() - days_ago * DAY;
    json!({"path":path,"name":name,"exists":true,"pinned":pinned,"hidden":false,"added":true,
        "threadCount":threads,"rootThreadCount":threads,"lastActivityAt":at,"lastRootActivityAt":at})
}

fn worktree(path: &str, branch: Option<&str>, main: bool) -> WorktreeInfo {
    WorktreeInfo {
        path: path.into(),
        branch: branch.map(str::to_owned),
        head: Some("3f2a9c1d0b7e".into()),
        is_main: main,
        is_current: main,
        detached: branch.is_none(),
    }
}

fn fixture(dark: bool, language: &str) -> (Conversation, UnboundedReceiver<Command>) {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["language"] = json!(language);
    // The sidebar lists the same project names; collapsed, every named button is the picker's.
    app.product.prefs["sidebarCollapsed"] = json!(true);
    let (backend, commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.product.agents = vec![serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":false,"resume":true,"listSessions":true}})).unwrap()];
    app.selected.clear();
    app.product.thread = None;
    app.product.new_thread_open = true;
    app.product.cwd = CWD.into();
    app.product.app_info = Some(AppInfo {
        version: "0.0.0".into(),
        protocol_version: 1,
        platform: "windows".into(),
        hostname: "fixture".into(),
        home_dir: HOME.into(),
        data_dir: format!("{HOME}/.arco"),
        remote_client: false,
    });
    app.product.projects = serde_json::from_value(json!([
        project(CWD, "arco", 12, 1, false),
        project("C:/Users/fixture/code/arco-docs", "arco-docs", 4, 3, false),
        project("C:/Users/fixture/code/infra", "infra", 2, 60, true),
        project(
            "C:/Users/fixture/code/beta-service",
            "beta-service",
            7,
            5,
            false
        ),
        project("D:/work/中文项目", "中文项目", 3, 2, false),
        project("C:/Users/fixture/code/new-idea", "new-idea", 0, 400, false),
        project(
            "C:/Users/fixture/code/legacy-tool",
            "legacy-tool",
            9,
            90,
            false
        ),
        project("C:/Users/fixture/code/old-site", "old-site", 1, 200, false),
        project(
            "C:/Users/fixture/.arco/worktrees/1a2b/arco",
            "arco",
            1,
            1,
            false
        ),
    ]))
    .unwrap();
    app.product.worktrees.replace(
        CWD,
        0,
        WorktreesResult {
            is_repo: true,
            main_root: Some(CWD.into()),
            worktrees: vec![
                worktree(CWD, Some("main"), true),
                worktree(
                    "C:/Users/fixture/code/arco-worktrees/picker",
                    Some("feature/picker"),
                    false,
                ),
                worktree("C:/Users/fixture/.arco/worktrees/1a2b/arco", None, false),
            ],
        },
    );
    app.product.new_options.begin("codex", CWD, None, false);
    let prefs = app.product.prefs.clone();
    app.product
        .new_options
        .accept(&prefs, "codex", CWD, &mut app.product.options, false);
    (app, commands)
}

fn driver(app: Conversation, width: f32, height: f32) -> Driver<Page> {
    let fonts = crate::assets::fonts(&app.product.prefs);
    let mut driver = Driver {
        r: Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: Page(app),
    };
    for _ in 0..4 {
        driver.frame();
    }
    driver
}

fn rpcs(commands: &mut UnboundedReceiver<Command>) -> Vec<(u64, &'static str, Value)> {
    let mut out = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(id, method, params) = command {
            out.push((id, method, params));
        }
    }
    out
}

fn has(driver: &Driver<Page>, role: Role, label: &str) -> bool {
    driver
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == role && node.label() == Some(label))
}

fn save(d: &mut Driver<Page>, name: &str) {
    let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
        return;
    };
    // Frames come faster than real time here, and a frame moves a transition at most 1/15 s:
    // let a popover's fade-in finish first.
    for _ in 0..4 {
        std::thread::sleep(std::time::Duration::from_millis(70));
        d.frame();
    }
    let target = &d.r;
    std::fs::create_dir_all(&directory).unwrap();
    let path = std::path::PathBuf::from(directory).join(format!("{name}.png"));
    let frame = target.snapshot();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels: Vec<u8> = frame
        .pixels
        .iter()
        .flat_map(|value| {
            [
                (value >> 16) as u8,
                (value >> 8) as u8,
                *value as u8,
                (value >> 24) as u8,
            ]
        })
        .collect();
    writer.write_image_data(&pixels).unwrap();
}

fn t(key: &'static str) -> &'static str {
    crate::assets::t(key)
}

fn settle(driver: &mut Driver<Page>) {
    for _ in 0..3 {
        driver.frame();
    }
}

#[test]
#[ignore = "requires an explicit settings fixture with two existing Codex homes"]
fn configured_codex_homes_are_both_selectable_after_restart() {
    let file = std::env::var_os("ARCO_PROFILE_SETTINGS_FIXTURE").unwrap();
    let settings: arco_proto::rpc::Settings =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let registry = arco_core::registry::Registry::from_settings(&settings).unwrap();
    let (mut app, mut commands) = fixture(false, "zh");
    app.product.settings = json!(settings);
    // The snapshots resolve installations and home ids without starting either app server.
    app.product.agents = registry
        .all()
        .filter_map(|agent| agent.snapshot())
        .filter(|agent| agent.kind == arco_proto::AgentKind::Codex)
        .collect();
    let extra = app
        .product
        .usable_agents()
        .find(|agent| agent.id != "codex")
        .unwrap()
        .clone();
    assert_eq!(app.product.usable_agents().count(), 2);
    app.product.agent = "codex".into();
    let mut d = driver(app, 1024., 720.);
    for (label, id) in [(&*extra.name, &*extra.id), ("Codex", "codex")] {
        d.click(Role::Button, t("composer.agent"));
        settle(&mut d);
        if id != "codex" {
            save(&mut d, "codex-restart");
        }
        d.click(Role::MenuItemCheckBox, label);
        settle(&mut d);
        assert_eq!(d.app.0.product.agent, id);
        assert!(
            rpcs(&mut commands)
                .iter()
                .any(|(_, method, p)| *method == "agents.options" && p["agentId"] == id)
        );
    }
}

#[test]
fn first_send_shows_progress_and_rejection_keeps_a_single_retryable_draft() {
    let (mut app, mut commands) = fixture(false, "zh");
    app.product.agent = "codex".into();
    app.product.focus_composer = true;
    let mut d = driver(app, 1024., 720.);
    d.type_text("first message");
    settle(&mut d);
    assert!(
        !rpcs(&mut commands)
            .iter()
            .any(|(_, m, _)| m.starts_with("threads."))
    );
    let send = t("composer.send");
    let before = d.node(Role::Button, send).bounds().unwrap();
    d.click(Role::Button, send);
    settle(&mut d);
    let busy = d.node(Role::Button, &format!("{send}…"));
    assert_eq!(busy.bounds().unwrap(), before);
    assert!(!d.app.0.composer_enabled());
    d.app.0.send_draft();
    let sent: Vec<_> = rpcs(&mut commands)
        .into_iter()
        .filter(|(_, m, _)| *m == "threads.start")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].2["content"],
        json!([{"type":"text","text":"first message"}])
    );
    d.app
        .0
        .reject_reply(sent[0].0, "not_sent".into(), "unavailable".into());
    settle(&mut d);
    assert_eq!(d.app.0.drafts[""], "first message");
    assert!(d.app.0.composer_enabled());
}

#[test]
fn new_conversation_can_enable_and_switch_a_discovered_codex_home() {
    use arco_core::registry::{Registry, codex_profile_id, codex_profile_name};
    use arco_proto::rpc::Settings;
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let home = root.join("codex~work");
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let id = codex_profile_id(&home).unwrap();
    let name = codex_profile_name(&home);
    let (mut app, mut commands) = fixture(false, "zh");
    app.product.agent = "codex".into();
    app.drafts.insert(String::new(), "keep this draft".into());
    struct Pick(Conversation, Option<std::path::PathBuf>);
    impl App for Pick {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.discover_codex_profiles(ui, self.1.take());
        }
    }
    let mut pick = Driver::with_size(Pick(app, Some(home.clone())), 600., 400.);
    for _ in 0..100 {
        pick.frame();
        if pick.app.0.available_codex_profiles().any(|p| p.id == id) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut d = driver(pick.app.0, 1024., 720.);
    d.click(Role::Button, t("composer.agent"));
    settle(&mut d);
    assert!(has(&d, Role::MenuItemCheckBox, "Codex"));
    assert!(has(&d, Role::MenuItem, &name));
    save(&mut d, "codex-choice");
    rpcs(&mut commands);
    d.click(Role::MenuItem, &name);
    assert!(!d.app.0.new_agent_can_send());
    let requests = rpcs(&mut commands);
    let (request, _, params) = requests.iter().find(|r| r.1 == "settings.update").unwrap();
    let patch = &params["patch"];
    assert_eq!(patch["agents"][&id]["env"]["CODEX_HOME"], json!(home));
    assert!(patch["agents"]["codex"].is_null());
    let mut settings: Settings = serde_json::from_value(patch.clone()).unwrap();
    // No real agent is started. Use the test binary solely for the installed-file check.
    settings.agents.get_mut(&id).unwrap().binary_path =
        Some(std::env::current_exe().unwrap().display().to_string());
    let registry = Registry::from_settings(&settings).unwrap();
    let info = registry.get(&id).unwrap().snapshot().unwrap();
    d.app.0.receive_reply(*request, json!(settings));
    let request = rpcs(&mut commands)
        .into_iter()
        .find(|r| r.1 == "agents.list")
        .unwrap()
        .0;
    d.app.0.receive_reply(request, json!({"agents":[info]}));
    assert_eq!(d.app.0.product.agent, id);
    assert_eq!(d.app.0.drafts[""], "keep this draft");
    assert!(
        rpcs(&mut commands)
            .iter()
            .any(|(_, method, p)| *method == "agents.options" && p["agentId"] == id)
    );
    settle(&mut d);
    d.click(Role::Button, t("composer.agent"));
    settle(&mut d);
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::MenuItemCheckBox && n.label() == Some(&name))
            .count(),
        1
    );
    save(&mut d, "codex-selected");
    d.click(Role::MenuItemCheckBox, "Codex");
    assert_eq!(d.app.0.product.agent, "codex");
    std::fs::remove_dir(home.join("sessions")).unwrap();
    std::fs::remove_dir(home).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn the_project_picker_lists_searches_and_chooses_like_the_original() {
    for (dark, width) in [(false, 1152.), (true, 1152.), (false, 560.), (false, 400.)] {
        let (app, _commands) = fixture(dark, "zh");
        let mut d = driver(app, width, 720.);
        let theme = if dark { "dark" } else { "light" };
        let trigger = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let input = d
            .node(Role::MultilineTextInput, t("native.messageLabel"))
            .bounds()
            .unwrap();
        assert!((trigger.height() - 28.).abs() < 0.5, "{width}: {trigger:?}");
        assert!(trigger.y0 > input.y1, "{width}: {trigger:?} {input:?}");
        assert!(
            trigger.x1 <= f64::from(width) - 8.,
            "{width}: the trigger stays inside the window {trigger:?}"
        );
        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::TextInput, t("sidebar.search")),
            "{width}: the search field takes the focus when the picker opens"
        );
        let search = d
            .node(Role::TextInput, t("sidebar.search"))
            .bounds()
            .unwrap();
        let expected = (f64::from(width) - 32.).min(384.);
        let arco = d.node(Role::Button, "arco").bounds().unwrap();
        assert!((arco.height() - 48.).abs() < 0.5, "{arco:?}");
        assert!(
            arco.width() <= expected && arco.width() >= expected - 16.,
            "{width}: {arco:?} in a {expected}-pixel popover"
        );
        assert!(search.y1 <= arco.y0, "{search:?} {arco:?}");
        assert!(arco.y1 <= trigger.y0, "the popover opens above its trigger");
        // Arco's own worktree of `arco` is reached through the worktree switcher, not listed.
        let named_arco = d
            .nodes()
            .into_iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("arco"))
            .count();
        assert_eq!(named_arco, 1);
        save(&mut d, &format!("project-picker-open-{theme}-{width}"));

        d.type_text("ARCO doc");
        settle(&mut d);
        assert!(has(&d, Role::Button, "arco-docs"));
        assert!(!has(&d, Role::Button, "beta-service"));
        assert!(!has(&d, Role::Button, "infra"));
        save(&mut d, &format!("project-picker-search-{theme}-{width}"));

        for _ in 0.."ARCO doc".chars().count() {
            d.key(Key::Backspace);
        }
        d.type_text("zzz");
        settle(&mut d);
        assert!(!has(&d, Role::Button, "arco"));
        for _ in 0..3 {
            d.key(Key::Backspace);
        }
        d.type_text("ar");
        settle(&mut d);
        // Typing highlights the first match; Down moves to the next; Enter chooses it.
        d.key(Key::Down);
        d.key(Key::Enter);
        settle(&mut d);
        assert_eq!(d.app.0.product.cwd, "C:/Users/fixture/code/arco-docs");
        assert!(!has(&d, Role::TextInput, t("sidebar.search")));
        assert_eq!(
            d.app.0.product.prefs["lastProject"],
            json!(d.app.0.product.cwd)
        );

        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        assert!(has(&d, Role::TextInput, t("sidebar.search")));
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::TextInput, t("sidebar.search")),
            "reopening clears and focuses the search"
        );
        d.key(Key::Escape);
        settle(&mut d);
        assert!(!has(&d, Role::TextInput, t("sidebar.search")));

        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        d.click(Role::Button, t("composer.quickChat"));
        settle(&mut d);
        assert_eq!(d.app.0.product.cwd, "");
        assert!(!has(&d, Role::Button, t("worktree.runIn")));
        save(&mut d, &format!("project-picker-quick-{theme}-{width}"));
    }
}

#[test]
fn three_hundred_projects_open_and_filter_without_slow_frames() {
    let (mut app, _commands) = fixture(false, "en");
    let mut projects = Vec::new();
    for i in 0..300 {
        projects.push(project(
            &format!("D:/src/team-{}/service-{i:03}", i % 7),
            &format!("service-{i:03}"),
            1 + i as u32 % 5,
            i % 40,
            i % 50 == 0,
        ));
    }
    app.product.projects = serde_json::from_value(Value::Array(projects)).unwrap();
    let mut d = driver(app, 1152., 720.);
    d.click(Role::Button, t("composer.project"));
    settle(&mut d);
    let mut slowest = std::time::Duration::ZERO;
    for text in ["s", "e", "r", "v", "i", "c", "e", "-", "2", "9"] {
        d.ctx.input.text.push_str(text);
        let started = std::time::Instant::now();
        d.frame();
        slowest = slowest.max(started.elapsed());
    }
    settle(&mut d);
    let shown = |prefix: &str| {
        d.nodes()
            .into_iter()
            .filter(|(_, node)| {
                node.role() == Role::Button
                    && node.label().is_some_and(|label| label.starts_with(prefix))
            })
            .count()
    };
    // The list is virtualized: only the rows in view exist, and every one of them matches.
    assert!(shown("service-29") >= 5, "{}", shown("service-29"));
    assert_eq!(shown("service-"), shown("service-29"));
    println!("PERF project picker keystroke frame max {slowest:?}");
    assert!(
        slowest < std::time::Duration::from_millis(250),
        "slowest keystroke frame {slowest:?}"
    );
    save(&mut d, "project-picker-300-search");
}

#[test]
fn the_worktree_switcher_lists_every_checkout_and_starts_in_the_chosen_one() {
    for dark in [false, true] {
        let (app, _commands) = fixture(dark, "zh");
        let mut d = driver(app, 1152., 720.);
        let project = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let switcher = d.node(Role::Button, t("worktree.switch")).bounds().unwrap();
        assert!((switcher.height() - 28.).abs() < 0.5);
        assert!(switcher.x0 > project.x1 && (switcher.y0 - project.y0).abs() < 1.);
        d.click(Role::Button, t("worktree.switch"));
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "main"));
        assert!(has(&d, Role::ListBoxOption, "3f2a9c1"));
        save(
            &mut d,
            &format!("worktree-switcher-{}", if dark { "dark" } else { "light" }),
        );
        d.key(Key::Down);
        settle(&mut d);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "main"),
            "Down moves into the worktrees as in the model menu"
        );
        d.click(Role::ListBoxOption, "feature/picker");
        settle(&mut d);
        assert_eq!(
            d.app.0.product.cwd,
            "C:/Users/fixture/code/arco-worktrees/picker"
        );
        save(
            &mut d,
            &format!("worktree-switched-{}", if dark { "dark" } else { "light" }),
        );
    }
}

#[test]
fn a_remote_client_keeps_the_worktree_switcher_but_cannot_create_a_worktree() {
    let (mut app, _commands) = fixture(false, "zh");
    app.product.app_info.as_mut().unwrap().remote_client = true;
    app.product.new_worktree.new = true;
    let d = driver(app, 1152., 720.);
    assert!(has(&d, Role::Button, t("worktree.switch")));
    assert!(!has(&d, Role::Button, t("worktree.runIn")));
    assert!(!d.app.0.wants_new_worktree());
}

#[test]
fn a_new_worktree_is_created_before_the_first_send_and_its_folder_starts_the_conversation() {
    for (dark, fail) in [(false, false), (true, false), (false, true)] {
        let (app, mut commands) = fixture(dark, "zh");
        let theme = if dark { "dark" } else { "light" };
        let mut d = driver(app, 1152., 720.);
        rpcs(&mut commands);
        let project = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let run_in = d.node(Role::Button, t("worktree.runIn")).bounds().unwrap();
        assert!((run_in.height() - 28.).abs() < 0.5);
        assert!(run_in.x0 > project.x1 && (run_in.y0 - project.y0).abs() < 1.);
        d.click(Role::Button, t("worktree.runIn"));
        settle(&mut d);
        assert!(has(&d, Role::Button, t("worktree.local")));
        save(&mut d, &format!("new-worktree-menu-{theme}"));
        d.click(Role::Button, t("worktree.new"));
        settle(&mut d);
        assert!(d.app.0.product.new_worktree.new);
        assert!(
            has(&d, Role::Button, t("worktree.local")),
            "choosing a new worktree keeps the menu open on its base branches"
        );
        assert!(
            has(&d, Role::Button, t("worktree.switch")),
            "the switcher stays, as the original"
        );
        let asked = rpcs(&mut commands);
        let branch_asks: Vec<_> = asked
            .iter()
            .filter(|(_, method, _)| *method == "workspace.gitBranches")
            .collect();
        assert_eq!(branch_asks.len(), 1, "{asked:?}");
        let (id, _, params) = branch_asks[0];
        assert_eq!(params, &json!({"cwd":CWD}));
        d.app.0.receive_reply(
            *id,
            json!({"isRepo":true,"current":"main","branches":["main","feature/picker","release/0.6"]}),
        );
        settle(&mut d);
        assert!(has(&d, Role::ListBoxOption, "main"));
        save(&mut d, &format!("new-worktree-base-{theme}"));
        d.click(Role::ListBoxOption, "release/0.6");
        settle(&mut d);
        assert!(
            !has(&d, Role::ListBoxOption, "main"),
            "a base closes the menu"
        );
        assert_eq!(
            d.app.0.product.new_worktree.base.as_deref(),
            Some("release/0.6")
        );
        d.click(Role::MultilineTextInput, t("native.messageLabel"));
        d.type_text("Fix the picker");
        settle(&mut d);
        save(&mut d, &format!("new-worktree-mode-{theme}"));
        rpcs(&mut commands);
        d.click(Role::Button, t("composer.send"));
        settle(&mut d);
        let asked = rpcs(&mut commands);
        assert!(
            !asked
                .iter()
                .any(|(_, method, _)| *method == "threads.start"),
            "the conversation waits for its worktree"
        );
        let (id, _, params) = asked
            .iter()
            .find(|(_, method, _)| *method == "workspace.createWorktree")
            .expect("the send creates the worktree first")
            .clone();
        assert_eq!(params, json!({"cwd":CWD,"base":"release/0.6"}));
        assert!(has(&d, Role::Button, t("worktree.creating")));
        assert!(!d.app.0.composer_enabled());
        assert!(
            d.node(Role::MultilineTextInput, t("native.messageLabel"))
                .is_disabled(),
            "the message waits as it was sent while its worktree is made"
        );
        d.type_text(" later");
        settle(&mut d);
        assert_eq!(d.app.0.drafts[""], "Fix the picker");
        save(&mut d, &format!("new-worktree-creating-{theme}"));
        // A second Enter while it is created sends nothing.
        d.app.0.send_draft();
        assert!(rpcs(&mut commands).is_empty());
        if fail {
            d.app.0.reject_reply(
                id,
                "git".into(),
                "fatal: invalid reference: release/0.6".into(),
            );
            settle(&mut d);
            assert_eq!(d.app.0.drafts[""], "Fix the picker");
            assert_eq!(
                d.app.0.product.new_worktree.error.as_deref(),
                Some("fatal: invalid reference: release/0.6")
            );
            assert!(d.app.0.composer_enabled());
            assert!(rpcs(&mut commands).is_empty());
            save(&mut d, &format!("new-worktree-failed-{theme}"));
            continue;
        }
        let path = format!("{HOME}/.arco/worktrees/3f2a/arco");
        d.app
            .0
            .receive_reply(id, json!({"path":path,"head":"3f2a9c1d0b7e"}));
        let asked = rpcs(&mut commands);
        assert!(
            asked
                .iter()
                .any(|(_, method, params)| *method == "workspace.worktrees"
                    && params["cwd"] == json!(CWD)),
            "the project's worktrees are asked again: {asked:?}"
        );
        let (start, _, params) = asked
            .iter()
            .find(|(_, method, _)| *method == "threads.start")
            .expect("the conversation starts once the worktree exists")
            .clone();
        assert_eq!(params["cwd"], json!(path));
        assert_eq!(
            params["content"][0],
            json!({"type":"text","text":"Fix the picker"})
        );
        assert_eq!(
            d.app.0.product.cwd, CWD,
            "the project stays the next default"
        );
        assert!(!d.app.0.product.new_worktree.creating);
        // The start fails; sending again reuses the worktree instead of making another.
        d.app
            .0
            .reject_reply(start, "agent_failed".into(), "agent exited".into());
        settle(&mut d);
        assert!(d.app.0.product.new_worktree.new);
        d.app.0.send_draft();
        let asked = rpcs(&mut commands);
        assert!(
            !asked
                .iter()
                .any(|(_, method, _)| *method == "workspace.createWorktree"),
            "{asked:?}"
        );
        let (start, _, params) = asked
            .iter()
            .find(|(_, method, _)| *method == "threads.start")
            .expect("the retry starts at once")
            .clone();
        assert_eq!(params["cwd"], json!(path));
        d.app.0.receive_reply(
            start,
            json!({"thread":{"id":"codex:started","nativeId":"started","agentId":"codex","title":"Fix the picker","cwd":path,"source":"cli","status":"idle","updatedAt":0,"live":true,"resumable":true,"childCount":0,"archived":false}}),
        );
        settle(&mut d);
        assert!(
            !d.app.0.product.new_worktree.new,
            "a started conversation ends new worktree mode"
        );
        assert_eq!(d.app.0.product.new_worktree.base, None);
    }
}

fn picker_options(app: &mut Conversation) {
    let model = |value: &str, name: &str, description: &str| json!({"value":value,"name":name,"description":description,"group":null});
    let effort = |value: &str, description: &str| json!({"value":value,"name":value,"description":description,"group":null});
    app.product.options = serde_json::from_value(json!([
        {"id":"model","name":"Model","description":null,"category":"model",
         "currentValue":"gpt-6.1-sol","choices":[
            model("gpt-6.1-sol", "GPT-6.1-Sol", "Latest frontier agentic coding model."),
            model("gpt-6.1-mini", "GPT-6.1-Mini", "Smaller, faster and cheaper."),
            model("gpt-6-codex", "GPT-6-Codex (1M context)", "Optimized for long agentic coding tasks."),
            model("gpt-6", "GPT-6", "Broad world knowledge with strong general reasoning."),
            model("gpt-5.5", "GPT-5.5", "Previous generation, kept for teams that pinned it in their configuration."),
            model("gpt-5.5-mini", "GPT-5.5-Mini", "Previous generation, smaller."),
         ]},
        {"id":"reasoning_effort","name":"Reasoning effort","description":null,
         "category":"thought_level","currentValue":"high","choices":[
            effort("low", "Fast responses with lighter reasoning"),
            effort("medium", "Balances speed and reasoning depth"),
            effort("high", "Greater reasoning depth for complex problems"),
            effort("xhigh", "Extra high reasoning depth for complex problems"),
            effort("max", "Maximum reasoning depth"),
            effort("ultra", "Reasoning without a budget"),
         ]},
        {"id":"serviceTier","name":"Speed","description":null,"category":"other",
         "currentValue":"default","choices":[
            model("default", "Standard", ""),
            model("priority", "Fast", "Faster responses at a higher cost."),
         ]},
    ]))
    .unwrap();
}

#[test]
fn the_model_picker_lists_four_models_then_more_and_the_effort_as_segments() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let (mut app, _commands) = fixture(dark, "zh");
        picker_options(&mut app);
        let mut d = driver(app, 1152., 720.);
        d.click(Role::Button, "GPT-6.1-Sol High");
        settle(&mut d);
        for name in [
            "GPT-6.1-Sol",
            "GPT-6.1-Mini",
            "GPT-6-Codex (1M context)",
            "GPT-6",
        ] {
            let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
            assert!(row.height() >= 43.5, "{name}: {row:?}");
            assert!(row.width() <= 420.5, "{name}: {row:?}");
        }
        assert!(
            !has(&d, Role::ListBoxOption, "GPT-5.5"),
            "the rest wait under More models"
        );
        // Six levels still share one row of segments, under their own label.
        let low = d.node(Role::RadioButton, "Low").bounds().unwrap();
        for level in ["Low", "Medium", "High", "Xhigh", "Max", "Ultra"] {
            let segment = d.node(Role::RadioButton, level).bounds().unwrap();
            assert!((segment.y0 - low.y0).abs() < 0.5, "{level}: {segment:?}");
        }
        // The speed tier is a switch in the picker, not one more control in the tray.
        assert!(has(&d, Role::Switch, "Fast"));
        assert!(!has(&d, Role::Button, t("composer.moreOptions")));
        save(&mut d, &format!("model-picker-{theme}"));
        // Up and Down reach the models as they reach menu items.
        d.key(Key::Down);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "GPT-6.1-Sol")
        );
        d.key(Key::Down);
        assert_eq!(
            d.ctx.accessibility().focus,
            d.id(Role::ListBoxOption, "GPT-6.1-Mini")
        );
        d.click(Role::MenuItem, t("composer.moreModels"));
        settle(&mut d);
        let older = d.node(Role::ListBoxOption, "GPT-5.5").bounds().unwrap();
        assert!(
            older.width() <= 260.5,
            "the flyout keeps its width: {older:?}"
        );
        save(&mut d, &format!("model-picker-more-{theme}"));
        d.click(Role::RadioButton, "Low");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[1].current_value, "low");
        assert!(
            has(&d, Role::ListBoxOption, "GPT-6.1-Mini"),
            "choosing an effort keeps the picker open"
        );
        d.click(Role::Switch, "Fast");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "priority");
        assert!(
            has(&d, Role::ListBoxOption, "GPT-6.1-Mini"),
            "the switch keeps the picker open"
        );
        d.click(Role::ListBoxOption, "GPT-6.1-Mini");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[0].current_value, "gpt-6.1-mini");
    }
}

#[test]
fn the_model_picker_fits_a_narrow_window() {
    let width = 380.;
    let (mut app, _commands) = fixture(false, "zh");
    picker_options(&mut app);
    let mut d = driver(app, width, 720.);
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    for name in ["GPT-6.1-Sol", "GPT-6-Codex (1M context)"] {
        let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
        assert!(
            row.x0 >= 0. && row.x1 <= f64::from(width),
            "{name}: {row:?} in a {width}-pixel window"
        );
    }
    save(&mut d, "model-picker-380");
}

#[test]
fn an_effort_without_a_model_option_keeps_its_control() {
    let (mut app, _commands) = fixture(false, "zh");
    picker_options(&mut app);
    app.product.options.remove(0);
    let mut d = driver(app, 1152., 720.);
    d.click(Role::Button, "Codex High");
    settle(&mut d);
    assert!(has(&d, Role::RadioButton, "Low"));
}

#[test]
fn an_open_conversation_offers_its_folder_and_branch_without_showing_the_path() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let (mut app, mut commands) = fixture(dark, "zh");
        let summary: arco_proto::ThreadSummary = serde_json::from_value(json!({"id":"codex:open","nativeId":"open","agentId":"codex","title":"Open","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
        app.selected = summary.id.clone();
        app.upsert(vec![summary.clone()]);
        app.product.thread = Some(summary);
        app.product.new_thread_open = false;
        let mut d = driver(app, 1152., 720.);
        rpcs(&mut commands);
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, node)| node.label().is_some_and(|label| label.contains("~/code"))),
            "the path stays out of the bar and its tooltips"
        );
        let project = d
            .node(Role::Button, t("composer.project"))
            .bounds()
            .unwrap();
        let branch = d.node(Role::Button, "main").bounds().unwrap();
        assert!((project.height() - 28.).abs() < 0.5 && (branch.y0 - project.y0).abs() < 1.);
        d.click(Role::Button, t("composer.project"));
        settle(&mut d);
        for key in [
            "files.title",
            "open.folder",
            "open.editor",
            "open.terminal",
            "open.copyPath",
        ] {
            assert!(has(&d, Role::MenuItem, t(key)), "{key}");
        }
        save(&mut d, &format!("thread-place-menu-{theme}"));
        d.click(Role::MenuItem, t("open.folder"));
        settle(&mut d);
        assert!(
            rpcs(&mut commands)
                .iter()
                .any(|(_, method, params)| *method == "workspace.openExternal"
                    && *params == json!({"cwd":CWD,"target":"folder"})),
        );
        d.click(Role::Button, "main");
        // Let the previous popup close and the branch menu finish moving before hit testing.
        let mut clock = std::time::Instant::now();
        for _ in 0..5 {
            clock += std::time::Duration::from_millis(60);
            d.ctx.input.time = Some(clock);
            d.frame();
        }
        assert!(has(&d, Role::MenuItem, t("changes.title")));
        d.click(Role::MenuItem, t("git.history"));
        settle(&mut d);
        assert!(d.app.0.workspace.open);
        assert_eq!(d.app.0.workspace.tab, "history");
    }
}

/// What an agent's adapter reports, with `danger` where safeguards are off.
fn access_options(app: &mut Conversation, modes: serde_json::Value) {
    let pick = |value: &str, name: &str| json!({"value":value,"name":name,"description":null,"group":null});
    let mut options = vec![
        json!({"id":"model","name":"Model","description":null,"category":"model",
         "currentValue":"gpt-6.1-sol","choices":[pick("gpt-6.1-sol", "GPT-6.1-Sol")]}),
        json!({"id":"effort","name":"Effort","description":null,"category":"thought_level",
         "currentValue":"high","choices":[pick("low", "low"), pick("high", "high")]}),
    ];
    options.extend(modes.as_array().unwrap().iter().cloned());
    app.product.options = serde_json::from_value(json!(options)).unwrap();
}

#[test]
fn planning_is_separate_from_access_and_speed_stays_in_the_model_picker() {
    let level = |value: &str, name: &str, danger: bool| json!({"value":value,"name":name,"description":format!("What {name} allows"),"group":null,"danger":danger});
    // A permission mode with planning among its levels, as Claude Code reports it.
    let (mut app, _commands) = fixture(false, "zh");
    access_options(
        &mut app,
        json!([
            {"id":"speed","name":"Speed","description":null,"category":"other","currentValue":"standard",
             "choices":[level("standard", "Standard", false), level("fast", "Fast", false)]},
            {"id":"mode","name":"Permission mode","description":null,"category":"mode",
             "currentValue":"bypassPermissions","choices":[
                level("default", "Default", false), level("acceptEdits", "Accept edits", false),
                level("plan", "Plan", false), level("auto", "Auto", false),
                level("bypassPermissions", "Bypass permissions", true)]},
        ]),
    );
    let mut d = driver(app, 1152., 720.);
    assert!(has(&d, Role::Button, "Bypass permissions"));
    assert!(!has(&d, Role::Button, t("composer.moreOptions")));
    d.click(Role::Button, "Bypass permissions");
    settle(&mut d);
    assert!(!has(&d, Role::ListBoxOption, "Plan"));
    for name in ["Default", "Accept edits", "Auto", "Bypass permissions"] {
        let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
        assert!(
            row.height() >= 43.5,
            "{name} keeps its line of what it allows: {row:?}"
        );
    }
    save(&mut d, "access-permission-mode");
    d.click(Role::ListBoxOption, "Accept edits");
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "acceptEdits");
    assert!(has(&d, Role::Button, "Accept edits"));
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    assert!(has(&d, Role::Switch, "Fast"));

    // A sandbox, an approval policy and a collaboration mode, as Codex reports them.
    let (mut app, _commands) = fixture(false, "zh");
    access_options(
        &mut app,
        json!([
            {"id":"serviceTier","name":"Speed","description":null,"category":"other","currentValue":"default",
             "choices":[level("default", "Standard", false), level("priority", "Fast", false),
                level("ultrafast", "Ultrafast", false)]},
            {"id":"mode","name":"Collaboration mode","description":null,"category":"mode",
             "currentValue":"default","choices":[level("plan", "Plan", false), level("default", "Default", false)]},
            {"id":"approvalPolicy","name":"Approval policy","description":null,"category":"mode",
             "currentValue":"never","choices":[level("on-request", "On request", false),
                level("never", "Never ask", true)]},
            {"id":"sandbox","name":"Sandbox","description":null,"category":"mode",
             "currentValue":"danger-full-access","choices":[level("read-only", "Read only", false),
                level("workspace-write", "Workspace", false),
                level("danger-full-access", "Full access", true)]},
        ]),
    );
    let mut d = driver(app, 1152., 720.);
    assert!(has(&d, Role::Button, "Full access"));
    for other in [
        "Never ask",
        "Default",
        "Standard",
        t("composer.moreOptions"),
    ] {
        assert!(
            !has(&d, Role::Button, other),
            "{other} is not a control of its own"
        );
    }
    d.click(Role::Button, "Full access");
    settle(&mut d);
    for name in [
        "Read only",
        "Workspace",
        "Full access",
        "On request",
        "Never ask",
    ] {
        assert!(has(&d, Role::ListBoxOption, name), "{name}");
    }
    save(&mut d, "access-sandbox-approval");
    assert_eq!(
        d.nodes()
            .iter()
            .filter(|(_, n)| n.role() == Role::Switch && n.label() == Some("Plan"))
            .count(),
        1
    );
    assert!(!has(&d, Role::ListBoxOption, "Plan"));
    d.key(Key::Escape);
    settle(&mut d);
    let label = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.role() == Role::Label && n.value() == Some("Plan"))
        .expect("The Plan label is visible even when off")
        .1;
    d.click_node(&label);
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "plan");
    assert!(has(&d, Role::Button, "Full access"));
    assert_eq!(
        d.node(Role::Switch, "Plan").toggled(),
        Some(cpui::accesskit::Toggled::True)
    );
    assert_eq!(d.app.0.product.options[4].current_value, "never");
    assert_eq!(
        d.app.0.product.options[5].current_value,
        "danger-full-access"
    );
    save(&mut d, "access-codex-plan");
    d.click(Role::Switch, "Plan");
    settle(&mut d);
    assert_eq!(d.app.0.product.options[3].current_value, "default");
    assert_eq!(d.app.0.product.options[4].current_value, "never");
    assert_eq!(
        d.app.0.product.options[5].current_value,
        "danger-full-access"
    );
    d.click(Role::Button, "GPT-6.1-Sol High");
    settle(&mut d);
    for tier in ["Standard", "Fast", "Ultrafast"] {
        assert!(has(&d, Role::RadioButton, tier), "{tier}");
    }
    save(&mut d, "access-model-speed-tiers");
}

fn shared_mode_fixture(dark: bool, value: &str) -> (Conversation, UnboundedReceiver<Command>) {
    let (mut app, commands) = fixture(dark, "zh");
    app.product.agent = "antigravity".into();
    app.product.agents[0].id = app.product.agent.clone();
    app.product.agents[0].name = "Antigravity".into();
    app.product.prefs["chatFontSize"] = json!(15.5);
    access_options(
        &mut app,
        json!([{
            "id":"mode", "name":"Mode", "category":"mode", "currentValue":value,
            "choices":[
                {"value":"default","name":"Default","description":"Ask before edits and commands, per your permission settings."},
                {"value":"accept-edits","name":"Accept edits","description":"Approve file edits in the workspace without asking. Ask before running commands."},
                {"value":"plan","name":"Plan","description":"Plan carefully before executing a task."},
                {"value":"turbo","name":"Turbo","description":"Auto-approve permission requests in default mode; questions still prompt.","danger":true}
            ]
        }]),
    );
    app.product.options[0].choices[0].name = "Gemini 4 Neon".into();
    (app, commands)
}

#[test]
fn shared_planning_mode_wraps_access_details_and_never_restores_turbo() {
    use cpui::accesskit::Toggled;
    for (dark, width) in [(false, 1024.), (true, 550.), (false, 390.)] {
        let (app, _commands) = shared_mode_fixture(dark, "default");
        let mut d = driver(app, width, 720.);
        let plan = d.node(Role::Switch, "Plan").bounds().unwrap();
        let mode = d.node(Role::Button, "Default").bounds().unwrap();
        let chip = d.node(Role::Button, "Gemini 4 Neon High").bounds().unwrap();
        assert!(
            mode.x1 <= plan.x0
                && plan.x1 <= chip.x0
                && (mode.y0 + mode.y1 - plan.y0 - plan.y1).abs() < 2.
                && (plan.y0 + plan.y1 - chip.y0 - chip.y1).abs() < 2.,
            "{width}: {mode:?} {plan:?} {chip:?}"
        );
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::False));
        save(&mut d, &format!("agy-default-{width}"));
        let send = d.node(Role::Button, t("composer.send")).bounds().unwrap();
        assert!(chip.x1 < send.x0 && send.x1 <= f64::from(width));
        d.click(Role::Button, "Default");
        settle(&mut d);
        assert!(!has(&d, Role::ListBoxOption, "Plan"));
        let mut bottom = 0.;
        for name in ["Default", "Accept edits", "Turbo"] {
            let row = d.node(Role::ListBoxOption, name).bounds().unwrap();
            assert!(
                row.x0 >= 0. && row.x1 <= width as f64 + 1. && row.y0 >= bottom - 1.,
                "{width} {name} {row:?}"
            );
            if name != "Default" {
                assert!(row.height() > 48., "wrap {name}: {row:?}");
            }
            bottom = row.y1;
        }
        save(&mut d, &format!("agy-access-{width}"));
        d.click(Role::ListBoxOption, "Turbo");
        settle(&mut d);
        assert!(has(&d, Role::Button, "Turbo"));
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "plan");
        assert!(!has(&d, Role::Button, "Turbo"));
        assert!(has(&d, Role::Button, t("settings.permissions")));
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::True));
        let on = d.node(Role::Switch, "Plan").bounds().unwrap();
        assert_eq!(on, plan, "{width}: the switch stays in place");
        save(&mut d, &format!("agy-plan-{width}"));
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "default");
        d.click(Role::Switch, "Plan");
        settle(&mut d);
        d.click(Role::Button, t("settings.permissions"));
        settle(&mut d);
        d.click(Role::ListBoxOption, "Accept edits");
        settle(&mut d);
        assert_eq!(d.app.0.product.options[2].current_value, "accept-edits");
        assert_eq!(d.node(Role::Switch, "Plan").toggled(), Some(Toggled::False));
    }
}

#[test]
fn read_only_history_replaces_cached_controls_and_starts_in_the_same_project() {
    for (dark, width) in [(false, 1024.), (true, 390.)] {
        let (mut app, mut commands) = shared_mode_fixture(dark, "default");
        let thread: arco_proto::ThreadSummary = serde_json::from_value(json!({
            "id":"antigravity:saved","nativeId":"saved","agentId":"antigravity",
            "title":"Saved","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,
            "live":false,"resumable":false,"childCount":0,"archived":false
        }))
        .unwrap();
        app.selected = thread.id.clone();
        app.product.cwd = "C:/other".into();
        app.product.thread = Some(thread);
        app.product.new_thread_open = false;
        app.drafts.insert(app.selected.clone(), "preserved".into());
        let mut d = driver(app, width, 720.);
        assert!(!has(&d, Role::Switch, "Plan"));
        assert!(!has(&d, Role::Button, "Default"));
        assert!(!has(&d, Role::Button, "Gemini 4 Neon High"));
        assert!(!has(&d, Role::MultilineTextInput, t("native.messageLabel")));
        let new = t("sidebar.newThreadIn").replace("{name}", "arco");
        let bounds = d.node(Role::Button, &new).bounds().unwrap();
        assert!(bounds.x1 <= width as f64 && bounds.y1 <= 720.);
        save(&mut d, &format!("read-only-{width}"));
        d.app.0.change_option("mode", "plan");
        assert_eq!(d.app.0.product.options[2].current_value, "default");
        d.click(Role::Button, &new);
        settle(&mut d);
        assert!(d.app.0.selected.is_empty());
        assert_eq!(d.app.0.product.cwd, CWD);
        assert_eq!(d.app.0.product.agent, "antigravity");
        assert_eq!(d.app.0.drafts["antigravity:saved"], "preserved");
        assert!(
            !rpcs(&mut commands)
                .iter()
                .any(|(_, method, _)| *method == "threads.setOption")
        );
    }
}

#[test]
fn planning_changes_only_one_option_on_a_live_thread_and_reverts_on_rejection() {
    let (mut app, mut commands) = shared_mode_fixture(false, "accept-edits");
    let thread:arco_proto::ThreadSummary=serde_json::from_value(json!({"id":"antigravity:open","nativeId":"open","agentId":"antigravity","title":"Open","cwd":CWD,"source":"cli","status":"idle","updatedAt":0,"live":true,"resumable":true,"childCount":0,"archived":false})).unwrap();
    app.selected = thread.id.clone();
    app.upsert(vec![thread.clone()]);
    app.product.thread = Some(thread);
    app.product.new_thread_open = false;
    let mut d = driver(app, 1024., 720.);
    rpcs(&mut commands);
    d.click(Role::Switch, "Plan");
    settle(&mut d);
    let edits = rpcs(&mut commands);
    let [(id, "threads.setOption", params)] = edits.as_slice() else {
        panic!("unexpected requests: {edits:?}")
    };
    assert_eq!(
        params,
        &json!({"threadId":"antigravity:open","optionId":"mode","value":"plan"})
    );
    d.app
        .0
        .reject_reply(*id, "unsupported".into(), "Mode unavailable".into());
    settle(&mut d);
    assert!(has(&d, Role::Button, "Accept edits"));
    assert_eq!(
        d.node(Role::Switch, "Plan").toggled(),
        Some(cpui::accesskit::Toggled::False)
    );
}
