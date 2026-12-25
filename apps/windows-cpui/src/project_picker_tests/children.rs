//! Children in the interface. Codex runs its own ones in the session of their parent, which passes
//! on what the user says.
use super::*;
use crate::assets::t;
use arco_proto::ThreadStatus;

/// The conversation of a child that Codex started for itself.
fn led_child(status: ThreadStatus) -> (Driver<Page>, UnboundedReceiver<Command>) {
    let (mut d, rx) = existing_picker(true);
    let app = &mut d.app.0;
    let thread = app.product.thread.as_mut().unwrap();
    thread.agent_id = "codex".into();
    thread.status = status;
    (thread.live, thread.resumable, thread.parent_led) = (false, false, true);
    thread.can_accept_direct_input = Some(false);
    thread.parent = serde_json::from_value(json!({"threadId":"codex:parent","callId":null,
        "confidence":"exact"}))
    .unwrap();
    app.product.agents[0].id = "codex".into();
    app.product.agents[0].capabilities.mid_turn_input = true;
    app.product.agents[0].capabilities.fork.whole = true;
    // A habit of queueing cannot apply: this child gets no later turn from the user.
    app.product.prefs["runningSendMode"] = json!("queue");
    settle(&mut d);
    (d, rx)
}

fn call(rx: &mut UnboundedReceiver<Command>, method: &str) -> Value {
    let calls = rpcs(rx);
    let mut found = calls.iter().filter(|(_, name, _)| *name == method);
    let params = found
        .next()
        .unwrap_or_else(|| panic!("{calls:?}"))
        .2
        .clone();
    assert!(found.next().is_none(), "{calls:?}");
    params
}

#[test]
fn a_child_that_its_parent_leads_takes_words_and_a_stop_while_it_works() {
    let (mut d, mut rx) = led_child(ThreadStatus::Running);
    let id = d.app.0.selected.clone();
    for missing in ["composer.add", "composer.sendOptions"] {
        assert!(!has(&d, Role::Button, t(missing)), "{missing}");
    }
    d.click(Role::Button, t("composer.steer"));
    settle(&mut d);
    let sent = call(&mut rx, "threads.send");
    assert_eq!(
        (&sent["threadId"], &sent["mode"]),
        (&json!(id), &json!("steer"))
    );
    assert_eq!(sent["content"][0]["text"], "  继续上一步  ");
    d.click(Role::Button, t("composer.stop"));
    settle(&mut d);
    assert_eq!(call(&mut rx, "threads.interrupt")["threadId"], id);
}

#[test]
fn a_child_that_is_done_leads_to_its_parent_or_goes_on_as_a_copy() {
    let (mut d, mut rx) = led_child(ThreadStatus::Idle);
    let id = d.app.0.selected.clone();
    assert!(!has(&d, Role::Button, t("composer.send")));
    d.click(Role::Button, t("child.copy"));
    settle(&mut d);
    assert_eq!(call(&mut rx, "threads.fork")["threadId"], id);
    d.click(Role::Button, t("thread.openParent"));
    assert_eq!(d.app.0.selected, "codex:parent");
}

#[test]
fn a_child_can_be_stopped_from_the_conversation_that_shows_it() {
    let (mut d, mut rx) = existing_picker(true);
    let app = &mut d.app.0;
    let parent = app.selected.clone();
    let child = |status: &str, live: bool| {
        serde_json::from_value::<arco_proto::ThreadSummary>(json!({"id":"claude:child",
            "nativeId":"child","agentId":"claude","title":"Check the README","source":"arco",
            "status":status,"updatedAt":1,"live":live,"resumable":true,"childCount":0,
            "archived":false,"parent":{"threadId":parent,"callId":"call","confidence":"exact",
            "delegated":true}}))
        .unwrap()
    };
    app.upsert(vec![child("running", true)]);
    let start = json!({"id":"call","ordinal":999,"type":"tool_call","callId":"call","kind":"agent",
        "name":"arco_start_child","title":"Check the README","status":"completed","content":[],
        "locations":[],"childThreadIds":["claude:child"]});
    app.set_item(serde_json::from_value(start).unwrap());
    settle(&mut d);
    let stops = |d: &Driver<Page>| {
        let nodes = d.nodes().into_iter();
        let stop = nodes.filter(|(_, node)| node.label() == Some(t("item.stopChild")));
        stop.map(|(_, node)| node).collect::<Vec<_>>()
    };
    // On the line of the child and on the card above the composer.
    assert_eq!(stops(&d).len(), 2);
    for at in 0..2 {
        d.click_node(&stops(&d)[at]);
        settle(&mut d);
        assert_eq!(
            call(&mut rx, "threads.interrupt")["threadId"],
            "claude:child"
        );
    }
    for (status, live) in [("idle", true), ("running", false)] {
        d.app.0.upsert(vec![child(status, live)]);
        settle(&mut d);
        assert!(stops(&d).is_empty(), "{status} {live}");
    }
}

/// A session that the open conversation has started.
fn hosted(parent: &str, title: &str, status: &str) -> arco_proto::ThreadSummary {
    let id = ["claude:", title].concat();
    let mut child: arco_proto::ThreadSummary = serde_json::from_value(json!({
        "id":id,"nativeId":title,"agentId":"claude","title":title,
        "source":"arco","status":status,"createdAt":1,"updatedAt":1,"live":true,"resumable":true,
        "childCount":0,"archived":false,"parent":{"threadId":parent,"callId":title,
        "confidence":"exact","delegated":true}}))
    .unwrap();
    child.unseen_failure_id = (status == "error").then(|| [title, " failed"].concat());
    child
}

const README: &str = "Check the README";
const WORDS: &str = "Check the words";

/// Sends a message, and returns the failures that the user has seen by then.
fn send(d: &mut Driver<Page>, rx: &mut UnboundedReceiver<Command>) -> Vec<Value> {
    let thread = d.app.0.selected.clone();
    d.app.0.drafts.insert(thread, "接着做".into());
    settle(d);
    rpcs(rx);
    d.click(Role::Button, t("composer.send"));
    settle(d);
    let calls = rpcs(rx);
    let sent = calls.iter().find(|(_, name, _)| *name == "threads.send");
    let (id, ..) = sent.unwrap_or_else(|| panic!("{calls:?}"));
    d.app.0.receive_reply(*id, json!({}));
    settle(d);
    let seen = calls.into_iter();
    let seen = seen.filter(|(_, name, _)| *name == "threads.acknowledgeFailure");
    seen.map(|(.., params)| params).collect()
}

/// A failure does not go unnoticed, and does not stay for ever either.
#[test]
fn the_line_of_a_failed_child_goes_when_the_user_writes_on_below_it() {
    let (mut d, mut rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    let mut failed = hosted(&parent, README, "error");
    d.app.0.upsert(vec![failed.clone()]);
    settle(&mut d);
    save(&mut d, "child-line-failed-draft");
    assert!(has(&d, Role::Button, README));
    let failure = json!({"threadId":failed.id,"failureId":"Check the README failed"});
    // Should the core miss it, the next message tells it again.
    for _ in 0..2 {
        assert_eq!(send(&mut d, &mut rx), std::slice::from_ref(&failure));
        assert!(has(&d, Role::Button, README));
    }
    // The core tells every window that somebody has seen it.
    failed.unseen_failure_id = None;
    d.app.0.upsert(vec![failed.clone()]);
    settle(&mut d);
    save(&mut d, "child-line-failed-sent");
    assert!(!has(&d, Role::Button, README));
    // The next time that it fails is news again.
    failed.unseen_failure_id = Some("again".into());
    d.app.0.upsert(vec![failed]);
    settle(&mut d);
    assert!(has(&d, Role::Button, README));
}

#[test]
fn a_failure_that_the_line_does_not_name_is_still_news() {
    let (mut d, mut rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    let mut asks = hosted(&parent, WORDS, "awaiting_input");
    let failed = hosted(&parent, README, "error");
    d.app.0.upsert(vec![failed, asks.clone()]);
    settle(&mut d);
    assert!(has(&d, Role::Button, WORDS) && !has(&d, Role::Button, README));
    assert_eq!(send(&mut d, &mut rx), Vec::<Value>::new());
    asks.status = ThreadStatus::Idle;
    d.app.0.upsert(vec![asks]);
    settle(&mut d);
    assert!(has(&d, Role::Button, README) && !has(&d, Role::Button, WORDS));
}

#[test]
fn typing_goes_on_while_the_line_of_a_child_comes_and_goes() {
    let (mut d, _rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    d.app.0.product.composer.request_focus = true;
    settle(&mut d);
    let states = [("running", true), ("idle", false), ("awaiting_input", true)];
    for ((status, shown), word) in states
        .into_iter()
        .chain([("idle", false)])
        .zip(["一", "二", "三", "四"])
    {
        d.app.0.upsert(vec![hosted(&parent, README, status)]);
        settle(&mut d);
        assert_eq!(has(&d, Role::Button, README), shown, "{status}");
        assert!(d.app.0.product.composer.focused, "{status}");
        d.type_text(word);
    }
    let draft = &d.app.0.drafts[&parent];
    assert!(draft.contains("一二三四"), "{draft}");
}

/// The line changes to another child under the pointer. What was pressed there was the first.
#[test]
fn a_press_on_the_line_of_one_child_never_stops_the_next() {
    let (mut d, mut rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    let mut newest = hosted(&parent, WORDS, "running");
    newest.created_at = Some(2);
    d.app
        .0
        .upsert(vec![hosted(&parent, README, "running"), newest.clone()]);
    settle(&mut d);
    assert!(has(&d, Role::Button, WORDS));
    let stop = crate::test_driver::center(&d.node(Role::Button, t("item.stopChild")));
    let press = |d: &mut Driver<Page>, down: bool| {
        d.ctx.input.pointer = Some(stop);
        (d.ctx.input.pressed, d.ctx.input.released, d.ctx.input.down) = (down, !down, down);
        d.frame();
    };
    press(&mut d, true);
    newest.status = ThreadStatus::Idle;
    d.app.0.upsert(vec![newest]);
    d.frame();
    assert!(has(&d, Role::Button, README));
    rpcs(&mut rx);
    press(&mut d, false);
    settle(&mut d);
    let calls = rpcs(&mut rx);
    assert!(
        !calls
            .iter()
            .any(|(_, name, _)| *name == "threads.interrupt"),
        "{calls:?}"
    );
    // A whole click stops the one that is named there now.
    press(&mut d, true);
    press(&mut d, false);
    settle(&mut d);
    let stopped = call(&mut rx, "threads.interrupt");
    assert_eq!(stopped["threadId"], "claude:Check the README");
}
