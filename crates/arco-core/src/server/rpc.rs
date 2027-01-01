use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use arco_agent_api::{AgentError, Result};
use arco_proto::{PROTOCOL_VERSION, ThreadEvent, rpc::*};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, value::RawValue};
use tokio::sync::watch;

use super::{
    HttpState,
    auth::{self, Client},
};
use crate::{
    bad_request, files, internal,
    sessions::Thread,
    sessions::side_chat::{Question, Slot},
    transcript::page::{ToolOutput, tool_summary},
};

#[derive(Default)]
pub(super) struct Connection {
    pub(super) hello: bool,
    pub(super) device: auth::DeviceInfo,
    /// The client behind this relay circuit reads packets in raw deflate.
    pub(super) deflate: bool,
    pub(super) tool_summaries: bool,
    /// A client's second connection, which reads content and takes no events.
    pub(super) content_only: bool,
    /// A client behind a relay that did not say it passes over events it does not know. An older one
    /// gives up the connection on them.
    pub(super) old_events: bool,
    pub(super) search_cancel: Option<arco_agent_api::blocking::Cancellation>,
    /// Set on the socket's own connection, so `app.presence` knows which client it describes.
    pub(super) presence: Option<u64>,
    subscriptions: HashMap<String, Subscription>,
    side_chat: Slot,
}

struct Subscription {
    thread: Arc<Thread>,
    seq: u64,
    /// Only an explicit open chooses the image policy. A rollback keeps the previous choice.
    defer_images: Option<bool>,
    last_delta: Option<(String, bool)>,
}
impl Subscription {
    fn new(thread: Arc<Thread>, seq: u64, defer_images: Option<bool>) -> Self {
        thread.add_subscriber();
        Self {
            thread,
            seq,
            defer_images,
            last_delta: None,
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.thread.remove_subscriber();
    }
}

type MessageKey = (String, String);
type StartOutcome = Option<Result<String>>;
type StartReceipt = watch::Receiver<StartOutcome>;

#[derive(Default)]
pub(super) struct StartReceipts(Mutex<VecDeque<(MessageKey, StartReceipt)>>);

impl StartReceipts {
    fn reserve(
        &self,
        key: MessageKey,
        recover_only: bool,
    ) -> Result<(StartReceipt, Option<watch::Sender<StartOutcome>>)> {
        const MAX_RECEIPTS: usize = 256;
        let mut receipts = self.0.lock().unwrap();
        if let Some((_, receipt)) = receipts.iter().find(|(existing, _)| existing == &key) {
            return Ok((receipt.clone(), None));
        }
        if recover_only {
            return Err(delivery_unknown());
        }
        if receipts.len() == MAX_RECEIPTS {
            let finished = receipts
                .iter()
                .position(|(_, receipt)| {
                    receipt.borrow().is_some() || receipt.has_changed().is_err()
                })
                .ok_or_else(|| {
                    AgentError::new(ErrorCode::Busy, "Too many pending thread starts")
                })?;
            receipts.remove(finished);
        }
        let (sender, receipt) = watch::channel(None);
        receipts.push_back((key, receipt.clone()));
        Ok((receipt, Some(sender)))
    }
}

fn delivery_unknown() -> AgentError {
    AgentError::new(
        ErrorCode::DeliveryUnknown,
        "Arco could not confirm delivery. Check the thread history before sending again.",
    )
}

fn client_message_key(
    client: &Client,
    id: Option<String>,
    recover_only: bool,
) -> Result<Option<MessageKey>> {
    let id = id.filter(|id| !id.is_empty());
    if id.as_ref().is_some_and(|id| id.len() > 128) {
        return Err(bad_request("Client message ID is too long"));
    }
    if recover_only && id.is_none() {
        return Err(bad_request(
            "A client message ID is required to recover delivery",
        ));
    }
    Ok(id.map(|id| (client.device_key().to_owned(), id)))
}

pub(super) enum SideRequest {
    Ask(Question),
    Control(tokio::sync::oneshot::Receiver<Result<()>>),
}

impl Connection {
    pub(super) fn prepare_side_chat(&mut self, method: &str, params: Value) -> Result<SideRequest> {
        if method == "threads.controlSideChat" {
            self.side_chat
                .control(parse(params)?)
                .map(SideRequest::Control)
        } else {
            self.side_chat.prepare(parse(params)?).map(SideRequest::Ask)
        }
    }

    /// Apply the same subscription filter and projection to live and replayed events.
    pub(super) fn event(&mut self, event: Arc<ServerEvent>) -> Option<Arc<ServerEvent>> {
        let newer = matches!(
            &*event,
            ServerEvent::SignInChanged { .. }
                | ServerEvent::HarnessesUpdated { .. }
                | ServerEvent::SettingsChanged { .. }
        );
        if !self.hello || newer && self.old_events {
            return None;
        }
        if let ServerEvent::Thread {
            thread_id,
            seq,
            event: change,
        } = &*event
        {
            let sub = self.subscriptions.get_mut(thread_id)?;
            if *seq <= sub.seq {
                return None;
            }
            sub.seq = *seq;
            if self.tool_summaries
                && let Some(summary) =
                    summary_event(change, &mut sub.last_delta, |id| sub.thread.is_tool(id))
            {
                return Some(Arc::new(ServerEvent::Thread {
                    thread_id: thread_id.clone(),
                    seq: *seq,
                    event: summary,
                }));
            }
            if sub.defer_images == Some(true) {
                return Some(crate::transcript::live::without_images(event));
            }
        } else if let ServerEvent::ThreadsRemoved { thread_ids } = &*event {
            for id in thread_ids {
                self.subscriptions.remove(id);
            }
        }
        Some(event)
    }

    fn subscribe(&mut self, id: String, thread: Arc<Thread>, seq: u64) {
        self.subscriptions
            .insert(id, Subscription::new(thread, seq, None));
    }

    fn tool_output(&self, defer: Option<bool>) -> ToolOutput {
        if self.tool_summaries {
            ToolOutput::Summary
        } else {
            (defer == Some(true)).into()
        }
    }

    pub(super) fn merge(&mut self, completed: Self) -> Option<Vec<Arc<ServerEvent>>> {
        let mut replay = Some(Vec::new());
        for (id, mut subscription) in completed.subscriptions {
            let slot = self.subscriptions.entry(id);
            let mut after = subscription.seq;
            if let Entry::Occupied(current) = &slot {
                let previous = current.get();
                subscription.defer_images = subscription.defer_images.or(previous.defer_images);
                // Another pane can still be waiting for an event included in the new snapshot.
                if Arc::ptr_eq(&previous.thread, &subscription.thread) {
                    after = after.min(previous.seq);
                }
            }
            if let Some(buffer) = &mut replay {
                match subscription.thread.events_after(after) {
                    Some(events) => {
                        subscription.seq = after;
                        if buffer.is_empty() {
                            *buffer = events;
                        } else {
                            buffer.extend(events);
                        }
                    }
                    None => replay = None,
                }
            }
            slot.insert_entry(subscription);
        }
        replay
    }
}

// Live and replayed events use the same projection. The wire delta has no kind.
fn summary_event(
    change: &ThreadEvent,
    last: &mut Option<(String, bool)>,
    is_tool: impl FnOnce(&str) -> bool,
) -> Option<ThreadEvent> {
    match change {
        ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
            let summary = tool_summary(item);
            *last = Some((item.id.clone(), summary.is_some()));
            let item = summary?;
            Some(if matches!(change, ThreadEvent::ItemAdded { .. }) {
                ThreadEvent::ItemAdded { item }
            } else {
                ThreadEvent::ItemUpdated { item }
            })
        }
        ThreadEvent::TextDelta { item_id, .. } => {
            if last.as_ref().is_none_or(|(id, _)| id != item_id) {
                *last = Some((item_id.clone(), is_tool(item_id)));
            }
            matches!(last, Some((_, true))).then(|| ThreadEvent::TextDelta {
                item_id: item_id.clone(),
                delta: String::new(),
            })
        }
        _ => None,
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Output {
    Json(Box<RawValue>),
    #[serde(skip)]
    Packet(super::relay::encoding::Packet),
}

#[derive(Serialize)]
pub(super) struct Response {
    pub(super) id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<Output>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<RpcError>,
}

impl Response {
    pub(super) fn new(id: u64, result: Result<Output>) -> Self {
        match result {
            Ok(result) => Self {
                id,
                result: Some(result),
                error: None,
            },
            Err(error) => Self {
                id,
                result: None,
                error: Some(error.into()),
            },
        }
    }
}

// The operation has already succeeded by the time the relay encodes its reply.
// A full buffer here must not look like a rejection before the operation ran.
fn needs_relay_receipt(method: &str, params: &Value) -> bool {
    match method {
        "workflows.startSpecialist"
        | "workflows.sendResult"
        | "threads.start"
        | "threads.send"
        | "threads.rollback" => true,
        "threads.rewindFiles" => params["dryRun"] != true,
        _ => false,
    }
}

pub(super) async fn dispatch(
    state: &Arc<HttpState>,
    client: &Client,
    connection: &mut Connection,
    request: RpcRequest,
) -> Response {
    let id = request.id;
    let delivery =
        matches!(client, Client::Relay(_)) && needs_relay_receipt(&request.method, &request.params);
    let future = async {
        let result = call(state, client, connection, request).await;
        Response::new(id, result)
    };
    if let Client::Relay(principal) = client {
        super::relay::encoding::scoped(principal.budget.clone(), id, delivery, future).await
    } else {
        future.await
    }
}

pub(super) async fn answer_side_chat(
    core: &Arc<crate::Core>,
    id: u64,
    question: Result<SideRequest>,
) -> Response {
    let result = match question {
        Ok(SideRequest::Ask(question)) => question.run(core).await.and_then(output),
        Ok(SideRequest::Control(reply)) => reply
            .await
            .unwrap_or_else(|_| {
                Err(AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    "The side question ended before confirmation",
                ))
            })
            .and_then(|()| output(Empty {})),
        Err(error) => Err(error),
    };
    Response::new(id, result)
}

pub(super) async fn relay_open(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
) -> Result<Output> {
    open_with_reply(core, connection, params, |snapshot, thread| {
        let actions = thread.relay_actions()?;
        super::relay::encoding::open(&RelayThreadOpenResult { snapshot, actions })
    })
    .await
}

/// `threads.open` without the JSON step: the snapshot, with the connection subscribed after it.
pub(super) async fn open_thread(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
) -> Result<ThreadOpenResult> {
    open_with_reply(core, connection, params, |snapshot, _| Ok(snapshot)).await
}

/// A failed reply must not replace the client's cursor or image policy.
async fn open_with_reply<T>(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
    reply: impl FnOnce(ThreadOpenResult, &Thread) -> Result<T>,
) -> Result<T> {
    let params: ThreadOpenParams = parse(params)?;
    let (mut snapshot, thread, opening) = core
        .open_for_subscription(
            &params.thread_id,
            params.limit,
            connection.tool_output(params.defer_terminal_output),
        )
        .await?;
    let defer_images = params.defer_images == Some(true);
    if defer_images {
        crate::transcript::page::leave_out_images(&mut snapshot.items);
    }
    // Opening can already have started a child listener. The guard releases it on error.
    let subscription = Subscription::new(thread, snapshot.seq, Some(defer_images));
    drop(opening);
    let result = reply(snapshot, &subscription.thread)?;
    core.follow_if_open(&params.thread_id);
    connection
        .subscriptions
        .insert(params.thread_id, subscription);
    Ok(result)
}

/// `threads.items` without the JSON step.
pub(super) async fn thread_items(
    core: &Arc<crate::Core>,
    connection: &Connection,
    params: Value,
) -> Result<ThreadItemsResult> {
    let params: ThreadItemsParams = parse(params)?;
    let defer_images = params.defer_images == Some(true);
    let output = connection.tool_output(params.defer_terminal_output);
    let mut page = core.thread_page_with_output(params, output).await?;
    if defer_images {
        crate::transcript::page::leave_out_images(&mut page.items);
    }
    Ok(page)
}

/// Runs a synchronous index or state call on the blocking pool. These calls wait for the index
/// writer, which a history pass holds for whole transactions, and would otherwise stall a runtime
/// worker that also serves trivial replies.
async fn off_runtime<T: Send + 'static>(
    core: &Arc<crate::Core>,
    work: impl FnOnce(&crate::Core) -> Result<T> + Send + 'static,
) -> Result<T> {
    let core = core.clone();
    tokio::task::spawn_blocking(move || work(&core))
        .await
        .map_err(internal)?
}

/// Finishes a change that takes more than one step even if the client that asked for it leaves, as
/// one on another device can at any time.
async fn finish<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    tokio::spawn(work).await.map_err(internal)?
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T> {
    let params = if params.is_null() {
        Value::Object(Default::default())
    } else {
        params
    };
    serde_json::from_value(params)
        .map_err(|error| bad_request(format!("Invalid parameters: {error}")))
}

#[cfg(test)]
#[test]
fn voice_model_params_allow_legacy_and_targeted_requests() {
    use serde_json::json;

    for params in [Value::Null, json!({}), json!({"modelId": null})] {
        assert!(
            parse::<VoiceModelParams>(params)
                .unwrap()
                .model_id
                .is_none()
        );
    }
    let params = parse::<VoiceModelParams>(json!({"modelId": "qwen3-asr"})).unwrap();
    assert_eq!(params.model_id.as_deref(), Some("qwen3-asr"));
}

#[cfg(test)]
#[test]
fn an_older_client_behind_a_relay_gets_no_event_that_it_gives_up_on() {
    let sign_in = ServerEvent::SignInChanged {
        agent_id: "claude".into(),
        sign_in: None,
    };
    let harnesses = Vec::new();
    let harnesses = ServerEvent::HarnessesUpdated { harnesses };
    for old_events in [true, false] {
        let mut connection = Connection {
            hello: true,
            old_events,
            ..Connection::default()
        };
        let mut accepts = |event| connection.event(Arc::new(event)).is_some();
        assert!(accepts(ServerEvent::AppResync {}));
        assert_eq!(accepts(sign_in.clone()), !old_events);
        assert_eq!(accepts(harnesses.clone()), !old_events);
        assert_eq!(accepts(ServerEvent::SettingsChanged {}), !old_events);
    }
}

#[cfg(test)]
#[tokio::test]
async fn relay_history_edits_with_no_room_for_the_receipt_are_not_safe_to_retry() {
    use super::relay::encoding;
    use serde_json::json;

    let budget = arco_relay_client::memory::Pool::default().device("test");
    let mut held = budget.lease();
    held.reserve(2 * arco_relay_channel::LIMIT).unwrap();
    for (method, params, expected) in [
        ("threads.rollback", json!({}), ErrorCode::DeliveryUnknown),
        ("threads.rewindFiles", json!({}), ErrorCode::DeliveryUnknown),
        (
            "threads.rewindFiles",
            json!({"dryRun":false}),
            ErrorCode::DeliveryUnknown,
        ),
        (
            "threads.rewindFiles",
            json!({"dryRun":true}),
            ErrorCode::Busy,
        ),
    ] {
        let delivery = needs_relay_receipt(method, &params);
        let reply =
            encoding::scoped(budget.clone(), 1, delivery, async { output("applied") }).await;
        assert_eq!(reply.err().unwrap().code, expected, "{method} {params}");
    }
}

#[cfg(test)]
#[tokio::test]
async fn reopening_on_a_second_pane_keeps_the_first_panes_pending_event() {
    let (_root, state, _stop) = super::desktop_tests::fixture();
    state
        .core
        .sessions
        .insert_test_status(&state.core, "shared", arco_proto::ThreadStatus::Idle);
    let id = "codex:shared";
    let actor = state.core.sessions.get(id).unwrap();
    let mut live = Connection {
        hello: true,
        ..Default::default()
    };
    live.subscribe(id.into(), actor.clone(), actor.header().seq);
    actor.overlay_changed();
    let mut second = Connection::default();
    second.subscribe(id.into(), actor.clone(), actor.header().seq);
    let [pending]: [_; 1] = live.merge(second).unwrap().try_into().unwrap();
    assert!(live.event(pending.clone()).is_some());
    assert!(live.event(pending).is_none());
    assert_eq!(actor.subscriber_count(), 1);
}

#[cfg(test)]
#[tokio::test]
async fn a_failed_relay_reopen_keeps_the_subscription_and_image_choice() {
    use super::relay::encoding;
    use serde_json::json;
    let (_root, state, _stop) = super::desktop_tests::fixture();
    state
        .core
        .sessions
        .insert_test_status(&state.core, "images", arco_proto::ThreadStatus::Idle);
    let id = "codex:images";
    let actor = state.core.sessions.get(id).unwrap();
    let mut first = Connection::default();
    let refused: Result<()> = open_with_reply(
        &state.core,
        &mut first,
        json!({"threadId":id}),
        |_, thread| {
            assert_eq!(thread.subscriber_count(), 1);
            Err(bad_request("Could not encode the reply"))
        },
    )
    .await;
    assert!(refused.is_err() && first.subscriptions.is_empty());
    assert_eq!(actor.subscriber_count(), 0);
    let mut live = Connection {
        hello: true,
        ..Default::default()
    };
    open_thread(
        &state.core,
        &mut live,
        json!({"threadId":id,"deferImages":true}),
    )
    .await
    .unwrap();
    live.subscriptions.get_mut(id).unwrap().seq = 42;
    let budget = arco_relay_client::memory::Pool::default().device("test");
    let mut held = budget.lease();
    held.reserve(2 * arco_relay_channel::LIMIT).unwrap();
    let mut request = Connection::default();
    let result = encoding::scoped(
        budget,
        1,
        false,
        relay_open(
            &state.core,
            &mut request,
            json!({"threadId":id,"deferImages":false}),
        ),
    )
    .await;
    assert!(matches!(result, Err(e) if e.code == ErrorCode::Busy));
    assert!(request.subscriptions.is_empty());
    live.merge(request).unwrap();
    assert_eq!(live.subscriptions[id].seq, 42);
    assert_eq!(live.subscriptions[id].defer_images, Some(true));
    assert_eq!(actor.subscriber_count(), 1);
}

#[tokio::test]
async fn asking_for_a_start_receipt_does_not_subscribe() {
    use serde_json::json;

    let (_root, state, _stop) = super::desktop_tests::fixture();
    let idle = arco_proto::ThreadStatus::Idle;
    (state.core.sessions).insert_test_status(&state.core, "started", idle);
    let client = Client::Local {
        token_hash: String::new(),
    };
    let key = client_message_key(&client, Some("message".into()), false);
    let (_receipt, sender) = state.starts.reserve(key.unwrap().unwrap(), false).unwrap();
    sender
        .unwrap()
        .send_replace(Some(Ok("codex:started".into())));
    let mut connection = Connection {
        hello: true,
        ..Connection::default()
    };
    let progress = Arc::new(ServerEvent::Thread {
        thread_id: "codex:started".into(),
        seq: 1,
        event: ThreadEvent::Queue {
            messages: Vec::new(),
        },
    });
    // The same request without `recoverOnly` is an ordinary start that was repeated.
    for recover_only in [true, false] {
        let request = RpcRequest {
            id: 1,
            method: "threads.start".into(),
            params: json!({"agentId":"codex","cwd":"","content":[],"options":{},
                "clientMessageId":"message","recoverOnly":recover_only}),
        };
        let response = dispatch(&state, &client, &mut connection, request).await;
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(
            response["result"]["thread"]["id"], "codex:started",
            "{response}"
        );
        assert_eq!(connection.event(progress.clone()).is_some(), !recover_only);
    }
}

fn output(value: impl Serialize) -> Result<Output> {
    if super::relay::encoding::LIMITED.try_with(|_| ()).is_ok() {
        return super::relay::encoding::result(&value);
    }
    serde_json::value::to_raw_value(&value)
        .map(Output::Json)
        .map_err(internal)
}

fn empty() -> Result<Output> {
    output(Empty::default())
}

#[cfg(test)]
mod tool_cards {
    use super::*;
    use arco_proto::{Item, ItemKind};
    use serde_json::json;

    fn card() -> Item {
        serde_json::from_value(json!({
            "id":"tool","ordinal":1,"turnId":"turn","type":"tool_call","callId":"cmd",
            "kind":"execute","title":"run","status":"in_progress","name":"run",
            "input":{"arg":"arg"},"output":{"text":"raw"},"content":[{"type":"text","text":"body"}],
            "locations":[],"childThreadIds":["child"]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn deferred_images_share_long_text_events_and_isolate_raw_images() {
        let (_root, state, _stop) = super::super::desktop_tests::fixture();
        state.core.sessions.insert_test_status(
            &state.core,
            "images",
            arco_proto::ThreadStatus::Idle,
        );
        let id = "codex:images";
        let mut connection = Connection {
            hello: true,
            ..Default::default()
        };
        let thread = state.core.sessions.get(id).unwrap();
        connection
            .subscriptions
            .insert(id.into(), Subscription::new(thread, 0, Some(true)));
        let event = |seq, output| {
            let mut item = card();
            let ItemKind::ToolCall(tool) = &mut item.kind else {
                unreachable!()
            };
            tool.output = Some(output);
            Arc::new(ServerEvent::Thread {
                thread_id: id.into(),
                seq,
                event: ThreadEvent::ItemUpdated { item },
            })
        };
        let large = "A".repeat(8 * 1024 + 4);
        let text = event(
            1,
            json!({"content":[{"mimeType":"text/plain","data":large}, {"text":large}]}),
        );
        assert!(Arc::ptr_eq(&text, &connection.event(text.clone()).unwrap()));

        let image = event(
            2,
            json!({"content":[{"media_type":"image/png","base64":large}]}),
        );
        let projected = connection.event(image.clone()).unwrap();
        assert!(!Arc::ptr_eq(&image, &projected));
        let payload = |frame: &ServerEvent| {
            json!(frame)["data"]["event"]["item"]["output"]["content"][0]["base64"].take()
        };
        assert_eq!(payload(&image), large);
        assert_eq!(payload(&projected), "[6 KB image]");
    }

    #[test]
    fn mixed_summaries_match_the_visible_parts_after_every_event() {
        let mut last = None;
        let mut seed = 17_u64;
        let mut original = card();
        let mut expected = original.clone();
        let ItemKind::ToolCall(tool) = &mut expected.kind else {
            unreachable!()
        };
        tool.input = None;
        tool.output = None;
        tool.content.clear();
        for seq in 0..256 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let index = (seed >> 32) % 5;
            let delta = "word".repeat(index as usize + 1);
            let mut event = match index {
                0 => ThreadEvent::ItemAdded {
                    item: original.clone(),
                },
                1 => ThreadEvent::ItemUpdated {
                    item: original.clone(),
                },
                2 => ThreadEvent::TextDelta {
                    item_id: "tool".into(),
                    delta,
                },
                _ => ThreadEvent::TextDelta {
                    item_id: format!("message-{index}"),
                    delta,
                },
            };
            let actual = summary_event(&event, &mut last, |id| id == "tool")
                .unwrap_or_else(|| event.clone());
            match &mut event {
                ThreadEvent::TextDelta { item_id, delta } if item_id == "tool" => {
                    let ItemKind::ToolCall(tool) = &mut original.kind else {
                        unreachable!()
                    };
                    tool.append_output(delta);
                    delta.clear();
                }
                ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
                    *item = expected.clone();
                }
                _ => {}
            }
            assert_eq!(actual, event, "seq={seq}");
            assert_eq!(tool_summary(&original).as_ref(), Some(&expected));
        }
    }
}

#[path = "rpc/dispatch.rs"]
mod dispatch;
use dispatch::*;
