use super::*;

#[test]
fn build_output_links_reveal_without_launching_and_have_a_file_menu() {
    use crate::{
        backend::{Backend, Command},
        test_driver::{Driver, center},
    };
    use cpui::accesskit::Role;
    for dark in [false, true] {
        let mut app = fixture();
        app.0.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        app.0.product.prefs["chatFontSize"] = json!(16.);
        app.0.product.connected = true;
        app.0.product.host.app_info = Some(arco_proto::rpc::AppInfo {
            version: String::new(),
            protocol_version: 0,
            platform: "windows".into(),
            hostname: String::new(),
            home_dir: "C:/fixture".into(),
            data_dir: "C:/fixture/.arco".into(),
            remote_client: false,
            full_access: true,
            content_connections: false,
            relay_actions_v1: false,
        });
        let (backend, mut requests) = Backend::recording();
        app.0.backend = Some(backend);
        app.0.timeline = Default::default();
        app.0.timeline.set(Item { id:"output".into(), ordinal:1, turn_id:None, ts:None,
            kind: ItemKind::AgentMessage { streaming:false,text: "### 二、新版编译产物\n\n| 平台 | 下载 |\n|---|---|\n| Windows x64 | [便携版 ZIP](target/Arco%20x64.zip) |\n| Android ARM64 | [测试签名 APK](dist/android/test.APK) |\n| Linux 中继 | [arco-relay](target/release/arco-relay) |\n| Web | [Web 客户端](dist/web.zip) |\n| Android 原生共享库 | [ARM64 SO](dist/android/libarco.so) |".into() }
        });
        let mut d = Driver {
            r: Offscreen::with_fonts(980., 740., 1.25, &assets::fonts(&app.0.product.prefs))
                .unwrap(),
            ctx: Context::new(assets::theme(&app.0.product.prefs, dark)),
            app,
        };
        for _ in 0..7 {
            d.frame();
        }
        let mode = if dark { "dark" } else { "light" };
        save(&d.r, &format!("outputs-{mode}"));
        for label in [
            "便携版 ZIP",
            "测试签名 APK",
            "arco-relay",
            "Web 客户端",
            "ARM64 SO",
        ] {
            let bounds = d.node(Role::Link, label).bounds().unwrap();
            assert!(bounds.height() < 32., "{label} wrapped: {bounds:?}");
        }
        let mut external = || {
            while let Ok(command) = requests.try_recv() {
                if let Command::Rpc(_, "workspace.openExternal", params) = command {
                    return Some(params);
                }
            }
            None
        };
        d.click(Role::Link, "便携版 ZIP");
        assert_eq!(
            external().unwrap(),
            json!({"cwd":"C:/fixture/workspace","target":"folder","path":"target/Arco x64.zip"})
        );
        assert!(!d.app.0.workspace.open);
        d.app.0.timeline.set(Item {
            id: "home".into(),
            ordinal: 2,
            turn_id: None,
            ts: None,
            kind: ItemKind::AgentMessage {
                streaming: false,
                text: "[主目录产物](~/out/Arco.zip)".into(),
            },
        });
        for _ in 0..4 {
            d.frame();
        }
        d.click(Role::Link, "主目录产物");
        let home = external().unwrap();
        assert_eq!(
            home["path"].as_str().unwrap().replace('\\', "/"),
            "C:/fixture/out/Arco.zip"
        );
        if cfg!(windows) {
            assert_eq!(home["cwd"], "");
        }
        d.ctx.input.pointer = Some(center(&d.node(Role::Link, "测试签名 APK")));
        d.ctx.input.secondary = true;
        for _ in 0..12 {
            d.frame();
        }
        save(&d.r, &format!("outputs-menu-{mode}"));
        assert!(external().is_none());
        let reveal = if cfg!(windows) {
            "在资源管理器中显示"
        } else {
            assets::t("open.reveal")
        };
        d.node(Role::MenuItem, reveal);
        d.node(Role::MenuItem, assets::t("open.copyFilePath"));
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, n)| n.label() == Some(assets::t("open.folder")))
        );
        d.click(Role::MenuItem, reveal);
        assert_eq!(
            external().unwrap(),
            json!({"cwd":"C:/fixture/workspace","target":"folder","path":"dist/android/test.APK"})
        );
        d.frame();
        d.app
            .0
            .product
            .host
            .app_info
            .as_mut()
            .unwrap()
            .remote_client = true;
        let click = center(&d.node(Role::Link, "ARM64 SO"));
        d.ctx.input.pointer = Some(click);
        d.ctx.input.secondary = true;
        for _ in 0..12 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("remote-outputs-{mode}"));
        let download_button = center(&d.node(Role::MenuItem, "下载到本机"));
        let (dialog, picker) = d
            .click_at(download_button)
            .file_dialog
            .expect("save on this computer");
        assert_eq!(picker.file_name.as_deref(), Some("libarco.so"));
        assert!(external().is_none());
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("saved.so");
        d.ctx.input.file_dialog = Some((dialog, vec![dest.clone()]));
        d.frame();
        let mut served = 0;
        // Offscreen frames can finish before the worker flushes and publishes the file.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while d.app.0.download.is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "download stalled after {served} chunks"
            );
            while let Ok(cmd) = requests.try_recv() {
                if let Command::Rpc(id, "workspace.downloadFile", params) = cmd {
                    assert_eq!(params["path"], "dist/android/libarco.so");
                    assert_eq!(params["offset"], served * 3);
                    assert!(!params.to_string().contains("saved.so"));
                    if served > 0 {
                        assert_eq!(params["snapshot"], "fixture");
                        d.frame();
                        d.frame();
                        assert!(
                            !d.nodes()
                                .iter()
                                .any(|(_, node)| node.role() == Role::Dialog)
                        );
                        let field = assets::t("native.messageLabel");
                        d.click(Role::MultilineTextInput, field);
                        d.type_text("下载期间继续编辑");
                        d.frame();
                        assert_eq!(
                            d.node(Role::MultilineTextInput, field).value(),
                            Some("下载期间继续编辑")
                        );
                        let hide = d
                            .node(Role::Button, assets::t("download.hide"))
                            .bounds()
                            .unwrap();
                        assert!(
                            hide.y1 < f64::from(d.app.0.composer_bounds.unwrap().y),
                            "{hide:?}"
                        );
                        save(&d.r, &format!("download-progress-{mode}"));
                    }
                    d.app.0.receive_reply(
                        id,
                        json!({"snapshot":"fixture","offset":served * 3,"sizeBytes":6,
                        "base64":if served == 0 {"YWJj"} else {"ZGVm"}}),
                    );
                    served += 1;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            d.frame();
        }
        assert_eq!(served, 2);
        assert_eq!(std::fs::read(&dest).unwrap(), b"abcdef");
        for _ in 0..3 {
            d.frame();
        }
        save(&d.r, &format!("download-saved-{mode}"));
        let action = format!("{} · saved.so", crate::file_links::reveal_label());
        let card = d.node(Role::Button, &action).bounds().unwrap();
        assert!(card.x0 > 440. && card.y0 > 380., "{card:?}");
        assert!(
            card.y1 < f64::from(d.app.0.composer_bounds.unwrap().y),
            "{card:?}"
        );
        if dark {
            // A moved file exercises local lookup without opening Explorer in a test.
            std::fs::remove_file(&dest).unwrap();
            d.click(Role::Button, &action);
            let failed = format!("{} · {action}", assets::t("download.revealFailed"));
            while !d.nodes().iter().any(|(_, n)| n.label() == Some(&failed)) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no local error on the card"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
                d.frame();
            }
            assert!(
                !std::iter::from_fn(|| requests.try_recv().ok())
                    .any(|cmd| matches!(cmd, Command::Rpc(_, "workspace.openExternal", _)))
            );
        }
        d.click(Role::Button, assets::t("download.dismiss"));
        d.frame();
        assert!(d.app.0.saved_download.is_none());
    }
}

#[test]
fn narrow_markdown_sheet_keeps_the_download_menu_and_cancel_button_interactive() {
    use crate::test_driver::{Driver, center};
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.product.connected = true;
    app.0.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        version: String::new(),
        protocol_version: 0,
        platform: "linux".into(),
        hostname: "remote".into(),
        home_dir: "/home/demo".into(),
        data_dir: "/home/demo/.arco".into(),
        remote_client: true,
        full_access: true,
        content_connections: false,
        relay_actions_v1: false,
    });
    app.0.workspace.tab = "files".into();
    app.0.workspace.cwd = "/home/demo".into();
    app.0.workspace.open = true;
    app.0.read_file("README.md".into());
    let id = app.0.product.next;
    app.0.receive_reply(
        id,
        json!(arco_proto::rpc::WorkspaceFileResult {
            path: "README.md".into(),
            resolved_path: "/home/demo/README.md".into(),
            size_bytes: 30,
            review: None,
            content: arco_proto::rpc::FilePreviewContent::Text {
                text: "[Download ZIP](~/out/App.zip)".into(),
                language: Some("markdown".into()),
                truncated: false,
            },
        }),
    );
    let mut d = Driver::with_size(app, 680., 720.);
    for _ in 0..10 {
        d.frame();
    }
    d.ctx.input.pointer = Some(center(&d.node(Role::Link, "Download ZIP")));
    d.ctx.input.secondary = true;
    for _ in 0..10 {
        d.frame();
    }
    let menu = center(&d.node(Role::MenuItem, "下载到本机"));
    let (dialog, _) = d.click_at(menu).file_dialog.expect("menu above sheet");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("App.zip");
    d.ctx.input.file_dialog = Some((dialog, vec![path.clone()]));
    for _ in 0..10 {
        d.frame();
    }
    save(&d.r, "narrow-download");
    d.click(Role::Button, assets::t("common.cancel"));
    assert!(d.app.0.download.is_none());
    assert!(!path.exists());
}

#[test]
fn inline_windows_file_in_a_reply_opens_markdown_in_the_viewer() {
    use crate::{
        backend::{Backend, Command},
        test_driver::Driver,
    };
    use cpui::accesskit::Role;
    let mut app = fixture();
    app.0.product.connected = true;
    let (backend, mut requests) = Backend::recording();
    app.0.backend = Some(backend);
    app.0.timeline = Default::default();
    let path = r"C:\Users\example\Desktop\project\doc\client_detailed_design.md";
    app.0.timeline.set(Item {
        id: "document".into(),
        ordinal: 1,
        turn_id: None,
        ts: None,
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: format!("文件在 `{path}`（约 980 行，Markdown）。"),
        },
    });
    let mut d = Driver::with_size(app, 1152., 720.);
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "inline-file-link");
    d.click(Role::Link, path);
    let mut reads = vec![];
    while let Ok(request) = requests.try_recv() {
        match request {
            Command::Rpc(id, "workspace.readFile", params) => reads.push((id, params)),
            Command::Rpc(_, "workspace.openExternal", _) => panic!("expected an in-app preview"),
            _ => {}
        }
    }
    let [(id, params)] = reads.as_slice() else {
        panic!("expected one read: {reads:?}")
    };
    assert_eq!(params["path"], path);
    d.app.0.receive_reply(*id,json!({
        "path":path,"resolvedPath":path,"sizeBytes":16,
        "content":{"kind":"text","language":"markdown","text":"# Client design\n","truncated":false}
    }));
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.0.workspace.open && d.app.0.workspace.markdown_open());
    save(&d.r, "inline-file-preview");
}

#[test]
fn file_links_show_their_type_icon_name_and_lines() {
    use cpui::accesskit::Role;
    let mut app = fixture();
    let text = "See [apps/windows-cpui/src/chat.rs](apps/windows-cpui/src/chat.rs#L24-L27) and [the manifest](Cargo.toml).";
    app.0.timeline.set(Item {
        id: "answer".into(),
        ordinal: 3,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: text.into(),
        },
    });
    let (context, target) = render(&mut app, 1152., 720.);
    let tree = context.accessibility();
    let link = |label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Link && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label}"))
    };
    let name = link("chat.rs");
    assert!(
        !tree.nodes.iter().any(|(_, n)| n
            .label()
            .is_some_and(|label| label.contains("apps/windows-cpui"))),
        "a path label shows only the file's name"
    );
    link("the manifest");
    // CPUI includes the leading icon in the link's hit rectangle.
    let frame = target.snapshot();
    let scale = 1.25 * f64::from(context.zoom());
    let orange = ((name.x0 * scale) as usize..((name.x0 + 22.) * scale) as usize)
        .flat_map(|x| ((name.y0 * scale) as usize..(name.y1 * scale) as usize).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let pixel = frame.pixels[y * frame.width as usize + x];
            let (r, g, b) = ((pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255);
            r > 200 && g > 80 && g < 150 && b < 110
        })
        .count();
    assert!(orange > 20, "the Rust icon shows before the name: {orange}");
    save(&target, "file-links");
}

// Reproducible public documentation captures. The example uses no user files or accounts.
#[test]
#[ignore = "documentation captures"]
fn windows_readme_gallery() {
    for dark in [false, true] {
        for example in ["atlas", "review", "diff", "appearance", "agents", "remote"] {
            let mut c = Conversation::default();
            c.product.prefs = json!({"language":"zh","theme":if dark {"dark"} else {"light"},"themeId":"default","chatFontSize":14.0,"projectExpanded":{"C:/demo/Atlas":true,"C:/demo/Beacon":true,"C:/demo/Orchid":true}});
            c.product.settings = serde_json::to_value(Settings::default()).unwrap();
            c.product.ready = true;
            gallery_settings(&mut c);
            let (question, answer) = if example == "diff" {
                (
                    "检查一下这次改动，快速输入时还会显示过期的结果吗？",
                    "## 已修复搜索结果错位\n\n现在输入内容只会查询索引。结果返回时，还会核对查询序号。\n\n```rust\nif response.id != self.latest_query {\n    return;\n}\n```\n\n### 回归测试\n\n| 场景 | 预期结果 |\n| --- | --- |\n| 请求乱序返回 | 只显示最后一次结果 |\n| 快速清空输入 | 恢复完整列表 |\n| 搜索时重命名 | 移除旧路径 |\n\n右侧的 `src/search.rs` 包含这两处修改。",
                )
            } else if example == "atlas" {
                (
                    "搜索框每输入一个字就卡一下。能不能让它只在文件变化时更新索引？",
                    "## 把索引更新移出输入事件\n\n找到了。现在每次输入都会重新遍历目录。把这两件事拆开后，**输入时只查已有索引**，文件变化时再更新对应的记录。\n\n```rust\nfn search(index: &Index, query: &str) -> Vec<PathBuf> {\n    let prefix = query.trim().to_lowercase();\n    index.by_prefix(&prefix).take(50).collect()\n}\n```\n\n### 哪些地方会变\n\n- **打开项目**　先显示上次的结果，在后台核对新增和删除的文件。\n- **连续输入**　只保留最新的查询，旧请求返回时不覆盖当前列表。\n- **重命名文件**　移除旧路径，再写入新路径。\n\n建议先补一个回归测试，模拟输入到一半时文件被重命名的情况。",
                )
            } else {
                (
                    "帮我复查这次搜索优化，重点看有没有漏掉的边界情况。",
                    "## 还有一个并发问题\n\n旧查询比新查询晚返回时，结果列表会跳回之前的内容。建议给每次查询分配一个递增的序号。\n\n| 场景 | 预期行为 | 检查结果 |\n| --- | --- | --- |\n| 清空搜索框 | 显示全部文件 | 通过 |\n| 重命名文件 | 移除旧路径 | 通过 |\n| 连续输入 | 保留最后一次结果 | 需要修复 |\n\n在结果写回界面之前，加上下面这条判断。\n\n```rust\nif response.id != self.latest_query {\n    return;\n}\n```\n\n这样即使旧请求晚到，也不会把刚显示的结果替换掉。",
                )
            };
            c.timeline.set(Item {
                id: "question".into(),
                ordinal: 1,
                ts: None,
                turn_id: Some("a".into()),
                kind: ItemKind::user(vec![ContentBlock::Text {
                    text: question.into(),
                }]),
            });
            if gallery_messages(&mut c, answer, example) {
                return;
            }
            save_gallery(example, c, dark);
        }
    }
}

pub(super) fn gallery_settings(c: &mut Conversation) {
    c.product.connected = true;
    c.product.agent = "codex".into();
    let (backend, _commands) = crate::backend::Backend::recording();
    c.backend = Some(backend);
    let mut projects = vec![];
    let mut summaries = vec![];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    for (i, (name, titles)) in [
        (
            "Atlas",
            ["让文件搜索更快", "目录索引的增量更新", "大文件的预览策略"],
        ),
        (
            "Beacon",
            ["整理 API 变更说明", "排查请求超时", "为缓存补充测试"],
        ),
        (
            "Orchid",
            ["深色模式的色彩层次", "检查键盘导航", "统一图标尺寸"],
        ),
    ]
    .iter()
    .enumerate()
    {
        let path = format!("C:/demo/{name}");
        let time = now - (i as i64) * 60_000;
        projects.push(arco_proto::Project {
            path: path.clone(),
            name: name.to_string(),
            exists: true,
            pinned: false,
            hidden: false,
            added: true,
            thread_count: 3,
            root_thread_count: 3,
            last_activity_at: Some(time),
            last_root_activity_at: Some(time),
        });
        for (j, title) in titles.iter().enumerate() {
            let agent = ["codex", "claude", "gemini"][(i + j) % 3];
            let id = format!("{agent}:demo-{i}-{j}");
            let thread:ThreadSummary=serde_json::from_value(json!({"id":id,"nativeId":format!("demo-{i}-{j}"),"agentId":agent,"title":title,"cwd":path,"source":"cli","status":"idle","updatedAt":time-j as i64,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap();
            summaries.push(thread);
        }
    }
    c.replace_projects(projects);
    c.selected = summaries[0].id.clone();
    c.product.thread = Some(summaries[0].clone());
    c.upsert(summaries);
    c.product.options = serde_json::from_value(json!([
                {"id":"model","name":"Model","description":null,"category":"model","currentValue":"gpt-6.3-astra","choices":[{"value":"gpt-6.3-astra","name":"GPT-6.3 Astra","description":null,"group":null}]},
                {"id":"reasoning_effort","name":"Reasoning effort","description":null,"category":"thought_level","currentValue":"high","choices":[{"value":"high","name":"high","description":null,"group":null}]}
            ])).unwrap();
}

fn gallery_messages(c: &mut Conversation, answer: &str, example: &str) -> bool {
    c.timeline.set(Item {
        id: "answer".into(),
        ordinal: 2,
        ts: None,
        turn_id: Some("a".into()),
        kind: ItemKind::AgentMessage {
            text: answer.into(),
            streaming: false,
        },
    });
    if example == "diff" {
        c.workspace.cwd = "C:/demo/Atlas".into();
        c.workspace.status = json!({"isRepo":true,"root":"C:/demo/Atlas","branch":"feat/search","dirty":true,"files":[
                    {"path":"src/search.rs","status":"modified","additions":5,"deletions":1},
                    {"path":"src/index.rs","status":"modified","additions":12,"deletions":4},
                    {"path":"tests/search.rs","status":"modified","additions":24,"deletions":0}]});
        c.workspace_files_status();
        c.workspace.open = true;
        c.workspace.tab = "changes".into();
        c.workspace.path = "src/search.rs".into();
        c.workspace.detail = crate::workspace::Detail::WorktreeReview;
        let mut old = 37;
        let mut new = 37;
        let rows: Vec<_> = [
                    " impl SearchView {",
                    "     fn on_input(&mut self, query: String) {",
                    "         self.query = query;",
                    "-        self.scan_directory();",
                    "+        self.latest_query += 1;",
                    "+        self.index.find(&self.query, self.latest_query);",
                    "     }",
                    " ",
                    "     fn on_result(&mut self, response: Response) {",
                    "+        if response.id != self.latest_query {",
                    "+            return;",
                    "+        }",
                    "         self.results = response.items;",
                    "         self.refresh();",
                    "     }",
                    " }",
                ].into_iter().map(|line| {
                    let kind=match &line[..1] {"+"=>"added","-"=>"removed",_=>"context"};
                    let row=json!({"kind":kind,"text":&line[1..],"oldLine":(kind!="added").then_some(old),"newLine":(kind!="removed").then_some(new)});
                    if kind!="added"{old+=1;}
                    if kind!="removed"{new+=1;}
                    row
                }).collect();
        c.workspace
            .set_review(json!({"rows":rows,"path":"src/search.rs","additions":5,"deletions":1}));
    }
    false
}

fn save_gallery(example: &str, mut c: Conversation, dark: bool) {
    if matches!(example, "appearance" | "agents" | "remote") {
        c.product.settings_page = Some(example.into());
    }
    c.snapshot_ready = true;
    let fonts = assets::fonts(&c.product.prefs);
    let mut target = Offscreen::with_fonts(
        if example == "diff" { 1560. } else { 1240. },
        if matches!(example, "atlas" | "diff") {
            920.
        } else {
            860.
        },
        1.25,
        &fonts,
    )
    .unwrap();
    let mut context = Context::new(Theme {
        motion: 0.,
        ..assets::theme(&c.product.prefs, dark)
    });
    let mut app = Fixture(c);
    for _ in 0..8 {
        context.frame(&mut target, &mut app);
    }
    save(
        &target,
        &format!("{}-{}", example, if dark { "dark" } else { "light" }),
    );
}

/// Use the real turn-diff and annotation controls with an isolated sample project.
#[test]
#[ignore = "documentation captures"]
fn readme_turn_review() {
    use cpui::accesskit::Role;
    let mut c = Conversation::default();
    c.product.ready = true;
    c.product.prefs = json!({"language":"zh","theme":"light","themeId":"default","projectExpanded":{"C:/demo/Atlas":true,"C:/demo/Beacon":true,"C:/demo/Orchid":true}});
    c.product.settings = serde_json::to_value(Settings::default()).unwrap();
    gallery_settings(&mut c);
    c.snapshot_ready = true;
    let message = |ordinal: u64, kind| Item {
        id: format!("demo-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: Some("search".into()),
        kind,
    };
    c.timeline.set(message(
        1,
        ItemKind::user(vec![ContentBlock::Text {
            text: "把目录扫描移出输入事件，再检查一下异步结果会不会乱序。".into(),
        }]),
    ));
    for (i,(path,patch)) in [
        ("src/search.rs","@@ -37,10 +37,14 @@\n impl SearchView {\n     fn on_input(&mut self, query: String) {\n         self.query = query;\n-        self.scan_directory();\n+        self.latest_query += 1;\n+        self.index.find(&self.query, self.latest_query);\n     }\n \n     fn on_result(&mut self, response: Response) {\n+        if response.id != self.latest_query {\n+            return;\n+        }\n         self.results = response.items;\n     }\n }\n"),
        ("src/index.rs","@@ -24 +24,2 @@\n-    scan(root);\n+    watch(root);\n+    rebuild_index(root);\n"),
        ("tests/search.rs","@@ -0,0 +1,4 @@\n+#[test]\n+fn ignore_old_results() {\n+    assert_latest_query_wins();\n+}\n")
    ].into_iter().enumerate() {
        let mut call:arco_proto::ToolCall = serde_json::from_value(json!({
            "callId":path,"kind":"edit","title":path,"status":"completed","content":[],"locations":[],"childThreadIds":[]
        })).unwrap();
        call.content.push(arco_proto::ToolContent::Diff{path:path.into(),old_text:None,new_text:None,unified:Some(patch.into())});
        c.timeline.set(message(i as u64+2,ItemKind::ToolCall(call)));
    }
    c.timeline.set(message(5,ItemKind::AgentMessage{text:"## 搜索时不再扫描目录\n\n输入变化时只查询索引，目录变化时再更新索引。\n\n### 处理乱序结果\n\n每次查询都有独立的序号。只有返回的序号等于 `latest_query`，才会更新列表。\n\n已补充回归测试，覆盖连续输入时旧请求晚于新请求返回的情况。".into(),streaming:false}));
    c.timeline.set(message(
        6,
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            duration_ms: Some(38000),
            usage: None,
        },
    ));
    let mut d = crate::test_driver::Driver::with_size(Fixture(c), 1580., 940.);
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "turn-files");
    d.click(Role::Button, "src/search.rs");
    for _ in 0..5 {
        d.frame();
    }
    save(&d.r, "turn-open");
    d.click(Role::Button, "45");
    d.frame();
    d.type_text("再加一个用例，验证清空输入后旧结果不会重新出现。");
    d.ctx.input.pointer = None;
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.0.workspace.note.contains("清空输入"));
    save(&d.r, "turn-comment");
}
