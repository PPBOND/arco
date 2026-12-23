//! A conversation while its agent works, with the kinds of steps a real turn has. Each
//! conversation that runs has one mark that moves in the sidebar and one in the conversation.
use super::*;
use arco_proto::{Project, ThreadStatus};

const HERE: &str = "C:/fixture/workspace";

fn thread(id: &str, title: &str, cwd: &str, status: &str, ago: i64) -> ThreadSummary {
    let now = crate::wall_time::now_ms();
    serde_json::from_value(
        json!({"id":id,"nativeId":id,"agentId":"codex","title":title,"cwd":cwd,
        "source":"arco","status":status,"updatedAt":now - ago * 60_000,"live":status != "idle",
        "resumable":true,"childCount":0,"archived":false}),
    )
    .unwrap()
}

fn project(path: &str, count: u32) -> Project {
    let now = crate::wall_time::now_ms();
    Project {
        path: path.into(),
        name: path.rsplit('/').next().unwrap().into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: count,
        root_thread_count: count,
        last_activity_at: Some(now),
        last_root_activity_at: Some(now),
    }
}

fn put(app: &mut Conversation, ordinal: u64, turn: &str, kind: serde_json::Value) {
    let now = crate::wall_time::now_ms();
    let mut item = json!({"id":format!("item-{ordinal}"),"ordinal":ordinal,"turnId":turn,
        "ts":now - 92_000 + ordinal as i64 * 1000});
    item.as_object_mut()
        .unwrap()
        .extend(kind.as_object().unwrap().clone());
    app.set_item(serde_json::from_value(item).unwrap());
}

fn step(kind: &str, title: &str, status: &str, content: serde_json::Value) -> serde_json::Value {
    json!({"type":"tool_call","callId":title,"kind":kind,"name":kind,"title":title,"status":status,
        "content":content,"locations":[],"childThreadIds":[]})
}

fn said(text: &str, streaming: bool) -> serde_json::Value {
    json!({"type":"agent_message","text":text,"streaming":streaming})
}

fn finished_turn(app: &mut Conversation) {
    put(
        app,
        10,
        "one",
        json!({"type":"user_message","content":[{"type":"text",
        "text":"导入经常卡在一半，重新打开后还要从头来。先帮我看看是哪里的问题。"}]}),
    );
    put(
        app,
        11,
        "one",
        json!({"type":"reasoning","text":"**梳理导入流程**\n\n先找到写入进度的位置。","streaming":false}),
    );
    put(
        app,
        12,
        "one",
        step("search", "import_state", "completed", json!([])),
    );
    put(
        app,
        13,
        "one",
        step("read", "src/importer/run.rs", "completed", json!([])),
    );
    put(
        app,
        14,
        "one",
        step(
            "execute",
            "cargo test -p importer",
            "completed",
            json!([{"type":"terminal","command":"cargo test -p importer","output":"ok","exitCode":0}]),
        ),
    );
    put(
        app,
        15,
        "one",
        said(
            "## 原因\n\n进度只存在内存里，窗口关闭后就丢了。`run.rs` 每处理完一批才更新计数，但从不写盘。\n\n- **第一批之前**关闭：重新开始没有影响\n- **处理到一半**关闭：已经写入的行会重复导入\n\n```rust\nfn finish(&mut self, batch: Batch) -> Result<()> {\n    self.done += batch.len(); // 只改内存\n    Ok(())\n}\n```\n\n| 情况 | 现在 | 改后 |\n| --- | --- | --- |\n| 关闭窗口 | 从头开始 | 从上次的批次继续 |\n| 源文件变了 | 无提示 | 提示重新导入 |",
            false,
        ),
    );
    put(
        app,
        16,
        "one",
        json!({"type":"turn_end","stopReason":"end_turn","durationMs":48_000,"usage":null}),
    );
}

fn running_turn(app: &mut Conversation) {
    put(
        app,
        20,
        "two",
        json!({"type":"user_message","content":[{"type":"text",
        "text":"就按这个改，补上测试。"}]}),
    );
    put(
        app,
        21,
        "two",
        said("我先把进度写进数据库，再补一条中断后恢复的测试。", false),
    );
    put(
        app,
        22,
        "two",
        step(
            "edit",
            "src/importer/run.rs",
            "completed",
            json!([{"type":"diff",
        "path":"C:/fixture/workspace/src/importer/run.rs","oldText":"a\nb\n","newText":"a\nc\nd\n"}]),
        ),
    );
    put(
        app,
        23,
        "two",
        step("read", "src/importer/store.rs", "completed", json!([])),
    );
    put(
        app,
        24,
        "two",
        json!({"type":"reasoning","text":"**检查恢复时的边界**\n\n批次号要在事务里一起提交。","streaming":false}),
    );
    put(
        app,
        25,
        "two",
        step(
            "execute",
            "cargo test -p importer resume",
            "in_progress",
            json!([{"type":"terminal","command":"cargo test -p importer resume","output":""}]),
        ),
    );
}

/// The running conversation, listed under 进行中 and in its project, beside others that are not.
fn at_work(theme: &str) -> Fixture {
    let mut app = fixture();
    let c = &mut app.0;
    c.timeline = Default::default();
    c.product.prefs["theme"] = json!(theme);
    c.product.connected = true;
    c.snapshot_ready = true;
    let open = ThreadSummary {
        id: "codex:fixture".into(),
        ..thread("codex:fixture", "导入中断后可以继续", HERE, "running", 0)
    };
    c.catalog.clear();
    c.product.catalogue.ids.clear();
    c.product.catalogue.projects = vec![project(HERE, 4), project("C:/fixture/website", 2)];
    c.upsert(vec![
        open.clone(),
        thread("codex:two", "整理发布说明", HERE, "idle", 42),
        thread("codex:three", "升级依赖并跑一遍测试", HERE, "idle", 180),
        thread("codex:four", "为什么启动要三秒", HERE, "idle", 1500),
        thread(
            "codex:five",
            "首页在手机上溢出",
            "C:/fixture/website",
            "idle",
            300,
        ),
        thread(
            "codex:six",
            "换掉旧的图表库",
            "C:/fixture/website",
            "idle",
            4000,
        ),
    ]);
    c.product.thread = Some(open);
    c.product.prefs["projectExpanded"] = json!({HERE:true,"C:/fixture/website":true});
    c.product.sidebar.dirty = true;
    finished_turn(c);
    running_turn(c);
    app
}

const SCALE: f32 = 1.5;

struct Scene {
    app: Fixture,
    context: Context,
    target: Offscreen,
}

impl Scene {
    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.context.frame(&mut self.target, &mut self.app);
        }
    }
}

fn draw(app: Fixture, width: f32, height: f32, name: &str) -> Scene {
    let fonts = assets::fonts(&app.0.product.prefs);
    let mut scene = Scene {
        app,
        target: Offscreen::with_fonts(width, height, SCALE, &fonts).unwrap(),
        context: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
    };
    scene.frames(6);
    save(&scene.target, name);
    scene
}

/// The other states of the same conversation, for a look at the whole surface.
#[test]
fn snapshot_at_work_states() {
    let app = at_work("dark");
    draw(app, 1180., 800., "at-work-dark");
    let mut app = at_work("light");
    app.0.timeline.projection.toggle(22);
    put(
        &mut app.0,
        26,
        "two",
        said(
            "测试里先写入三批，再模拟窗口关闭。恢复时应该从第四批开始，而不是从头",
            true,
        ),
    );
    draw(app, 1180., 900., "at-work-open-steps");
    let mut app = at_work("dark");
    let thought = "**核对恢复时的边界**\n\n批次号和进度要一起提交";
    put(
        &mut app.0,
        26,
        "two",
        json!({"type":"reasoning","text":thought,"streaming":true}),
    );
    draw(app, 1180., 700., "at-work-thinking");
    for (name, text) in [
        (
            "prose",
            "改好了，**三处改动** 都在 `src/importer/run.rs` 里：\n\n- 进度和批次 **一起提",
        ),
        (
            "code",
            "改好了，核心是这一段：\n\n```rust\nfn finish(&mut self, batch: Batch) -> Result<()> {\n    let tx = self.db.begin()?;\n    tx.save(self.done + batch.le",
        ),
        (
            "table",
            "对比如下：\n\n| 情况 | 现在 | 改后 |\n| --- | --- | --- |\n| 关闭窗口 | 从头开始 | 从上次的批次继续 |\n| 源文件变了 | **无提",
        ),
    ] {
        let mut app = at_work("light");
        app.0.timeline = Default::default();
        running_turn(&mut app.0);
        put(&mut app.0, 26, "two", said("", true));
        for piece in text.split_inclusive(' ') {
            app.0.timeline.delta("item-26", piece);
        }
        draw(app, 1180., 700., &format!("at-work-{name}"));
    }
    let mut app = at_work("light");
    let c = &mut app.0;
    rest(c);
    c.timeline = Default::default();
    finished_turn(c);
    draw(app, 1180., 900., "at-rest-turn");
    let mut app = at_work("light");
    let c = &mut app.0;
    c.timeline = Default::default();
    finished_turn(c);
    c.product.prefs["theme"] = json!("dark");
    draw(app, 1180., 900., "at-rest-turn-dark");
}

/// How many marks move, in the sidebar and in the conversation: the places where two frames 480 ms
/// apart differ.
fn moving(scene: &mut Scene) -> (usize, usize) {
    // Nothing lights up under the pointer.
    scene.context.input.pointer = None;
    scene.frames(2);
    let start = std::time::Instant::now();
    let mut frame = |after: u64| {
        let input = &mut scene.context.input;
        input.time = Some(start + std::time::Duration::from_millis(after));
        scene.context.frame(&mut scene.target, &mut scene.app);
        scene.target.snapshot().pixels.to_vec()
    };
    // A scrollbar that was in use has gone by then.
    frame(2000);
    let (first, second) = (frame(3000), frame(3480));
    let width = scene.target.snapshot().width as usize;
    // The width of the sidebar, at the zoom Arco starts with.
    let split = (256. * 1.1 * SCALE) as usize;
    let count = |columns: std::ops::Range<usize>| {
        let changed = |y: usize| {
            let row = y * width;
            first[row + columns.start..row + columns.end]
                != second[row + columns.start..row + columns.end]
        };
        let rows: Vec<usize> = (0..first.len() / width).filter(|y| changed(*y)).collect();
        // The dots of one mark are close. Two marks are at least half a row apart.
        rows.iter()
            .zip(rows.iter().skip(1))
            .filter(|(a, b)| *b - *a > 14)
            .count()
            + usize::from(!rows.is_empty())
    };
    // The list's scrollbar comes and goes at the edge.
    (count(0..split - 18), count(split..width))
}

#[test]
fn a_running_conversation_has_one_moving_mark_in_the_sidebar_and_one_beside_its_composer() {
    for theme in ["light", "dark"] {
        let mut scene = draw(at_work(theme), 1180., 800., &format!("at-work-{theme}"));
        assert_eq!(moving(&mut scene), (1, 1), "{theme}");
    }
    let mut app = at_work("light");
    rest(&mut app.0);
    let mut scene = draw(app, 1180., 800., "at-rest");
    assert_eq!(moving(&mut scene), (0, 0));
}

/// The turn has ended.
fn rest(app: &mut Conversation) {
    app.product.thread.as_mut().unwrap().status = ThreadStatus::Idle;
    app.catalog[0].status = ThreadStatus::Idle;
    app.product.sidebar.dirty = true;
}

/// The step under way shows once, in the line above the composer. That line opens it.
#[test]
fn the_step_under_way_leaves_the_timeline_and_opens_from_its_line() {
    let shown = |scene: &Scene| {
        let nodes = scene.context.accessibility().nodes;
        nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()).map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let mut scene = draw(at_work("light"), 1180., 800., "at-work-line");
    let before = shown(&scene);
    let named = |texts: &[String]| {
        let named = texts.iter().filter(|text| text.contains("cargo test"));
        named.count()
    };
    assert_eq!(named(&before), 1, "{before:?}");
    let done = "已完成 3 步 · 读取 store.rs · 修改 run.rs (+2 −1)";
    assert!(before.iter().any(|text| text == done), "{before:?}");

    let nodes = scene.context.accessibility().nodes;
    let row = nodes
        .iter()
        .find(|(_, node)| node.label() == Some("正在运行 cargo test"));
    let at = row.unwrap().1.bounds().unwrap();
    scene.context.input.pointer = Some((at.x0 as f32 + 40., (at.y0 + at.y1) as f32 / 2.));
    (scene.context.input.pressed, scene.context.input.down) = (true, true);
    scene.frames(1);
    (scene.context.input.released, scene.context.input.down) = (true, false);
    scene.frames(4);
    save(&scene.target, "at-work-step-open");
    let c = &mut scene.app.0;
    assert!(c.timeline.projection.visible(25));
    assert!(c.product.tools.disclosures["item-25"].expanded);

    // Done and folded, it joins the words of its group.
    let start = c.timeline.projection.summarized(22).start;
    c.timeline.projection.toggle(start);
    let output = json!([{"type":"terminal","command":"cargo test -p importer resume",
        "output":"ok","exitCode":0}]);
    let command = "cargo test -p importer resume";
    put(c, 25, "two", step("execute", command, "completed", output));
    scene.frames(2);
    let after = shown(&scene);
    let done = after.iter().any(|text| text.ends_with("运行 cargo test"));
    assert!(
        done && after.iter().any(|text| text == "处理中"),
        "{after:?}"
    );
}

fn child(id: &str, title: &str, status: &str) -> ThreadSummary {
    let mut thread = thread(id, title, HERE, status, 0);
    thread.agent_id = "antigravity".into();
    thread.parent = serde_json::from_value(json!({"threadId":"codex:fixture","callId":"call",
        "confidence":"exact","delegated":true}))
    .unwrap();
    thread
}

fn start_child(app: &mut Conversation) {
    let mut call = step("agent", "核对文案", "in_progress", json!([]));
    call["name"] = json!("arco_start_child");
    call["callId"] = json!("call");
    call["childThreadIds"] = json!(["antigravity:child"]);
    put(app, 27, "two", call);
    app.catalog[0].child_count = 1;
    app.product.thread.as_mut().unwrap().child_count = 1;
    app.upsert(vec![child("antigravity:child", "核对文案", "running")]);
}

#[test]
fn a_child_that_runs_moves_only_where_its_parent_does_not() {
    let mut app = at_work("light");
    start_child(&mut app.0);
    let mut scene = draw(app, 1180., 800., "at-work-child");
    assert_eq!(moving(&mut scene), (1, 1));

    // The parent has ended its turn, and the card above the composer stands for the child.
    rest(&mut scene.app.0);
    let mut scene = draw(scene.app, 1180., 800., "at-rest-child");
    assert_eq!(moving(&mut scene), (1, 1));

    // Opened, the parent leaves the mark to the row of the child itself.
    let sidebar = &mut scene.app.0.product.sidebar;
    sidebar.children_open.insert("codex:fixture".into());
    sidebar.dirty = true;
    let mut scene = draw(scene.app, 1180., 800., "at-rest-child-open");
    assert_eq!(moving(&mut scene), (1, 1));
}

#[test]
fn a_folded_project_and_a_scrolled_list_keep_the_one_mark_in_view() {
    let mut app = at_work("light");
    app.0.product.prefs["projectExpanded"][HERE] = json!(false);
    app.0.product.sidebar.dirty = true;
    let mut scene = draw(app, 1180., 800., "at-work-folded");
    assert_eq!(moving(&mut scene).0, 1);

    // A session listed among many others, with the active ones scrolled out of view.
    let mut app = at_work("light");
    let more: Vec<_> = (0..60)
        .map(|n| {
            thread(
                &format!("codex:more-{n}"),
                "另一个会话",
                HERE,
                "idle",
                5 + n,
            )
        })
        .collect();
    app.0.upsert(more);
    app.0.product.sidebar.expanded.insert(HERE.into());
    app.0.product.sidebar.dirty = true;
    let mut scene = draw(app, 1180., 420., "at-work-many");
    assert_eq!(moving(&mut scene).0, 1);
    scene.context.input.pointer = Some((120., 300.));
    scene.context.input.scroll = 70.;
    scene.frames(3);
    save(&scene.target, "at-work-scrolled");
    assert_eq!(moving(&mut scene).0, 1, "the row in the project takes over");
    scene.context.input.pointer = Some((120., 300.));
    scene.context.input.scroll = 400.;
    scene.frames(3);
    save(&scene.target, "at-work-scrolled-far");
    assert_eq!(moving(&mut scene).0, 0, "none of its rows is in view");
}
