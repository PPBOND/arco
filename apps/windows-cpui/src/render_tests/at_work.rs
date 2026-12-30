//! A conversation while its agent works, with the kinds of steps a real turn has. Each
//! conversation that runs has one mark that moves in the sidebar and one in the conversation.
use super::*;
use arco_proto::{Project, ThreadStatus};

pub(super) const HERE: &str = "C:/fixture/workspace";

pub(super) fn thread(id: &str, title: &str, cwd: &str, status: &str, ago: i64) -> ThreadSummary {
    let now = crate::wall_time::now_ms();
    serde_json::from_value(
        json!({"id":id,"nativeId":id,"agentId":"codex","title":title,"cwd":cwd,
        "source":"arco","status":status,"updatedAt":now - ago * 60_000,"live":status != "idle",
        "resumable":true,"childCount":0,"archived":false}),
    )
    .unwrap()
}

pub(super) fn project(path: &str, count: u32) -> Project {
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

pub(super) fn put(app: &mut Conversation, ordinal: u64, turn: &str, kind: serde_json::Value) {
    let now = crate::wall_time::now_ms();
    let mut item = json!({"id":format!("item-{ordinal}"),"ordinal":ordinal,"turnId":turn,
        "ts":now - 92_000 + ordinal as i64 * 1000});
    item.as_object_mut()
        .unwrap()
        .extend(kind.as_object().unwrap().clone());
    app.set_item(serde_json::from_value(item).unwrap());
}

pub(super) fn step(
    kind: &str,
    title: &str,
    status: &str,
    content: serde_json::Value,
) -> serde_json::Value {
    json!({"type":"tool_call","callId":title,"kind":kind,"name":kind,"title":title,"status":status,
        "content":content,"locations":[],"childThreadIds":[]})
}

pub(super) fn said(text: &str, streaming: bool) -> serde_json::Value {
    json!({"type":"agent_message","text":text,"streaming":streaming})
}

pub(super) fn finished_turn(app: &mut Conversation) {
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

pub(super) fn running_turn(app: &mut Conversation) {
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

/// The running conversation in its project, beside others that do not run.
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

/// Conversations in three projects beside the open one: at work, waiting for the user, failed and
/// finished while nobody looked.
pub(super) fn several(theme: &str) -> Fixture {
    const SITE: &str = "C:/fixture/website";
    const OPS: &str = "C:/fixture/ops";
    let mut app = at_work(theme);
    let c = &mut app.0;
    c.product.catalogue.projects = vec![project(HERE, 29), project(SITE, 3), project(OPS, 3)];
    c.catalog[0].child_count = 2;
    c.product.thread.as_mut().unwrap().child_count = 2;
    let mut asks = thread("claude:asks", "清理旧的导入记录", HERE, "awaiting_input", 3);
    asks.agent_id = "claude".into();
    let mut failed = thread("codex:failed", "夜间同步脚本报错", OPS, "error", 12);
    failed.unseen_failure_id = Some("turn".into());
    let mut works = thread("claude:works", "把图片迁移到新目录", SITE, "running", 1);
    works.agent_id = "claude".into();
    c.upsert(vec![
        asks,
        failed,
        works,
        thread("codex:done", "补全导出接口的测试", OPS, "idle", 6),
        thread("codex:quiet", "日志轮转怎么配置", OPS, "idle", 2900),
    ]);
    c.product.prefs["unreadCompleted"] = json!({"codex:done":true});
    c.product.prefs["projectExpanded"] = json!({HERE:true,SITE:true,OPS:true});
    c.product.prefs["sidebarWidth"] = json!(300);
    c.product.sidebar.dirty = true;
    app
}

/// What works turns in its own row, and only there. What needs the user stands above the projects.
#[test]
fn several_conversations_have_one_row_and_one_mark_each() {
    for theme in ["light", "dark"] {
        let name = ["sidebar-several-", theme].concat();
        let mut scene = draw(several(theme), 1180., 860., &name);
        for title in [
            "导入中断后可以继续",
            "把图片迁移到新目录",
            "清理旧的导入记录",
            "夜间同步脚本报错",
            "补全导出接口的测试",
        ] {
            assert_eq!(rows(&scene, title).len(), 1, "{title}");
        }
        assert_eq!(moving(&mut scene), (2, 1), "{theme}");
    }
}

/// Where to click in the sidebar for what has this name.
pub(super) fn rows(scene: &Scene, name: &str) -> Vec<(f32, f32)> {
    let nodes = scene.context.accessibility().nodes.into_iter();
    let named = nodes.filter(|(_, node)| {
        node.label() == Some(name) && node.role() != cpui::accesskit::Role::Label
    });
    let places = named.filter_map(|(_, node)| node.bounds());
    let places = places.filter(|at| at.x1 < 340.);
    let place = |at: cpui::accesskit::Rect| {
        let x = at.x0 + (at.width() / 2.).min(60.);
        (x as f32, ((at.y0 + at.y1) / 2.) as f32)
    };
    places.map(place).collect()
}

pub(super) fn click(scene: &mut Scene, at: (f32, f32)) {
    scene.context.input.pointer = Some(at);
    (scene.context.input.pressed, scene.context.input.down) = (true, true);
    scene.frames(1);
    (scene.context.input.released, scene.context.input.down) = (true, false);
    scene.frames(3);
}

/// The row stays where it was clicked. All that finished can be read at once.
#[test]
fn what_is_opened_above_the_projects_stays_under_the_pointer() {
    let mut app = several("light");
    app.0.product.host.visible = true;
    let mut scene = draw(app, 1180., 860., "sidebar-several");
    let finished = "补全导出接口的测试";
    let read_all = assets::t("sidebar.readAll");
    let at = rows(&scene, finished)[0];
    click(&mut scene, at);
    assert_eq!(scene.app.0.selected, "codex:done");
    assert_eq!(rows(&scene, finished), [at]);
    save(&scene.target, "sidebar-several-opened");

    // Another one is open, so the first is back in its project.
    let next = rows(&scene, "首页在手机上溢出")[0];
    click(&mut scene, next);
    assert_eq!(scene.app.0.selected, "codex:five");
    assert!(rows(&scene, finished)[0].1 > at.1 + 100.);
    assert!(rows(&scene, read_all).is_empty());

    // One of them works again. Its answer is for later.
    let c = &mut scene.app.0;
    c.product.prefs["unreadCompleted"] = json!({"codex:done":true,"claude:works":true});
    c.product.sidebar.dirty = true;
    scene.frames(2);
    let button = rows(&scene, read_all)[0];
    click(&mut scene, button);
    assert!(rows(&scene, read_all).is_empty());
    assert_eq!(rows(&scene, finished).len(), 1);
    let unread = &scene.app.0.product.prefs["unreadCompleted"];
    assert_eq!(*unread, json!({"claude:works":true}));
}

/// A conversation can finish while the user is about to click. The rows move, and the click must
/// not open what has slid under the pointer.
#[test]
fn a_click_does_not_open_a_row_that_has_just_moved_there() {
    let mut app = several("light");
    app.0.product.prefs["unreadCompleted"] = json!({});
    let mut scene = draw(app, 1180., 860., "sidebar-several-before-a-move");
    let aimed = rows(&scene, "升级依赖并跑一遍测试")[0];
    let c = &mut scene.app.0;
    c.product.prefs["unreadCompleted"] = json!({"codex:done":true});
    c.product.sidebar.dirty = true;
    scene.frames(2);
    let there = rows(&scene, "导入中断后可以继续")[0];
    assert!((there.1 - aimed.1).abs() < 60., "the rows have moved");
    let open = scene.app.0.selected.clone();
    scene.app.0.selected = "codex:five".into();
    let rename = assets::t("thread.rename");
    let menu = |scene: &mut Scene| {
        scene.context.input.pointer = Some(there);
        scene.context.input.secondary = true;
        scene.frames(3);
        rows(scene, rename).len()
    };
    assert_eq!(menu(&mut scene), 0, "no menu for another row");
    click(&mut scene, there);
    assert_eq!(scene.app.0.selected, "codex:five", "nothing opens");
    scene.app.0.product.sidebar.places.settle();
    assert_eq!(menu(&mut scene), 1);
    scene.context.input.keys.push(cpui::Key::Escape);
    scene.frames(3);
    scene.app.0.product.sidebar.places.settle();
    click(&mut scene, there);
    assert_eq!(scene.app.0.selected, open);

    // What the user moves is no surprise: here the first click removes the rows above the second.
    let c = &mut scene.app.0;
    c.product.prefs["unreadCompleted"] = json!({"codex:done":true,"codex:two":true});
    c.product.sidebar.dirty = true;
    scene.frames(2);
    scene.app.0.product.sidebar.places.settle();
    let button = rows(&scene, assets::t("sidebar.readAll"))[0];
    click(&mut scene, button);
    let next = rows(&scene, "首页在手机上溢出")[0];
    click(&mut scene, next);
    assert_eq!(scene.app.0.selected, "codex:five");
}

const SCALE: f32 = 1.5;

pub(super) struct Scene {
    pub app: Fixture,
    pub context: Context,
    pub target: Offscreen,
}

impl Scene {
    pub fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.context.frame(&mut self.target, &mut self.app);
        }
    }
}

pub(super) fn draw(app: Fixture, width: f32, height: f32, name: &str) -> Scene {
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

#[test]
fn expanded_thought_and_command_share_the_run_timeline() {
    let mut app = at_work("light");
    let c = &mut app.0;
    let output = "PowerShell exit code: 0\nTest #1: import ................. Passed  0.04 sec\nTest #2: resume ................. Passed  0.03 sec\n\n100% tests passed, 0 tests failed out of 2";
    let mut command = step(
        "execute",
        "PowerShell 7",
        "completed",
        json!([{"type":"text","text":output}]),
    );
    command["input"] = json!({"command":"ctest -R 'import|resume' --output-on-failure"});
    put(c, 25, "two", command);
    put(
        c,
        26,
        "two",
        said("两项测试均已通过，正在检查恢复后的批次号。", true),
    );
    c.timeline.projection.toggle(22);
    c.timeline.thoughts.get_mut("item-24").unwrap().open();
    c.product
        .tools
        .disclosures
        .entry("item-25".into())
        .or_default()
        .expanded = true;
    let scene = draw(app, 1140., 990., "expanded-run");
    let nodes = scene.context.accessibility().nodes;
    for expected in ["批次号要在事务里一起提交。", "100% tests passed"] {
        assert!(
            nodes
                .iter()
                .any(|(_, n)| n.value().is_some_and(|s| s.contains(expected))
                    || n.label().is_some_and(|s| s.contains(expected))),
            "{expected}"
        );
    }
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

const WRITTEN: &str = r#"# 导入恢复方案

进度只存在内存里，窗口关闭后就丢了。[run.rs](C:/fixture/workspace/src/importer/run.rs:42) 每处理完一批才更新 `self.done`，但从不写盘，参考 [SQLite 事务](https://sqlite.org/lang_transaction.html)。

## 要改的地方

1. 把**批次号和进度**放进同一个事务
2. 启动时读取 `import_state`，从下一批继续
3. 源文件变了就提示重新导入

### 检查清单

- [x] 复现问题
- [ ] 补上中断后恢复的测试
- 其他注意事项
  - 旧数据没有批次号
  - 失败时保留 `*.part` 文件

> 事务里只做写入，读取放在外面。
> 这样大文件导入时不会一直占着锁。

```rust
fn finish(&mut self, batch: Batch) -> Result<()> {
    let tx = self.db.begin()?; // 一起提交
    tx.save(self.done + batch.len())?;
    Ok(())
}
```

| 情况 | 现在 | 改后 |
| --- | --- | ---: |
| 关闭窗口 | 从头开始 | 从上次的批次继续 |
| 源文件变了 | 无提示 | 提示重新导入 |
| 磁盘写满 | 卡住 | **停下并说明原因** |

---

改完以后跑一遍 `cargo test -p importer`，就可以合并了。"#;

/// Everything a reply can be written with, in the themes that differ most.
#[test]
fn snapshot_a_written_reply() {
    for (theme, id, name) in [
        ("light", "default", "written-light"),
        ("dark", "default", "written-dark"),
        ("light", "paper", "written-paper"),
        ("dark", "iris", "written-iris"),
    ] {
        let mut app = at_work(theme);
        let c = &mut app.0;
        rest(c);
        c.product.prefs["themeId"] = json!(id);
        c.timeline = Default::default();
        let question = "导入经常卡在一半，重新打开后还要从头来。\n先看看 `run.rs`，给我一个方案。";
        let content = json!([{"type":"text","text":question}]);
        put(
            c,
            10,
            "one",
            json!({"type":"user_message","content":content}),
        );
        put(
            c,
            11,
            "one",
            step("search", "import_state", "completed", json!([])),
        );
        put(
            c,
            12,
            "one",
            step("read", "src/importer/run.rs", "completed", json!([])),
        );
        let diff = json!([{"type":"diff","path":"C:/fixture/workspace/src/importer/run.rs",
            "oldText":"a\nb\n","newText":"a\nc\nd\n"}]);
        put(
            c,
            13,
            "one",
            step("edit", "src/importer/run.rs", "completed", diff),
        );
        let output = json!([{"type":"terminal","command":"cargo test","output":"ok","exitCode":0}]);
        put(
            c,
            14,
            "one",
            step("execute", "cargo test -p importer", "completed", output),
        );
        put(c, 15, "one", said(WRITTEN, false));
        let end =
            json!({"type":"turn_end","stopReason":"end_turn","durationMs":48_000,"usage":null});
        put(c, 16, "one", end);
        draw(app, 1180., 1560., name);
    }
}

/// How many marks move, in the sidebar and in the conversation: the places where two frames 480 ms
/// apart differ.
pub(super) fn moving(scene: &mut Scene) -> (usize, usize) {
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
    let sidebar = &scene.app.0.product.prefs["sidebarWidth"];
    let split = (sidebar.as_f64().unwrap_or(256.) as f32 * 1.1 * SCALE) as usize;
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

/// Codex has answered, and a Stop hook of the user holds back the end of the turn. Everything looks
/// as it will then, apart from the words that say what still runs, and Stop stays at hand.
#[test]
fn an_answer_looks_complete_while_a_hook_of_the_user_still_runs() {
    let tell = |app: &mut Conversation, runs: Option<&str>| {
        let mut thread = app.product.thread.clone().unwrap();
        thread.after_answer = runs.map(str::to_owned);
        app.upsert(vec![thread]);
    };
    let texts = |scene: &Scene| {
        let nodes = scene.context.accessibility().nodes;
        let text = |(_, node): &(_, cpui::accesskit::Node)| {
            node.label().or(node.value()).map(str::to_owned)
        };
        nodes.iter().filter_map(text).collect::<Vec<_>>()
    };
    let count = |texts: &[String], wanted: &str| texts.iter().filter(|t| *t == wanted).count();
    for theme in ["light", "dark"] {
        // A command that the agent left behind can go on as well.
        let mut app = at_work(theme);
        put(&mut app.0, 26, "two", said("改好了，正在等", true));
        tell(&mut app.0, Some("Stop hook"));
        let mut scene = draw(app, 1180., 800., &format!("answered-early-{theme}"));
        // The answer of the turn before is not the one that this is about.
        assert_eq!(count(&texts(&scene), "已完成"), 0);

        let answer = "改好了，三处改动都在 `run.rs` 里，恢复的测试也通过了。";
        put(&mut scene.app.0, 26, "two", said(answer, false));
        scene.frames(3);
        save(&scene.target, &format!("answered-hook-{theme}"));
        let now = texts(&scene);
        for wanted in ["已完成", "正在运行 Stop hook", "停止", "加入队列"] {
            assert_eq!(count(&now, wanted), 1, "{wanted}: {now:?}");
        }
        assert_eq!(count(&now, "处理中"), 0, "{now:?}");
        assert_eq!(moving(&mut scene), (0, 0), "{theme}");

        // The hook sends the agent back to work.
        tell(&mut scene.app.0, None);
        scene.frames(3);
        let now = texts(&scene);
        let left = (count(&now, "已完成"), count(&now, "加入队列"));
        assert_eq!(left, (0, 0), "{now:?}");
        assert_eq!(moving(&mut scene), (1, 1), "{theme}");
    }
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

    // The parent has ended its turn, and the card of the child has the mark.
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

/// Codex reports the children that it runs itself in steps of one word.
#[test]
fn the_children_of_codex_are_lines_with_their_names_and_states() {
    let mut app = at_work("light");
    let c = &mut app.0;
    let children = [
        ("a", "Client io", "running"),
        ("b", "Pt control", "awaiting_input"),
        ("c", "Astra review", "error"),
        ("d", "Persistence", "idle"),
    ];
    let report = |kind: &str, child: &str, listed: bool| {
        let mut step = step("agent", kind, "completed", json!([]));
        step["name"] = json!(null);
        step["callId"] = json!([kind, child].concat());
        step["output"] = json!({"agentThreadId":child,"kind":kind});
        if listed {
            step["childThreadIds"] = json!(["codex:".to_owned() + child]);
        }
        step
    };
    for (at, (id, title, status)) in (27..).zip(children) {
        put(c, at, "two", report("started", id, true));
        let mut child = child(&["codex:", id].concat(), title, status);
        child.agent_id = "codex".into();
        child.parent.as_mut().unwrap().delegated = false;
        (child.live, child.parent_led) = (false, true);
        child.can_accept_direct_input = Some(false);
        c.upsert(vec![child]);
    }
    put(c, 31, "two", report("completed", "d", false));
    put(c, 32, "two", report("interacted", "a", false));
    let mut wait = step("agent", "wait", "in_progress", json!([]));
    wait["name"] = json!("wait");
    put(c, 33, "two", wait);
    c.catalog[0].child_count = 4;
    c.product.thread.as_mut().unwrap().child_count = 4;
    c.product
        .sidebar
        .children_open
        .insert("codex:fixture".into());
    c.product.sidebar.dirty = true;
    let scene = draw(app, 1180., 800., "codex-children");
    let nodes = scene.context.accessibility().nodes;
    let texts: Vec<_> = nodes
        .iter()
        .flat_map(|(_, node)| [node.label(), node.value(), node.description()])
        .flatten()
        .collect();
    let waiting = assets::text(&scene.app.0.product.prefs, "status.awaiting_input");
    for (_, title, _) in children {
        let line = [title, " · codex · "].concat();
        let shown = texts.iter().any(|text| text.starts_with(&line));
        assert!(shown, "{title}: {texts:?}");
    }
    assert!(texts.contains(&waiting.as_str()), "{texts:?}");
    for word in ["started", "completed", "interacted", "wait"] {
        assert!(!texts.contains(&word), "{word}: {texts:?}");
    }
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

/// A child that Codex started for itself, opened from its parent.
#[test]
fn a_child_led_by_its_parent_shows_how_to_reach_it() {
    for theme in ["light", "dark"] {
        let mut app = at_work(theme);
        app.0.upsert(vec![thread(
            "codex:parent",
            "整理导入模块",
            HERE,
            "running",
            0,
        )]);
        let led = app.0.product.thread.as_mut().unwrap();
        (led.live, led.resumable, led.parent_led) = (false, false, true);
        led.can_accept_direct_input = Some(false);
        led.parent = serde_json::from_value(json!({"threadId":"codex:parent","callId":null,
            "confidence":"exact"}))
        .unwrap();
        app.0.drafts.clear();
        app.0.product.agents = vec![
            serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex",
            "installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,
            "midTurnInput":true,"resume":true,"listSessions":true}}))
            .unwrap(),
        ];
        app.0.product.agents[0].capabilities.fork.whole = true;
        let mut scene = draw(app, 1180., 800., &format!("child-led-{theme}"));
        rest(&mut scene.app.0);
        draw(scene.app, 1180., 800., &format!("child-led-done-{theme}"));
    }
}

/// Nothing runs, and nobody touches the window.
#[test]
fn the_ages_of_a_quiet_window_move_on() {
    let mut app = fixture();
    let c = &mut app.0;
    c.product.catalogue.projects = vec![project(HERE, 2)];
    let mut open = c.product.thread.clone().unwrap();
    open.status = ThreadStatus::Idle;
    c.upsert(vec![
        open,
        thread("codex:fresh", "刚动过的会话", HERE, "idle", 0),
    ]);
    c.product.prefs["projectExpanded"] = json!({HERE:true});
    c.product.sidebar.dirty = true;
    let mut scene = draw(app, 1180., 800., "sidebar-quiet");
    scene.frames(20);
    let output = scene.context.frame(&mut scene.target, &mut scene.app);
    let minute = std::time::Instant::now() + std::time::Duration::from_secs(60);
    assert!(output.repaint || output.wake.is_some_and(|at| at <= minute));
}

#[test]
fn a_click_after_dragging_the_scroll_bar_opens_the_row() {
    use std::time::Duration;
    let mut app = several("light");
    let many = (0..40).map(|n| {
        let (id, title) = (format!("codex:many{n}"), format!("会话 {n}"));
        let mut one = thread(&id, &title, HERE, "idle", 100 + n);
        one.pinned = true;
        one
    });
    app.0.upsert(many.collect());
    app.0.product.sidebar.dirty = true;
    let mut scene = draw(app, 1180., 860., "sidebar-long");
    let top = rows(&scene, "会话 0")[0].1;
    // The bar stands at the edge of the list, and its thumb begins at the top.
    let (x, y) = (296., top - 200.);
    scene.context.input.pointer = Some((x, y));
    scene.frames(2);
    (scene.context.input.pressed, scene.context.input.down) = (true, true);
    scene.frames(1);
    for step in 1..=14 {
        std::thread::sleep(Duration::from_millis(50));
        scene.context.input.pointer = Some((x, y + 8. * step as f32));
        scene.frames(1);
    }
    (scene.context.input.released, scene.context.input.down) = (true, false);
    scene.frames(1);
    std::thread::sleep(Duration::from_millis(150));
    let row = rows(&scene, "会话 8")[0];
    assert!(
        (row.1 - top - 8. * 34.).abs() > 20.,
        "the list has scrolled"
    );
    click(&mut scene, row);
    assert_eq!(scene.app.0.selected, "codex:many8");
}
