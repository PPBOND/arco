//! What a conversation and its child sessions show of each other.
use super::at_work::{HERE, Scene, click, draw, put, rows, said, several, step};
use super::*;
use serde_json::Value;

type Commands = tokio::sync::mpsc::UnboundedReceiver<crate::Command>;

const DATA: &str = "C:/Users/fixture/.arco";
const WORKTREE: &str = "C:/Users/fixture/.arco/worktrees/3f2a/workspace";

/// A session that the open conversation started, and when.
fn child(name: &str, agent: &str, title: &str, status: &str, at: i64) -> ThreadSummary {
    let now = crate::wall_time::now_ms();
    let id = [agent, ":", name].concat();
    let end = match status {
        "idle" => json!({"stopReason":"end_turn","endedAt":at}),
        "error" => json!({"stopReason":"error","endedAt":at}),
        _ => Value::Null,
    };
    let mut child: ThreadSummary = serde_json::from_value(json!({
        "id":id,"nativeId":name,"agentId":agent,"title":title,"cwd":HERE,
        "source":"arco","status":status,"createdAt":at,"updatedAt":now - at * 60_000,"live":true,
        "resumable":true,"childCount":0,"archived":false,"lastTurn":end,
        "parent":{"threadId":"codex:fixture","callId":name,"confidence":"exact","delegated":true}}))
    .unwrap();
    child.unseen_failure_id = (status == "error").then(|| "turn".into());
    child
}

fn news(children: Value, text: &str) -> Value {
    json!({"type":"user_message","content":[{"type":"text","text":text}],
        "from":{"type":"arco","children":children}})
}

/// The places of what a screen reader calls so, from the top on.
fn places(scene: &Scene, name: &str) -> Vec<cpui::accesskit::Rect> {
    let nodes = scene.context.accessibility().nodes.into_iter();
    let buttons = nodes.filter(|(_, node)| node.role() == cpui::accesskit::Role::Button);
    let named = buttons.filter(|(_, node)| node.label() == Some(name));
    let mut places: Vec<_> = named.filter_map(|(_, node)| node.bounds()).collect();
    places.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    places
}

fn middle(at: &cpui::accesskit::Rect) -> (f32, f32) {
    (((at.x0 + at.x1) / 2.) as f32, ((at.y0 + at.y1) / 2.) as f32)
}

fn commands(scene: &mut Scene) -> Commands {
    let (backend, commands) = crate::backend::Backend::recording();
    scene.app.0.backend = Some(backend);
    scene.app.0.product.connected = true;
    commands
}

fn asked(commands: &mut Commands) -> Vec<Value> {
    let mut asked = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let crate::Command::Rpc(_, method, params) = command
            && matches!(method, "threads.update" | "threads.interrupt")
        {
            asked.push(json!([method, params]));
        }
    }
    asked
}

/// The parent, told of its children twice: of one while it works, and of several afterwards.
fn told(theme: &str) -> Fixture {
    let mut app = several(theme);
    let children = [
        child("check", "antigravity", "核对文案", "idle", 1),
        child("tests", "claude", "补全测试", "idle", 2),
        child("notes", "pi", "整理更新说明", "idle", 3),
    ];
    app.0.upsert(children.to_vec());
    let one = json!([{"threadId":"antigravity:check","turn":1,"result":"ended"}]);
    put(&mut app.0, 40, "two", news(one, "Arco：子会话"));
    put(
        &mut app.0,
        41,
        "two",
        step("read", "src/import.rs", "completed", json!([])),
    );
    put(
        &mut app.0,
        42,
        "two",
        said("文案没有问题，我接着等另外两个。", false),
    );
    let end = json!({"type":"turn_end","stopReason":"end_turn","durationMs":92_000,"usage":null});
    put(&mut app.0, 43, "two", end);
    let rest = json!([
        {"threadId":"claude:tests","turn":2,"result":"stopped"},
        {"threadId":"pi:notes","turn":1,"result":"failed"},
        {"threadId":"starting:1a2b","result":"failed"},
    ]);
    let text = "Arco：3 个子会话有了结果。用 arco_read_child 逐个读取：\n- 「补全测试」（claude:tests）第 2 轮被停止了，结果可能不完整\n- 「整理更新说明」（pi:notes）第 1 轮失败了\n- 「检查大仓库的构建」（starting:1a2b）这一轮失败了";
    put(&mut app.0, 50, "three", news(rest, text));
    put(
        &mut app.0,
        51,
        "three",
        said("两个没有做完，我先看它们留下了什么。", false),
    );
    app
}

#[test]
fn news_of_children_names_each_one_and_leads_there() {
    let mut scene = draw(told("light"), 1180., 900., "news-light");
    let mut texts = String::new();
    for (_, node) in scene.context.accessibility().nodes {
        texts.extend(node.value().into_iter().chain(node.label()));
        texts.push('\n');
    }
    // The words are for the agent.
    assert!(!texts.contains("arco_read_child"), "{texts}");
    assert!(texts.contains("检查大仓库的构建"), "{texts}");
    // There is no session behind the one that never started.
    assert!(places(&scene, "检查大仓库的构建").is_empty());
    let beside = |scene: &Scene, name: &str| {
        let places = places(scene, name).into_iter();
        places.filter(|at| at.x0 > 340.).collect::<Vec<_>>()
    };
    let rows = ["核对文案", "补全测试", "整理更新说明"].map(|name| beside(&scene, name));
    assert_eq!(rows.each_ref().map(Vec::len), [1, 1, 1]);
    // They stand at the side of the answers, and what the user wrote at the other one.
    assert!(rows.iter().all(|at| at[0].x0 < 420.));
    let (tests, notes) = (&rows[1][0], &rows[2][0]);
    assert!(tests.y1 <= notes.y0 + 0.5 && (tests.x1 - notes.x1).abs() < 0.5);
    click(&mut scene, middle(notes));
    assert_eq!(scene.app.0.selected, "pi:notes");
    draw(told("dark"), 1180., 900., "news-dark");
    let mut narrow = told("light");
    narrow.0.product.prefs["sidebarCollapsed"] = json!(true);
    let mut long = child(
        "check",
        "antigravity",
        "逐条核对界面文案，把前后不一致的地方列成表格，等我确认以后再逐个修改并补上测试",
        "idle",
        1,
    );
    long.updated_at += 1;
    narrow.0.upsert(vec![long]);
    draw(narrow, 480., 900., "news-narrow");
}

#[test]
fn a_child_says_who_wrote_to_it_and_where_it_works() {
    let open = |theme: &str| {
        let mut app = several(theme);
        app.0.product.host.app_info = Some(
            serde_json::from_value(json!({"version":"1","protocolVersion":1,"dataDir":DATA,
                "homeDir":"C:/Users/fixture","platform":"windows","hostname":"fixture",
                "remoteClient":false,"fullAccess":true}))
            .unwrap(),
        );
        let mut parent = app.0.product.thread.clone().unwrap();
        parent.title = "把导入做成可以继续的".into();
        let mut own = child("check", "claude", "核对文案", "running", 1);
        own.cwd = Some(WORKTREE.into());
        app.0.upsert(vec![parent, own.clone()]);
        app.0.selected = own.id.clone();
        app.0.product.thread = Some(own);
        app.0.timeline = Default::default();
        let parent = json!({"type":"parent","threadId":"codex:fixture"});
        let words = |text: &str| json!([{"type":"text","text":text}]);
        let task = "逐条核对界面文案，把前后不一致的地方列成表格。\n\n只看 `apps/web/src/i18n`，不要改代码。";
        put(
            &mut app.0,
            1,
            "one",
            json!({"type":"user_message","content":words(task),"from":parent}),
        );
        put(
            &mut app.0,
            2,
            "one",
            said("找到三处不一致，正在列表格。", false),
        );
        put(
            &mut app.0,
            3,
            "one",
            json!({"type":"user_message","content":words("顺便看一下繁体")}),
        );
        put(&mut app.0, 4, "one", said("好，也会看繁体。", false));
        app
    };
    let mut scene = draw(open("light"), 1180., 860., "child-from-parent-light");
    let badge = [assets::t("worktree.badge"), " 3f2a"].concat();
    assert_eq!(places(&scene, &badge).len(), 1, "the folder that it has");
    let named = places(&scene, "把导入做成可以继续的");
    let above: Vec<_> = named
        .iter()
        .filter(|at| at.x0 > 340. && at.y0 > 48.)
        .collect();
    assert_eq!(above.len(), 1, "the parent stands above its words");
    let at = middle(above[0]);
    click(&mut scene, at);
    assert_eq!(scene.app.0.selected, "codex:fixture");
    draw(open("dark"), 1180., 860., "child-from-parent-dark");
    let mut shared = open("light");
    shared.0.product.thread.as_mut().unwrap().cwd = Some(HERE.into());
    let scene = draw(shared, 1180., 860., "child-in-the-folder-of-its-parent");
    assert!(places(&scene, &badge).is_empty());
}

#[test]
fn a_child_opens_with_its_parents_task_above_folded_commands() {
    let task = "检查导入中断后能否继续。\n列出失败的批次和原因。";
    let prompt = json!({"id":"task","ordinal":0,"turnId":"one","type":"user_message",
        "from":{"type":"parent","threadId":"codex:fixture"},"content":[{"type":"text","text":task}]});
    let mut items = vec![prompt];
    for n in 1..=6 {
        let status = if n == 3 { "failed" } else { "completed" };
        let mut command = step("execute", &format!("check-batch {n}"), status, json!([]));
        command["id"] = json!(format!("command-{n}"));
        command["ordinal"] = json!(n);
        command["turnId"] = json!("one");
        items.push(command);
    }
    // The drawer keeps the last step separate until the turn ends.
    for (drawer, status, shot) in [
        (false, "running", "child-task-sidebar"),
        (true, "idle", "child-task-drawer"),
    ] {
        let mut app = several("light");
        let parent = app.0.product.thread.as_ref().unwrap().title.clone();
        let own = child("batches", "codex", "批次核对", status, 1);
        app.0.upsert(vec![own.clone()]);
        let sidebar = &mut app.0.product.sidebar;
        sidebar.children_open.insert("codex:fixture".into());
        let mut scene = draw(app, 1440., 860., &format!("{shot}-before"));
        let page = json!({"thread":own,"seq":7,"items":items,"hasMore":false,
            "options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()});
        if drawer {
            let app = &mut scene.app.0;
            app.open_child(own.id, None);
            app.receive_reply(app.product.next, page);
        } else {
            let at = rows(&scene, &own.title)[0];
            click(&mut scene, at);
            let app = &mut scene.app.0;
            assert_eq!(app.selected, own.id);
            let open = serde_json::from_value(page).unwrap();
            app.update_model(Update::opened(app.generation, open));
        }
        scene.app.0.finish_history_for_test();
        scene.frames(4);
        save(&scene.target, shot);
        let nodes = scene.context.accessibility().nodes;
        let source = nodes.iter().find(|(_, node)| {
            node.label() == Some(parent.as_str())
                && node.description() == Some(assets::t("thread.openParent"))
        });
        let body = nodes.iter().find(|(_, node)| node.value() == Some(task));
        let group = nodes.iter().find(|(_, node)| {
            node.label()
                .is_some_and(|s| s.contains("失败 1 次") && s.contains("运行 6 条命令"))
        });
        let source = source.expect("parent label").1.bounds().unwrap();
        let body = body.expect("complete task").1.bounds().unwrap();
        let group = &group.expect("six commands with one failure").1;
        assert_eq!(group.is_expanded(), Some(false));
        let summary = group.bounds().unwrap();
        assert!(source.y1 <= body.y0 && body.y1 <= summary.y0, "{shot}");
    }
}

/// The panel beside the conversation starts there.
const PANEL: f64 = 800.;

#[test]
fn all_children_stand_in_a_list_that_can_put_them_away() {
    let mut asks = child("asks", "pi", "选择迁移方案", "awaiting_input", 5);
    asks.cwd = Some(WORKTREE.into());
    let mut old = child("old", "codex", "最早的检查", "idle", 1);
    old.archived = true;
    let mut older = child("older", "claude", "旧的调研", "idle", 2);
    older.archived = true;
    let children = vec![
        child("done", "antigravity", "核对文案", "idle", 1),
        child("works", "claude", "补全测试", "running", 2),
        old,
        child("failed", "codex", "整理更新说明", "error", 4),
        asks,
        older,
    ];
    let open = |theme: &str| {
        let mut app = several(theme);
        app.0.product.connected = true;
        app.0.open_children("codex:fixture".into());
        app.0.upsert(children.clone());
        app
    };
    let mut scene = draw(open("light"), 1440., 800., "children-list-light");
    let titles = |scene: &Scene| {
        let names = [
            "选择迁移方案",
            "整理更新说明",
            "补全测试",
            "核对文案",
            "最早的检查",
            "旧的调研",
        ];
        let mut found: Vec<_> = names
            .iter()
            .filter_map(|name| {
                let rows = places(scene, name).into_iter();
                rows.filter(|at| at.x0 > PANEL)
                    .map(|at| (at.y0 as i64, *name))
                    .next()
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
    };
    let first = ["选择迁移方案", "整理更新说明", "补全测试", "核对文案"];
    assert_eq!(titles(&scene), first);
    let mut sent = commands(&mut scene);
    let press = |scene: &mut Scene, label: &str| {
        let places = places(scene, label);
        let at = places.iter().rfind(|at| at.x0 > PANEL).unwrap();
        click(scene, middle(at));
    };
    press(&mut scene, assets::t("thread.archive"));
    press(&mut scene, assets::t("item.stopChild"));
    assert_eq!(
        asked(&mut sent),
        [
            json!(["threads.update", {"threadId":"antigravity:done","archived":true}]),
            json!(["threads.interrupt", {"threadId":"claude:works"}]),
        ]
    );
    press(&mut scene, &[assets::t("sidebar.archived"), " 2"].concat());
    save(&scene.target, "children-list-archived");
    let all = [&first[..], &["最早的检查", "旧的调研"]].concat();
    assert_eq!(titles(&scene), all);
    press(&mut scene, assets::t("thread.unarchive"));
    let back = json!(["threads.update", {"threadId":"claude:older","archived":false}]);
    assert_eq!(asked(&mut sent), [back]);
    // The list keeps that open when the user comes back from one of them.
    press(&mut scene, "核对文案");
    scene.app.0.open_children("codex:fixture".into());
    scene.app.0.upsert(children.clone());
    scene.frames(4);
    assert_eq!(titles(&scene).len(), 6);
    draw(open("dark"), 1440., 800., "children-list-dark");
}

#[test]
fn the_user_sets_the_limits_of_child_sessions() {
    for (theme, name) in [
        ("light", "child-limits-light"),
        ("dark", "child-limits-dark"),
    ] {
        let mut app = several(theme);
        app.0.product.settings_page = Some("threads".into());
        app.0.product.settings["childLimits"] = json!({"working":4,"wakes":20,"open":0});
        let mut scene = draw(app, 1180., 900., name);
        let field = |scene: &Scene, key: &'static str| {
            let nodes = scene.context.accessibility().nodes.into_iter();
            let label = assets::t(key);
            let mut fields = nodes.filter(|(_, node)| {
                node.label() == Some(label) && node.role() == cpui::accesskit::Role::SpinButton
            });
            let (_, node) = fields.next().unwrap_or_else(|| panic!("{label}"));
            (node.bounds().unwrap(), node.numeric_value())
        };
        let keys = [
            "settings.childWorking",
            "settings.childWakes",
            "settings.childOpen",
        ];
        let values = keys.map(|key| field(&scene, key).1);
        assert_eq!(values, [Some(4.), Some(20.), Some(0.)]);
        let (backend, mut sent) = crate::backend::Backend::recording();
        scene.app.0.backend = Some(backend);
        let (at, _) = field(&scene, keys[0]);
        // The buttons stand behind the field, and the last one counts up.
        click(
            &mut scene,
            ((at.x1 + 50.) as f32, ((at.y0 + at.y1) / 2.) as f32),
        );
        let mut patches = Vec::new();
        while let Ok(command) = sent.try_recv() {
            if let crate::Command::Rpc(_, "settings.update", params) = command {
                patches.push(params);
            }
        }
        let limits = json!({"working":5,"wakes":20,"open":0});
        assert_eq!(patches, [json!({"patch":{"childLimits":limits}})]);
    }
}
