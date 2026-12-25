use std::{
    collections::{HashMap, VecDeque},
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
    /// The client opened a thread without its images, so its events leave them out as well.
    defer_images: bool,
    pub(super) search_cancel: Option<arco_agent_api::blocking::Cancellation>,
    /// Set on the socket's own connection, so `app.presence` knows which client it describes.
    pub(super) presence: Option<u64>,
    subscriptions: HashMap<String, Subscription>,
    side_chat: Slot,
}

struct Subscription {
    thread: Arc<Thread>,
    seq: u64,
    last_delta: Option<(String, bool)>,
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

impl Connection {
    pub(super) fn prepare_side_chat(&mut self, params: Value) -> Result<Question> {
        self.side_chat.prepare(parse(params)?)
    }

    pub(super) fn accepts(&mut self, event: &ServerEvent) -> bool {
        let newer = matches!(
            event,
            ServerEvent::SignInChanged { .. } | ServerEvent::HarnessesUpdated { .. }
        );
        if !self.hello || newer && self.old_events {
            return false;
        }
        if let ServerEvent::Thread { thread_id, seq, .. } = event {
            let Some(subscription) = self.subscriptions.get_mut(thread_id) else {
                return false;
            };
            if *seq <= subscription.seq {
                return false;
            }
            subscription.seq = *seq;
        }
        if let ServerEvent::ThreadsRemoved { thread_ids } = event {
            for id in thread_ids {
                self.subscriptions.remove(id);
            }
        }
        true
    }

    /// An accepted event as this client reads it.
    pub(super) fn event(&mut self, event: Arc<ServerEvent>) -> Arc<ServerEvent> {
        if self.tool_summaries
            && let ServerEvent::Thread {
                thread_id,
                seq,
                event: change,
            } = &*event
            && let Some(sub) = self.subscriptions.get_mut(thread_id)
            && let Some(summary) =
                summary_event(change, &mut sub.last_delta, |id| sub.thread.is_tool(id))
        {
            return Arc::new(ServerEvent::Thread {
                thread_id: thread_id.clone(),
                seq: *seq,
                event: summary,
            });
        }
        if self.defer_images {
            crate::transcript::live::without_images(event)
        } else {
            event
        }
    }

    fn subscribe(&mut self, id: String, thread: Arc<Thread>, seq: u64) {
        thread.add_subscriber();
        self.subscriptions.insert(
            id,
            Subscription {
                thread,
                seq,
                last_delta: None,
            },
        );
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
        self.defer_images |= completed.defer_images;
        for (id, subscription) in completed.subscriptions {
            match subscription.thread.events_after(subscription.seq) {
                Some(events) => {
                    if let Some(replay) = &mut replay {
                        replay.extend(events);
                    }
                }
                None => replay = None,
            }
            self.subscriptions.insert(id, subscription);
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

pub(super) async fn dispatch(
    state: &Arc<HttpState>,
    client: &Client,
    connection: &mut Connection,
    request: RpcRequest,
) -> Response {
    let id = request.id;
    let delivery = matches!(client, Client::Relay(_))
        && matches!(request.method.as_str(), "threads.start" | "threads.send");
    let future = async {
        let result = call(state, client, connection, request).await;
        Response::new(id, result)
    };
    if let Client::Relay(principal) = client {
        super::relay::encoding::scoped(
            state.auth.relay.memory.device(&principal.id),
            id,
            delivery,
            future,
        )
        .await
    } else {
        future.await
    }
}

pub(super) async fn answer_side_chat(
    core: &Arc<crate::Core>,
    id: u64,
    question: Result<Question>,
) -> Response {
    let result = match question {
        Ok(question) => question.run(core).await.and_then(output),
        Err(error) => Err(error),
    };
    Response::new(id, result)
}

pub(super) async fn relay_open(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
) -> Result<Output> {
    let snapshot = open_thread(core, connection, params).await?;
    let subscription = connection
        .subscriptions
        .get(&snapshot.thread.id)
        .ok_or_else(|| crate::not_found("Unknown thread"))?;
    let actions = subscription.thread.relay_actions()?;
    super::relay::encoding::open(&RelayThreadOpenResult { snapshot, actions })
}

/// `threads.open` without the JSON step: the snapshot, with the connection subscribed after it.
pub(super) async fn open_thread(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
) -> Result<ThreadOpenResult> {
    let params: ThreadOpenParams = parse(params)?;
    let (mut snapshot, thread) = core
        .open_with_output(
            &params.thread_id,
            params.limit,
            connection.tool_output(params.defer_terminal_output),
        )
        .await?;
    if params.defer_images == Some(true) {
        crate::transcript::page::leave_out_images(&mut snapshot.items);
        connection.defer_images = true;
    }
    connection.subscribe(params.thread_id, thread, snapshot.seq);
    core.follow_if_open(&snapshot.thread.id);
    Ok(snapshot)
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
        assert!(connection.accepts(&ServerEvent::AppResync {}));
        assert_eq!(connection.accepts(&sign_in), !old_events);
        assert_eq!(connection.accepts(&harnesses), !old_events);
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
