use super::*;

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
    // The Rust icon's orange sits in the 22 pixels before the name.
    let frame = target.snapshot();
    let scale = 1.25;
    let orange = (((name.x0 - 22.) * scale) as usize..(name.x0 * scale) as usize)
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
                kind: ItemKind::UserMessage {
                    content: vec![ContentBlock::Text {
                        text: question.into(),
                    }],
                },
            });
            if gallery_messages(&mut c, answer, example) {
                return;
            }
            save_gallery(example, c, dark);
        }
    }
}

fn gallery_settings(c: &mut Conversation) {
    c.product.connected = true;
    c.product.agent = "codex".into();
    let (backend, _commands) = crate::backend::Backend::recording();
    c.backend = Some(backend);
    let mut projects = vec![];
    let mut summaries = vec![];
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
        let time = 1_796_000_000_000i64 - (i as i64) * 10000;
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
                {"id":"model","name":"Model","description":null,"category":"model","currentValue":"gpt-5.4","choices":[{"value":"gpt-5.4","name":"GPT-5.4","description":null,"group":null}]},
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
                    "+            return true;",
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
        c.workspace.review =
            json!({"rows":rows,"path":"src/search.rs","additions":5,"deletions":1});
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
        810.,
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
