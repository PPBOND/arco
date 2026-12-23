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
    ] {
        assert_eq!(look("", other), (false, false));
    }
}
