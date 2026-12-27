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

/// The parent of a workflow step is its run, which is no conversation.
#[test]
fn a_step_that_takes_no_messages_has_no_parent_to_open() {
    let (mut d, _rx) = led_child(ThreadStatus::Idle);
    assert!(has(&d, Role::Button, t("thread.openParent")));
    let step = d.app.0.product.thread.as_mut().unwrap();
    step.parent_led = false;
    step.parent.as_mut().unwrap().thread_id = "workflow:run".into();
    settle(&mut d);
    assert!(!has(&d, Role::Button, t("thread.openParent")));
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
    // The card of the child is the only place for it.
    assert_eq!(stops(&d).len(), 1);
    d.click_node(&stops(&d)[0]);
    settle(&mut d);
    assert_eq!(
        call(&mut rx, "threads.interrupt")["threadId"],
        "claude:child"
    );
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

/// The button in the header that leads to the children, with what it says.
fn header(d: &mut Driver<Page>, wanted: &str) -> bool {
    let nodes = d.nodes().into_iter();
    let count = nodes.filter(|(_, node)| node.role() == Role::Button && node.label() == Some("2"));
    let count = count.last().expect("the number of children").1;
    d.ctx.input.pointer = Some(crate::test_driver::center(&count));
    let start = std::time::Instant::now();
    for after in [0, 900, 1000] {
        d.ctx.input.time = Some(start + std::time::Duration::from_millis(after));
        d.frame();
    }
    let nodes = d.nodes().into_iter();
    let said = nodes.filter_map(|(_, node)| {
        let text = node.label().or(node.value()).or(node.description())?;
        Some(text.to_owned())
    });
    let said = said.collect::<Vec<_>>().join("\n");
    d.ctx.input.pointer = None;
    d.ctx.input.time = None;
    d.frame();
    said.contains(&[" · ", wanted].concat())
}

/// The cards of these children can be far up in the conversation. What needs the user shows in the
/// header all the same, and whoever writes on has seen every failure.
#[test]
fn the_header_tells_of_a_child_that_needs_the_user() {
    let (mut d, mut rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    d.app.0.product.thread.as_mut().unwrap().child_count = 2;
    let mut asks = hosted(&parent, WORDS, "awaiting_input");
    let mut failed = hosted(&parent, README, "error");
    d.app.0.upsert(vec![failed.clone(), asks.clone()]);
    d.app.0.product.thread.as_mut().unwrap().child_count = 2;
    settle(&mut d);
    save(&mut d, "header-child-asks");
    assert!(header(&mut d, t("status.awaiting_input")));
    let failure = json!({"threadId":failed.id,"failureId":"Check the README failed"});
    // Should the core miss it, the next message tells it again.
    for _ in 0..2 {
        assert_eq!(send(&mut d, &mut rx), std::slice::from_ref(&failure));
    }
    asks.status = ThreadStatus::Idle;
    d.app.0.upsert(vec![asks]);
    settle(&mut d);
    save(&mut d, "header-child-failed");
    assert!(header(&mut d, t("item.failed")));
    // The core tells every window that somebody has seen it.
    failed.unseen_failure_id = None;
    d.app.0.upsert(vec![failed]);
    settle(&mut d);
    assert!(!header(&mut d, t("item.failed")));
    assert_eq!(send(&mut d, &mut rx), Vec::<Value>::new());
}

/// Puts the step that started a child into the conversation.
fn start(d: &mut Driver<Page>, ordinal: u64, child: &arco_proto::ThreadSummary) {
    let step = json!({"id":child.id,"ordinal":ordinal,"type":"tool_call","callId":child.native_id,
        "kind":"agent","name":"arco_start_child","title":child.title,"status":"completed",
        "content":[],"locations":[],"childThreadIds":[child.id]});
    let app = &mut d.app.0;
    app.set_item(serde_json::from_value(step).unwrap());
    app.upsert(vec![child.clone()]);
}

/// Neither the card nor what comes and goes above the message takes the keyboard away.
#[test]
fn typing_goes_on_while_the_card_of_a_child_changes() {
    let (mut d, _rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    d.app.0.product.composer.request_focus = true;
    settle(&mut d);
    let states = ["running", "idle", "awaiting_input", "error"];
    for (status, word) in states.into_iter().zip(["一", "二", "三", "四"]) {
        // With its first step the turn has no end, and a line above the message says so.
        start(&mut d, 999, &hosted(&parent, README, status));
        settle(&mut d);
        let line = "历史记录缺少结束信息";
        let shown = |(_, node): (_, cpui::accesskit::Node)| node.value() == Some(line);
        assert!(d.nodes().into_iter().any(shown));
        assert!(d.app.0.product.composer.focused, "{status}");
        d.type_text(word);
    }
    let draft = &d.app.0.drafts[&parent];
    assert!(draft.contains("一二三四"), "{draft}");
}

/// A child ends under the pointer. What was pressed there is gone, and no other takes its place.
#[test]
fn a_press_on_the_card_of_one_child_never_stops_the_next() {
    let (mut d, mut rx) = existing_picker(true);
    let parent = d.app.0.selected.clone();
    let mut first = hosted(&parent, WORDS, "running");
    start(&mut d, 998, &first);
    start(&mut d, 999, &hosted(&parent, README, "running"));
    settle(&mut d);
    let stop = crate::test_driver::center(&d.node(Role::Button, t("item.stopChild")));
    let press = |d: &mut Driver<Page>, down: bool| {
        d.ctx.input.pointer = Some(stop);
        (d.ctx.input.pressed, d.ctx.input.released, d.ctx.input.down) = (down, !down, down);
        d.frame();
    };
    press(&mut d, true);
    first.status = ThreadStatus::Idle;
    d.app.0.upsert(vec![first]);
    d.frame();
    rpcs(&mut rx);
    press(&mut d, false);
    settle(&mut d);
    let calls = rpcs(&mut rx);
    let stopped = |(_, name, _): &(u64, &str, Value)| *name == "threads.interrupt";
    assert!(!calls.iter().any(stopped), "{calls:?}");
    assert!(d.app.0.selected == parent, "it opens nothing either");
}
