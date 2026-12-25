use super::at_work::{HERE, Scene, click, draw, moving, put, rows, said, several, step};
use super::*;
use arco_proto::{ThreadSource, ThreadStatus};

/// Everything a screen reader finds in the frame.
fn shown(context: &Context) -> String {
    let mut text = Vec::new();
    for (_, node) in context.accessibility().nodes {
        text.extend(node.label().map(str::to_owned));
        text.extend(node.value().map(str::to_owned));
        text.extend(node.description().map(str::to_owned));
    }
    text.join("\n")
}

fn call(id: &str, ordinal: u64, ts: Option<i64>, value: serde_json::Value) -> Item {
    let mut call = json!({"callId":id,"title":"","status":"in_progress","content":[],
        "locations":[],"childThreadIds":[]});
    call.as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    Item {
        id: id.into(),
        ordinal,
        ts,
        turn_id: None,
        kind: ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
    }
}

#[test]
fn a_running_image_names_the_work_and_counts_its_time() {
    let mut app = fixture();
    app.0.product.thread.as_mut().unwrap().status = ThreadStatus::Running;
    let started = crate::wall_time::now_ms() - 65_000;
    app.0.timeline.set(call(
        "image",
        4,
        Some(started),
        json!({"kind":"other","name":"imageGeneration","title":"Generated image"}),
    ));
    let (context, target) = render(&mut app, 900., 700.);
    save(&target, "child-image-generating");
    let label = assets::text(&app.0.product.prefs, "item.generatingImage");
    let text = shown(&context);
    assert!(text.contains(&format!("{label} · 1m")), "{text}");
}

#[test]
fn a_child_that_waits_for_the_user_says_so_in_its_parent() {
    let mut app = fixture();
    app.0.product.thread.as_mut().unwrap().status = ThreadStatus::Running;
    let child = |status: &str| -> ThreadSummary {
        serde_json::from_value(json!({"id":"antigravity:child","nativeId":"child",
            "agentId":"antigravity","title":"Check the writing","cwd":"C:/fixture/workspace",
            "source":"arco","status":status,"updatedAt":1,"live":true,"resumable":true,
            "childCount":0,"archived":false,"parent":{"threadId":"codex:fixture","callId":"launch",
            "confidence":"exact","delegated":true}}))
        .unwrap()
    };
    app.0.upsert(vec![child("awaiting_input")]);
    app.0.timeline.set(call(
        "launch",
        4,
        None,
        json!({"kind":"agent","name":"arco_start_child","title":"Check the writing",
            "childThreadIds":["antigravity:child"]}),
    ));
    let waiting = assets::text(&app.0.product.prefs, "status.awaiting_input");
    let (context, target) = render(&mut app, 900., 700.);
    save(&target, "child-waiting");
    let text = shown(&context);
    // Once on the row that started the child and once above the composer.
    assert!(text.matches(&waiting).count() >= 2, "{text}");
    app.0.upsert(vec![child("running")]);
    let (context, _) = render(&mut app, 900., 700.);
    assert!(!shown(&context).contains(&waiting));
}

#[test]
fn a_refused_run_says_how_to_continue_until_it_does() {
    let mut app = fixture();
    let (refused, go_on) = (
        assets::text(&app.0.product.prefs, "thread.refused"),
        assets::text(&app.0.product.prefs, "thread.refusedContinue"),
    );
    let mut look = |name: &str, change: &dyn Fn(&mut ThreadSummary)| {
        let thread = app.0.product.thread.as_mut().unwrap();
        thread.source = ThreadSource::Exec;
        thread.status = ThreadStatus::Error;
        thread.live = false;
        thread.resumable = true;
        thread.unseen_failure_id = None;
        change(thread);
        let (context, target) = render(&mut app, 900., 700.);
        if !name.is_empty() {
            save(&target, name);
        }
        let text = shown(&context);
        (text.contains(&refused), text.contains(&go_on))
    };
    assert_eq!(look("child-refused", &|_| {}), (true, true));
    assert_eq!(look("", &|thread| thread.resumable = false), (true, false));
    // A turn that failed in Arco reports its own error, and an attached session is going on.
    for other in [
        &(|thread: &mut ThreadSummary| thread.unseen_failure_id = Some("turn".into()))
            as &dyn Fn(&mut ThreadSummary),
        &|thread| thread.live = true,
        &|thread| thread.source = ThreadSource::Cli,
        &|thread| thread.status = ThreadStatus::Idle,
        // The user has seen that one, and it is still no refusal.
        &|thread| thread.last_turn = Some(ended(arco_proto::StopReason::Error)),
    ] {
        assert_eq!(look("", other), (false, false));
    }
}

fn ended(stop_reason: arco_proto::StopReason) -> arco_proto::LastTurn {
    arco_proto::LastTurn {
        stop_reason,
        ended_at: 1,
        error: None,
        for_user: false,
    }
}

const CHECK: &str = "核对文案";
const TESTS: &str = "补全测试";
const NOTES: &str = "整理更新说明";

/// A session that the open conversation has started, and when.
fn started(name: &str, title: &str, status: &str, at: i64) -> ThreadSummary {
    let id = ["antigravity:", name].concat();
    let mut child: ThreadSummary = serde_json::from_value(json!({
        "id":id,"nativeId":name,"agentId":"antigravity",
        "title":title,"cwd":HERE,"source":"arco","status":status,"createdAt":at,"updatedAt":at,
        "live":true,"resumable":true,"childCount":0,"archived":false,
        "preview":"### 结论 **三处文案**：已改，没有别的问题。",
        "parent":{"threadId":"codex:fixture","callId":name,"confidence":"exact","delegated":true}}))
    .unwrap();
    child.unseen_failure_id = (status == "error").then(|| [name, " failed"].concat());
    child
}

/// The conversation that has started these sessions, each in a step of its own.
fn parent_of(children: &[ThreadSummary]) -> Fixture {
    parent_in("light", children)
}

fn parent_in(theme: &str, children: &[ThreadSummary]) -> Fixture {
    let mut app = several(theme);
    for (ordinal, child) in (30..).zip(children) {
        let mut call = step("agent", &child.title, "completed", json!([]));
        call["name"] = json!("arco_start_child");
        call["callId"] = json!(child.native_id);
        call["childThreadIds"] = json!([child.id]);
        put(&mut app.0, ordinal, "two", call);
    }
    app.0.upsert(children.to_vec());
    app
}

fn parent_status(app: &mut Conversation, status: ThreadStatus) {
    let mut parent = app.product.thread.clone().unwrap();
    parent.status = status;
    app.upsert(vec![parent]);
}

/// The line about a child above the message box: whose it is, and the state that it names.
fn line(scene: &Scene) -> Option<(String, String)> {
    let children = scene.app.0.catalog.iter().filter(|t| t.parent.is_some());
    let titles: Vec<&str> = children.map(|child| child.title.as_str()).collect();
    let mut lines = Vec::new();
    for (_, node) in scene.context.accessibility().nodes {
        let title = node.label().filter(|title| titles.contains(title));
        // The sidebar has rows with these names as well.
        let beside = node.bounds().is_some_and(|at| at.x0 > 340.);
        if let Some(title) = title.filter(|_| beside) {
            let state = node.description().unwrap_or_default();
            lines.push((title.to_owned(), state.to_owned()));
        }
    }
    assert!(lines.len() < 2, "{lines:?}");
    lines.pop()
}

/// How a child ended is at the step that started it. The line above the message box is about what
/// still goes on, and goes with the end.
#[test]
fn a_child_has_a_line_above_the_message_box_while_it_works_or_needs_the_user() {
    use ThreadStatus::{AwaitingInput, Error, Idle, Running};
    let app = parent_of(&[started("check", CHECK, "running", 1)]);
    let say = |key: &str| Some(assets::text(&app.0.product.prefs, key));
    let works = say("status.running");
    let asks = say("status.awaiting_input");
    let failed = say("item.failed");
    let mut scene = draw(app, 1180., 800., "child-line-running");
    let mut look = |name: &str, status, change: fn(&mut ThreadSummary)| {
        let mut child = started("check", CHECK, "idle", 1);
        child.status = status;
        change(&mut child);
        scene.app.0.upsert(vec![child]);
        scene.frames(4);
        if !name.is_empty() {
            save(&scene.target, name);
        }
        // The step that started it leads there in any state.
        let step = [CHECK, " · antigravity · "].concat();
        assert!(shown(&scene.context).contains(&step), "{name}");
        line(&scene).map(|(_, state)| state)
    };
    let fails = |child: &mut ThreadSummary| child.unseen_failure_id = Some("turn".into());
    let states = [
        look("child-line-running", Running, |_| {}),
        look("child-line-waiting", AwaitingInput, |_| {}),
        look("child-line-failed", Error, fails),
        look("child-line-done", Idle, |_| {}),
        // Somebody has looked at the failure.
        look("", Error, |_| {}),
        // It has answered, and only a hook of the user still runs.
        look("", Running, |child| {
            child.after_answer = Some("Stop hook".into());
        }),
        look("", Running, |child| child.archived = true),
    ];
    assert_eq!(states, [works, asks, failed, None, None, None, None]);
}

#[test]
fn of_several_children_the_line_is_about_one_that_needs_the_user_or_still_works() {
    let children = [
        started("check", CHECK, "running", 1),
        started("tests", TESTS, "running", 2),
        started("notes", NOTES, "running", 3),
    ];
    let mut scene = draw(parent_of(&children), 1180., 800., "child-line-parallel");
    // However many work, one mark moves in the conversation, also when it rests itself.
    assert_eq!(moving(&mut scene).1, 1);
    parent_status(&mut scene.app.0, ThreadStatus::Idle);
    assert_eq!(moving(&mut scene).1, 1);
    parent_status(&mut scene.app.0, ThreadStatus::Running);

    let [mut check, mut tests, mut notes] = children;
    let mut tell = |name: &str, at: i64, child: &mut ThreadSummary, status| {
        (child.updated_at, child.status) = (at, status);
        child.unseen_failure_id = (status == ThreadStatus::Error).then(|| "turn".into());
        scene.app.0.upsert(vec![child.clone()]);
        scene.frames(4);
        if !name.is_empty() {
            save(&scene.target, name);
        }
        line(&scene).map(|(title, _)| title)
    };
    use ThreadStatus::{AwaitingInput, Error, Idle, Running};
    let lines = [
        // What one of them does in between does not give it the line.
        tell("", 10, &mut check, Running),
        // The newest is done, and the others go on.
        tell("child-line-older-works", 11, &mut notes, Idle),
        tell("child-line-older-asks", 12, &mut check, AwaitingInput),
        tell("", 13, &mut check, Running),
        tell("", 14, &mut check, Error),
        tell("", 15, &mut check, Idle),
        tell("", 16, &mut tests, Idle),
    ];
    let titles = [NOTES, TESTS, CHECK, TESTS, CHECK, TESTS].map(|title| Some(title.to_owned()));
    assert_eq!(lines[..6], titles);
    assert_eq!(lines[6], None);
}

#[test]
fn a_child_that_ended_has_no_line_when_its_parent_is_opened_again() {
    let running = started("check", CHECK, "running", 1);
    let done = started("check", CHECK, "idle", 1);
    let app = parent_of(std::slice::from_ref(&running));
    let mut scene = draw(app, 1180., 800., "child-line-running");
    let open = |scene: &mut Scene, id: &str| {
        let app = &mut scene.app.0;
        app.open(id.into());
        (app.opening, app.snapshot_ready) = (false, true);
        if app.timeline.newest_ordinal().is_none() {
            put(app, 1, "one", said("另一个会话里的回答。", false));
        }
        scene.frames(4);
        line(scene).map(|(title, _)| title)
    };
    assert_eq!(open(&mut scene, "codex:two"), None, "it has no children");
    assert_eq!(open(&mut scene, "codex:fixture").as_deref(), Some(CHECK));
    open(&mut scene, "codex:two");
    scene.app.0.upsert(vec![done.clone()]);
    assert_eq!(open(&mut scene, "codex:fixture"), None);
    // The sessions are read again, as after a lost connection.
    scene.app.0.upsert_page(vec![done.clone()], u64::MAX);
    scene.frames(4);
    assert_eq!(line(&scene), None);
    // After a restart nothing is known but that it is there.
    let scene = draw(parent_of(&[done]), 1180., 800., "child-line-restarted");
    assert_eq!(line(&scene), None);
}

/// Where a text of the conversation stands.
fn place(scene: &Scene, wanted: &str) -> f64 {
    let nodes = scene.context.accessibility().nodes;
    let found = nodes.iter().find(|(_, node)| {
        let text = node.value().or(node.label());
        let beside = node.bounds().is_some_and(|at| at.x0 > 340.);
        beside && text.is_some_and(|text| text.contains(wanted))
    });
    let (_, node) = found.unwrap_or_else(|| panic!("{wanted} is not on the screen"));
    node.bounds().unwrap().y0
}

#[track_caller]
fn stays(scene: &Scene, text: &str, at: f64) {
    let now = place(scene, text);
    // A pixel of this screen is 0.67.
    assert!((now - at).abs() < 0.5, "{text} moved from {at} to {now}");
}

/// What somebody reads at the end of the conversation.
const END: &str = "这一段正在读。";

/// The conversation that has started this session, while it works itself or has ended its turn.
fn reading(child: &ThreadSummary, rests: bool, name: &str) -> Scene {
    let mut app = parent_of(std::slice::from_ref(child));
    put(&mut app.0, 40, "two", said(END, false));
    if rests {
        parent_status(&mut app.0, ThreadStatus::Idle);
        let end = json!({"type":"turn_end","stopReason":"end_turn","durationMs":92_000,
            "usage":null});
        put(&mut app.0, 41, "two", end);
    }
    draw(app, 1180., 620., name)
}

#[test]
fn the_end_of_the_text_stays_in_place_when_the_line_of_a_child_goes() {
    let running = started("check", CHECK, "running", 1);
    let done = started("check", CHECK, "idle", 1);
    for (rests, [before, after]) in [
        (true, ["child-line-read", "child-line-gone"]),
        (
            false,
            ["child-line-read-working", "child-line-gone-working"],
        ),
    ] {
        let mut scene = reading(&running, rests, before);
        assert!(line(&scene).is_some());
        let at = place(&scene, END);
        scene.app.0.upsert(vec![done.clone()]);
        for _ in 0..4 {
            scene.frames(1);
            stays(&scene, END, at);
        }
        save(&scene.target, after);
        assert_eq!(line(&scene), None);

        // Another line of the reply fits into the room, and moves nothing in any frame.
        let more = said(&[END, "  \n又写了一行。"].concat(), false);
        put(&mut scene.app.0, 40, "two", more.clone());
        for _ in 0..4 {
            scene.frames(1);
            stays(&scene, END, at);
        }
        // What comes next has the place that it would have if there had been no line.
        let mut without = reading(&done, rests, "child-line-none");
        put(&mut without.app.0, 40, "two", more);
        let next = json!([{"type":"text","text":"接着往下问\n\n第二行\n\n第三行"}]);
        for scene in [&mut scene, &mut without] {
            let next = json!({"type":"user_message","content":next});
            put(&mut scene.app.0, 50, "three", next);
            scene.frames(6);
        }
        stays(&scene, "接着往下问", place(&without, "接着往下问"));
    }
}

#[test]
fn the_line_of_a_child_moves_nothing_for_somebody_who_reads_further_up() {
    let running = started("check", CHECK, "running", 1);
    let done = started("check", CHECK, "idle", 1);
    let up = |scene: &mut Scene, by: f32| {
        scene.context.input.pointer = Some((760., 300.));
        scene.context.input.scroll = -by;
        scene.frames(4);
    };
    // Just above the end there is less text below than the line has room.
    let mut scene = reading(&running, true, "child-line-none");
    let end = place(&scene, END);
    up(&mut scene, 20.);
    let at = place(&scene, END);
    assert!(at > end + 10., "{at} {end}");
    scene.app.0.upsert(vec![done.clone()]);
    scene.frames(4);
    stays(&scene, END, at);
    // The way up takes that room, and the end is where it is without any line.
    let without = reading(&done, true, "child-line-none");
    up(&mut scene, 200.);
    up(&mut scene, -1000.);
    stays(&scene, END, place(&without, END));

    let mut scene = without;
    up(&mut scene, 250.);
    let table = "源文件变了";
    let at = place(&scene, table);
    for child in [running, done] {
        scene.app.0.upsert(vec![child]);
        scene.frames(4);
        stays(&scene, table, at);
    }
}

/// The step that started a child says how it ended, also after a restart.
#[test]
fn a_child_has_a_green_mark_only_if_it_ended_well() {
    use arco_proto::StopReason::{Cancelled, EndTurn, Error, MaxTokens, Refusal};
    let reasons = [EndTurn, Cancelled, Error, MaxTokens, Refusal];
    let titles = [CHECK, TESTS, NOTES, "迁移旧配置", "翻译帮助页"];
    let children: Vec<_> = reasons
        .iter()
        .zip(titles)
        .zip(["a", "b", "c", "d", "e"])
        .map(|((reason, title), name)| {
            let mut child = started(name, title, "idle", 1);
            child.live = false;
            child.last_turn = Some(ended(*reason));
            if *reason == Error {
                child.status = ThreadStatus::Error;
                let why = "额度已用完，今晚八点恢复".to_owned();
                child.last_turn.as_mut().unwrap().error = Some(why);
            }
            child
        })
        .collect();
    let mut app = parent_of(&children);
    parent_status(&mut app.0, ThreadStatus::Idle);
    let scene = draw(app, 1180., 860., "child-ends");
    let text = shown(&scene.context);
    let state = |title: &str| {
        let nodes = scene.context.accessibility().nodes;
        let mut row = nodes.iter().filter_map(|(_, node)| {
            let step = [title, " · antigravity · "].concat();
            let named = node.label().is_some_and(|label| label.starts_with(&step));
            named.then(|| node.description().unwrap_or_default().to_owned())
        });
        row.next().unwrap_or_else(|| panic!("{title} in {text}"))
    };
    let states = titles.map(state);
    let words = [
        "notify.finished",
        "item.stop.cancelled",
        "item.failed",
        "item.stop.max_tokens",
        "item.stop.refusal",
    ];
    assert_eq!(states, words.map(|key| assets::t(key).to_owned()));
}

/// What the user started from the menu is theirs, and no step of the parent tells of its end. An
/// agent hears of its own.
#[test]
fn the_sidebar_tells_of_the_end_of_a_child_that_the_user_started() {
    let own = |name: &str, title: &str, status: &str| {
        let mut child = started(name, title, status, 1);
        child.parent.as_mut().unwrap().call_id = None;
        child
    };
    let mut app = parent_of(&[started("notes", NOTES, "idle", 1)]);
    let c = &mut app.0;
    c.product.prefs["unreadCompleted"]["antigravity:check"] = json!(true);
    c.upsert(vec![
        own("check", CHECK, "idle"),
        own("tests", TESTS, "error"),
    ]);
    let mut scene = draw(app, 1180., 800., "child-over-sidebar");
    assert_eq!(rows(&scene, TESTS).len(), 1, "it failed");
    assert_eq!(rows(&scene, NOTES), [], "it told its parent");
    let done = rows(&scene, CHECK);
    assert_eq!(done.len(), 1);
    click(&mut scene, done[0]);
    assert_eq!(scene.app.0.selected, "antigravity:check");
}

/// A long name, in the dark and in a narrow window. The line keeps its Stop at the same end.
#[test]
fn snapshot_the_line_of_a_child_with_a_long_name() {
    let name = "逐条核对界面文案，把前后不一致的地方列成表格，等我确认以后再逐个修改并补上测试";
    let child = started("check", name, "running", 1);
    for (theme, width, shot) in [
        ("light", 1180., "child-line-long-light"),
        ("dark", 1180., "child-line-long-dark"),
        ("dark", 480., "child-line-long-narrow"),
    ] {
        let mut app = parent_in(theme, std::slice::from_ref(&child));
        app.0.product.prefs["sidebarCollapsed"] = json!(width < 600.);
        let scene = draw(app, width, 800., shot);
        let nodes = scene.context.accessibility().nodes;
        let stop = |(_, node): &(_, cpui::accesskit::Node)| {
            let stop = node.label() == Some(assets::t("item.stopChild"));
            node.bounds().filter(|_| stop)
        };
        let stops: Vec<_> = nodes.iter().filter_map(stop).collect();
        assert_eq!(stops.len(), 2, "beside the step and above the message box");
        assert!(stops.iter().all(|at| at.x1 < f64::from(width) - 16.));
    }
}
