use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use arco_agent_api::{AgentError, Result};
use arco_proto::{PROTOCOL_VERSION, rpc::*};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, value::RawValue};
use tokio::sync::watch;

use super::{
    HttpState,
    auth::{self, Client},
};
use crate::{
    bad_request, files, internal,
    service::{check_project_path, in_project},
    sessions::Thread,
    sessions::side_chat::{Question, Slot},
};

#[derive(Default)]
pub(super) struct Connection {
    pub(super) hello: bool,
    pub(super) device: auth::DeviceInfo,
    /// The client behind this relay circuit reads packets in raw deflate.
    pub(super) deflate: bool,
    /// A client's second connection, which reads content and takes no events.
    pub(super) content_only: bool,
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
    /// A paired device may ask side questions like the desktop, as it may send a turn. It gets
    /// the same remote visibility check as other thread requests before a handle is reserved.
    pub(super) fn prepare_side_chat(
        &mut self,
        core: &crate::Core,
        client: &Client,
        params: Value,
    ) -> Result<Question> {
        if client.remote() && restricted(core, &params) {
            return Err(crate::not_found("Unknown thread"));
        }
        self.side_chat.prepare(parse(params)?)
    }

    pub(super) fn accepts(&mut self, event: &ServerEvent) -> bool {
        if !self.hello {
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
    pub(super) fn event(&self, event: Arc<ServerEvent>) -> Arc<ServerEvent> {
        if self.defer_images {
            crate::transcript::live::without_images(event)
        } else {
            event
        }
    }

    fn subscribe(&mut self, id: String, thread: Arc<Thread>, seq: u64) {
        thread.add_subscriber();
        self.subscriptions.insert(id, Subscription { thread, seq });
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

pub(super) fn restricted(core: &crate::Core, p: &Value) -> bool {
    ["threadId", "parentId"]
        .into_iter()
        .filter_map(|field| p[field].as_str())
        .any(|id| core.private_candidate(id))
}

pub(super) fn paired_event(core: &crate::Core, event: &ServerEvent) -> bool {
    match event {
        ServerEvent::Thread { thread_id, .. } | ServerEvent::AppNavigate { thread_id } => {
            !core.private_candidate(thread_id)
        }
        ServerEvent::ThreadCompleted { thread } => !core.private_summary(thread),
        ServerEvent::ThreadsUpserted { threads } => {
            !threads.iter().any(|thread| core.private_summary(thread))
        }
        ServerEvent::ThreadsRemoved { thread_ids } => {
            !thread_ids.iter().any(|id| core.private_candidate(id))
        }
        // The same folder check as workflows.list and workflows.get.
        ServerEvent::WorkflowUpdated { run } => core.workflow_event_allowed(Path::new(&run.cwd)),
        // Whoever has the page or code of a sign-in could finish it with another account.
        ServerEvent::SignInChanged { .. } => false,
        _ => true,
    }
}

pub(super) async fn dispatch(
    state: &HttpState,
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
            params.defer_terminal_output == Some(true),
        )
        .await?;
    if params.defer_images == Some(true) {
        crate::transcript::page::leave_out_images(&mut snapshot.items);
        connection.defer_images = true;
    }
    connection.subscribe(params.thread_id, thread, snapshot.seq);
    Ok(snapshot)
}

/// `threads.items` without the JSON step.
pub(super) async fn thread_items(
    core: &Arc<crate::Core>,
    params: Value,
) -> Result<ThreadItemsResult> {
    let params: ThreadItemsParams = parse(params)?;
    let defer_images = params.defer_images == Some(true);
    let mut page = core.thread_page(params).await?;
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

async fn checked_cwd(state: &HttpState, cwd: &str) -> Result<String> {
    Ok(remote_path(state, Path::new(cwd))
        .await?
        .to_string_lossy()
        .into_owned())
}

async fn workspace_cwd(state: &HttpState, client: &Client, cwd: &str) -> Result<PathBuf> {
    let path = Path::new(cwd);
    if client.remote() {
        remote_path(state, path).await
    } else {
        Ok(path.to_owned())
    }
}

fn authorized_directory(
    core: &crate::Core,
    path: &Path,
) -> Result<(PathBuf, Vec<arco_proto::Project>)> {
    let path = files::directory(path).map_err(|_| {
        AgentError::new(
            ErrorCode::Unauthorized,
            "Path is outside known project roots",
        )
    })?;
    let roots = core.projects()?;
    check_project_path(&path, &roots)?;
    Ok((path, roots))
}

async fn remote_path(state: &HttpState, path: &Path) -> Result<PathBuf> {
    let path = path.to_owned();
    off_runtime(&state.core, move |core| {
        authorized_directory(core, &path).map(|(path, _)| path)
    })
    .await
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

#[path = "rpc/dispatch.rs"]
mod dispatch;
use dispatch::*;
