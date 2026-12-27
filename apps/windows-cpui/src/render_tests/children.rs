use super::at_work::{HERE, Scene, click, draw, put, rows, said, several, step};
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
    assert!(text.contains(&waiting), "{text}");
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

/// The cards on the screen, each with its place and the state that it names.
fn cards(scene: &Scene) -> Vec<(String, String, cpui::accesskit::Rect)> {
    let open = assets::t("drawer.openFull");
    let nodes = scene.context.accessibility().nodes.into_iter();
    let card = |(_, node): (_, cpui::accesskit::Node)| {
        let (title, rest) = node.label()?.split_once(" · ")?;
        let state = node.description()?.split(" · ").next()?.to_owned();
        rest.ends_with(open).then_some(())?;
        Some((title.to_owned(), state, node.bounds()?))
    };
    nodes.filter_map(card).collect()
}

/// The card of a child says how it fares, and no other line of the conversation repeats that.
#[test]
fn a_card_follows_its_child_and_is_the_only_place_that_names_it() {
    use ThreadStatus::{AwaitingInput, Error, Idle, Running};
    let app = parent_of(&[started("check", CHECK, "running", 1)]);
    let mut scene = draw(app, 1180., 800., "child-card-running");
    for (name, status, key) in [
        ("child-card-running", Running, "status.running"),
        ("child-card-waiting", AwaitingInput, "status.awaiting_input"),
        ("child-card-failed", Error, "item.failed"),
        ("child-card-done", Idle, "notify.finished"),
    ] {
        let mut child = started("check", CHECK, "idle", 1);
        child.status = status;
        child.unseen_failure_id = (status == Error).then(|| "turn".into());
        scene.app.0.upsert(vec![child]);
        scene.frames(4);
        save(&scene.target, name);
        let cards = cards(&scene);
        assert_eq!(cards.len(), 1, "{name}");
        assert_eq!((&*cards[0].0, &*cards[0].1), (CHECK, assets::t(key)));
        let nodes = scene.context.accessibility().nodes;
        let named = nodes.iter().filter(|(_, node)| {
            let beside = node.bounds().is_some_and(|at| at.x0 > 340.);
            beside && node.label() == Some(CHECK)
        });
        assert_eq!(named.count(), 0, "{name}");
    }
}

/// Agents that work at the same time stand side by side, as large as each other. A new one moves
/// none, and in a narrow window they stand below each other.
#[test]
fn cards_stand_side_by_side_and_keep_their_size() {
    let children = [
        started("check", CHECK, "running", 1),
        started("tests", TESTS, "running", 2),
        started("notes", NOTES, "idle", 3),
    ];
    let one = draw(parent_of(&children[..1]), 1180., 900., "child-card-running");
    let three = draw(parent_of(&children), 1180., 900., "child-cards-grid");
    let (one, three) = (cards(&one), cards(&three));
    assert_eq!(three.len(), 3);
    let size = |at: &cpui::accesskit::Rect| (at.width().round(), at.height().round());
    assert!(three.iter().all(|card| size(&card.2) == size(&one[0].2)));
    let (first, second, third) = (three[0].2, three[1].2, three[2].2);
    assert_eq!((first.y0, first.x0), (second.y0, third.x0));
    assert!(second.x0 > first.x1 && third.y0 > first.y1);
    let (width, height) = size(&first);
    assert!((300. ..=400.).contains(&width), "{width}");
    assert!(
        (120. ..=170.).contains(&height),
        "{height} without the last line"
    );
    let mut app = parent_in("dark", &children);
    app.0.product.prefs["sidebarCollapsed"] = json!(true);
    let narrow = cards(&draw(app, 480., 1200., "child-cards-narrow"));
    assert!(narrow.windows(2).all(|two| two[0].2.y1 < two[1].2.y0));
}

fn middle(at: cpui::accesskit::Rect) -> (f32, f32) {
    (((at.x0 + at.x1) / 2.) as f32, ((at.y0 + at.y1) / 2.) as f32)
}

#[test]
fn the_buttons_of_a_card_do_not_open_its_session() {
    let app = parent_of(&[started("check", CHECK, "running", 1)]);
    let mut scene = draw(app, 1180., 800., "child-card-running");
    let nodes = scene.context.accessibility().nodes;
    let inspect = nodes
        .iter()
        .find(|(_, node)| node.label() == Some(assets::t("item.inspect")));
    let at = inspect.unwrap().1.bounds().unwrap();
    click(&mut scene, middle(at));
    assert_eq!(scene.app.0.selected, "codex:fixture");
    assert_eq!(scene.app.0.child.id, "antigravity:check");
    let card = cards(&scene)[0].2;
    click(&mut scene, middle(card));
    assert_eq!(scene.app.0.selected, "antigravity:check");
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

/// The answer of a child comes in at a card further up, and nothing that somebody reads moves.
#[test]
fn the_end_of_a_child_moves_no_text() {
    let running = started("check", CHECK, "running", 1);
    let done = started("check", CHECK, "idle", 1);
    for rests in [true, false] {
        for up in [0., 20., 250.] {
            let mut scene = reading(&running, rests, "child-end-read");
            scene.context.input.pointer = Some((760., 300.));
            scene.context.input.scroll = -up;
            scene.frames(4);
            let text = if up > 100. { "源文件变了" } else { END };
            let at = place(&scene, text);
            scene.app.0.upsert(vec![done.clone()]);
            for _ in 0..4 {
                scene.frames(1);
                stays(&scene, text, at);
            }
        }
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
    let scene = draw(app, 1180., 1100., "child-ends");
    let text = shown(&scene.context);
    let state = |title: &str| {
        let nodes = scene.context.accessibility().nodes;
        let mut row = nodes.iter().filter_map(|(_, node)| {
            let step = [title, " · antigravity · "].concat();
            let named = node.label().is_some_and(|label| label.starts_with(&step));
            named.then(|| {
                let said = node.description().unwrap_or_default();
                said.split(" · ").next().unwrap().to_owned()
            })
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

/// Who works, on what, and how the answer begins. Only a turn that ended well has one.
#[test]
fn a_card_says_who_works_and_how_the_answer_begins() {
    use arco_proto::StopReason::{EndTurn, Error};
    let mut check = started("check", CHECK, "idle", 1);
    check.model = Some("gemini-3.5-pro".into());
    let answer = "### 结论 **三处文案**：已改，没有别的问题。\n\n1. 标题统一成「导入」。\n2. 出错时说明原因，再给出 `重试`。\n3. 空列表不再显示表头。其余页面都按这个口径核对过，没有发现前后不一致的地方，也没有改动";
    check.preview = Some(answer.into());
    let mut end = ended(EndTurn);
    end.ended_at = crate::wall_time::now_ms();
    check.last_turn = Some(end);
    let mut tests = started("tests", TESTS, "error", 2);
    tests.preview = None;
    tests.last_turn = Some(ended(Error));
    tests.last_turn.as_mut().unwrap().error = Some("额度已用完，今晚八点恢复".into());
    let notes = started("notes", NOTES, "running", 3);
    let children = [check, tests, notes];
    for (theme, width, shot) in [
        ("light", 1180., "child-cards-light"),
        ("dark", 1180., "child-cards-dark"),
        ("dark", 408., "child-cards-failed-narrow"),
    ] {
        let mut app = parent_in(theme, &children);
        app.0.product.prefs["sidebarCollapsed"] = json!(width < 600.);
        for (ordinal, child) in (30..).zip(&children) {
            let mut call = step("agent", &child.title, "completed", json!([]));
            call["name"] = json!("arco_start_child");
            call["callId"] = json!(child.native_id);
            call["childThreadIds"] = json!([child.id]);
            call["input"] = json!({"agent":"agy","model":"Gemini 3.5 Pro","effort":"high",
                "prompt":"根据这次的改动整理 **更新说明**，只写用户能看到的变化。"});
            put(&mut app.0, ordinal, "two", call);
        }
        let scene = draw(app, width, 1200., shot);
        let text = shown(&scene.context);
        assert!(text.contains("结论 三处文案：已改"), "{text}");
        assert!(!text.contains("**") && !text.contains("###"));
        assert!(text.contains("额度已用完"));
        let task = "根据这次的改动整理 更新说明";
        assert_eq!(text.matches(task).count(), 1, "the one that works");
        assert_eq!(
            text.matches("结论 三处文案").count(),
            1,
            "one that works has no answer"
        );
        assert!(text.contains("Gemini 3.5 Pro · High"));
        // One of them has failed, which the header tells at any width.
        let nodes = scene.context.accessibility().nodes;
        let mut count = nodes.iter().filter(|(_, node)| node.label() == Some("2"));
        assert!(count.any(|(_, node)| node.bounds().is_some_and(|at| at.x1 < f64::from(width))));
    }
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

/// A long name, in the dark and in a narrow window. The card keeps its Stop inside.
#[test]
fn snapshot_the_card_of_a_child_with_a_long_name() {
    let name = "逐条核对界面文案，把前后不一致的地方列成表格，等我确认以后再逐个修改并补上测试";
    let child = started("check", name, "running", 1);
    for (theme, width, shot) in [
        ("light", 1180., "child-card-long-light"),
        ("dark", 480., "child-card-long-narrow"),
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
        assert_eq!(stops.len(), 1);
        assert!(stops[0].x1 < cards(&scene)[0].2.x1);
    }
}
