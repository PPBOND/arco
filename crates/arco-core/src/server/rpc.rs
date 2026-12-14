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
};

#[derive(Default)]
pub(super) struct Connection {
    pub(super) hello: bool,
    pub(super) search_cancel: Option<arco_agent_api::blocking::Cancellation>,
    /// Set on the socket's own connection, so `app.presence` knows which client it describes.
    pub(super) presence: Option<u64>,
    subscriptions: HashMap<String, Subscription>,
}

struct Subscription {
    thread: Arc<Thread>,
    seq: u64,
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

    fn subscribe(&mut self, id: String, thread: Arc<Thread>, seq: u64) {
        self.subscriptions.insert(id, Subscription { thread, seq });
    }

    pub(super) fn merge(&mut self, completed: Self) -> Option<Vec<Arc<ServerEvent>>> {
        let mut replay = Some(Vec::new());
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
pub(super) struct Response {
    pub(super) id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<RpcError>,
}

impl Response {
    pub(super) fn new(id: u64, result: Result<Box<RawValue>>) -> Self {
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
    Response::new(id, call(state, client, connection, request).await)
}

/// `threads.open` without the JSON step: the snapshot, with the connection subscribed after it.
pub(super) async fn open_thread(
    core: &Arc<crate::Core>,
    connection: &mut Connection,
    params: Value,
) -> Result<ThreadOpenResult> {
    let params: ThreadOpenParams = parse(params)?;
    let (snapshot, thread) = core
        .open_with_output(
            &params.thread_id,
            params.limit,
            params.defer_terminal_output == Some(true),
        )
        .await?;
    connection.subscribe(params.thread_id, thread, snapshot.seq);
    Ok(snapshot)
}

/// `threads.items` without the JSON step.
pub(super) async fn thread_items(
    core: &Arc<crate::Core>,
    params: Value,
) -> Result<ThreadItemsResult> {
    let params: ThreadItemsParams = parse(params)?;
    core.thread_page(params).await
}

async fn call(
    state: &HttpState,
    client: &Client,
    connection: &mut Connection,
    request: RpcRequest,
) -> Result<Box<RawValue>> {
    let core = &state.core;
    let params = request.params;
    let method = request.method.as_str();
    if !connection.hello && method != "app.hello" {
        return Err(bad_request("Call app.hello first"));
    }
    if client.remote() && restricted(core, &params) {
        return Err(crate::not_found("Unknown thread"));
    }
    match method {
        "app.hello" => {
            if connection.hello {
                return Err(bad_request("app.hello already completed"));
            }
            let params: HelloParams = parse(params)?;
            if params.protocol_version != PROTOCOL_VERSION {
                return Err(bad_request(format!(
                    "Expected protocol version {PROTOCOL_VERSION}"
                )));
            }
            connection.hello = true;
            output(core.app_info(client.remote()))
        }
        "app.ping" => empty(),
        "agents.list" => output(AgentsResult {
            agents: core.agents(false).await,
        }),
        "agents.refresh" => {
            let agents = core.agents(true).await;
            core.forget_cached_options();
            core.request_history_refresh();
            output(AgentsResult { agents })
        }
        "agents.authenticate" => {
            client.desktop()?;
            output(core.authenticate(parse(params)?).await?)
        }
        "agents.warmCodex" => {
            client.desktop()?;
            let _: Empty = parse(params)?;
            core.warm_codex().await?;
            empty()
        }
        "agents.options" => {
            let mut params: AgentOptionsParams = parse(params)?;
            if client.remote() {
                params.cwd = match params
                    .cwd
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(cwd) => Some(checked_cwd(state, cwd)?),
                    None => None,
                };
            }
            output(core.agent_options(params).await?)
        }
        "agents.mentions" => {
            let mut params: AgentMentionsParams = parse(params)?;
            if client.remote() {
                params.cwd = checked_cwd(state, &params.cwd)?;
            }
            output(core.agent_mentions(params).await?)
        }
        "projects.list" => output(ProjectsResult {
            projects: off_runtime(core, |core| core.projects()).await?,
        }),
        "projects.add" => {
            client.desktop()?;
            let params = parse(params)?;
            output(off_runtime(core, move |core| core.add_project(params)).await?)
        }
        "projects.remove" => {
            client.desktop()?;
            let params = parse(params)?;
            off_runtime(core, move |core| core.remove_project(params)).await?;
            empty()
        }
        "projects.update" => {
            let params = parse(params)?;
            output(off_runtime(core, move |core| core.update_project(params)).await?)
        }
        "threads.list" => {
            let params = parse(params)?;
            let mut page = off_runtime(core, move |core| core.threads(params)).await?;
            if client.remote() {
                page.threads.retain(|t| !core.private_summary(t));
                if page
                    .next_cursor
                    .as_deref()
                    .and_then(|c| serde_json::from_str::<(i64, String)>(c).ok())
                    .is_some_and(|(_, id)| core.private_candidate(&id))
                {
                    page.next_cursor = page
                        .threads
                        .last()
                        .map(|t| serde_json::to_string(&(t.updated_at, &t.id)))
                        .transpose()
                        .map_err(internal)?;
                }
            }
            output(page)
        }
        "threads.setDeleted" => {
            let params: ThreadSetDeletedParams = parse(params)?;
            if params.purge == Some(true) {
                client.desktop()?;
                if !params.deleted {
                    return Err(bad_request("Purge requires deleting the conversation"));
                }
                let core = core.clone();
                tokio::spawn(async move {
                    let summary = core
                        .indexed_thread(&params.thread_id)?
                        .ok_or_else(|| crate::not_found("Unknown thread"))?;
                    let agent = core.registry().get(&summary.agent_id)?;
                    if agent.history_edit_capabilities().delete_conversation != Some(true) {
                        return Err(bad_request(
                            "The agent cannot permanently delete conversations",
                        ));
                    }
                    core.thread(&params.thread_id).await?.purge().await
                })
                .await
                .map_err(internal)??;
            } else {
                let core = core.clone();
                tokio::task::spawn_blocking(move || core.set_thread_deleted(params))
                    .await
                    .map_err(internal)??;
            }
            empty()
        }
        "threads.active" => {
            let mut page = off_runtime(core, |core| core.active_threads()).await?;
            if client.remote() {
                page.threads.retain(|t| !core.private_summary(t));
            }
            output(page)
        }
        "threads.lookup" => {
            client.desktop()?;
            let params = parse(params)?;
            output(off_runtime(core, move |core| core.lookup_threads(params)).await?)
        }
        "threads.open" => output(open_thread(core, connection, params).await?),
        "threads.close" => {
            let params: ThreadIdParams = parse(params)?;
            connection.subscriptions.remove(&params.thread_id);
            empty()
        }
        "threads.items" => output(thread_items(core, params).await?),
        "threads.find" => {
            let params: ThreadFindParams = parse(params)?;
            if params.query.trim().is_empty() {
                output(ThreadFindResult {
                    matches: Vec::new(),
                })
            } else {
                output(core.find_in_thread(params).await?)
            }
        }
        "threads.start" => {
            let mut params: ThreadStartParams = parse(params)?;
            let recover_only = params.recover_only.unwrap_or_default();
            let key = client_message_key(client, params.client_message_id.take(), recover_only)?;
            if !recover_only && client.remote() && !params.cwd.trim().is_empty() {
                params.cwd = checked_cwd(state, &params.cwd)?;
            }
            let (summary, thread) = if let Some(key) = key {
                let (mut receipt, sender) = state.starts.reserve(key, recover_only)?;
                if let Some(sender) = sender {
                    let core = core.clone();
                    let mut stopping = state.stopping.clone();
                    tokio::spawn(async move {
                        let result = tokio::select! {
                            biased;
                            _ = stopping.wait_for(|stopping| *stopping) => {
                                Err(AgentError::new(ErrorCode::Busy, "Arco is shutting down"))
                            }
                            result = core.start(params) => result.map(|(summary, _)| summary.id),
                        };
                        sender.send_replace(Some(result));
                    });
                }
                let outcome = receipt
                    .wait_for(Option::is_some)
                    .await
                    .map_err(|_| delivery_unknown())?
                    .clone();
                let id = outcome.ok_or_else(delivery_unknown)??;
                let thread = core.thread(&id).await?;
                (thread.snapshot(Some(1)).thread, thread)
            } else {
                core.start(params).await?
            };
            connection.subscribe(summary.id.clone(), thread, 0);
            output(ThreadResult { thread: summary })
        }
        "threads.fork" => {
            let params: ThreadForkParams = parse(params)?;
            let (summary, thread) = core.fork_thread(params).await?;
            let seq = thread.snapshot(Some(1)).seq;
            connection.subscribe(summary.id.clone(), thread, seq);
            output(ThreadResult { thread: summary })
        }
        "threads.rollback" => {
            let (snapshot, thread) = core.rollback_thread(parse(params)?).await?;
            connection.subscribe(snapshot.thread.id.clone(), thread, snapshot.seq);
            output(snapshot)
        }
        "threads.rewindFiles" => output(core.rewind_thread_files(parse(params)?).await?),
        "threads.sideQuestion" => output(core.side_question(parse(params)?).await?),
        "conversations.capabilities" | "conversations.recoveryOptions" => {
            client.desktop()?;
            core.ledger_ready().await;
            output(core.conversation_health())
        }
        "conversations.recover" => {
            client.desktop()?;
            if params["confirmed"] != true || params["decision"] != "reset" {
                return Err(bad_request("Explicit reset decision required"));
            }
            let challenge = params["challenge"]
                .as_str()
                .ok_or_else(|| bad_request("Missing recovery challenge"))?;
            core.recover_ledger(challenge.to_owned()).await?;
            output(core.conversation_health())
        }
        "conversations.closeEstimate" => {
            client.desktop()?;
            let thread = params["threadId"]
                .as_str()
                .ok_or_else(|| bad_request("Missing member"))?
                .to_owned();
            let seq = params["seq"]
                .as_i64()
                .ok_or_else(|| bad_request("Missing operation"))?;
            let cost = params["expected"]
                .as_u64()
                .ok_or_else(|| bad_request("Missing estimated amount"))?;
            if params["confirmed"] != true {
                return Err(bad_request("Review the unmeasured charge first"));
            }
            core.close_estimate(thread.clone(), seq, cost).await?;
            output(core.conversation_usage(thread).await?)
        }
        "conversations.setModelBudget" => {
            client.desktop()?;
            let thread = params["threadId"]
                .as_str()
                .ok_or_else(|| bad_request("Missing thread"))?
                .to_owned();
            core.check_thread_visible(&thread)?;
            core.set_model_policy(parse(params)?).await?;
            output(core.conversation_usage(thread).await?)
        }
        "conversations.setBudget" => {
            client.desktop()?;
            let policy: arco_proto::conversation::Policy = parse(params)?;
            let id = policy.thread_id.clone();
            core.set_policy(policy).await?;
            output(core.conversation_usage(id).await?)
        }
        "conversations.resumeTakeover" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            core.thread(&params.thread_id)
                .await?
                .resume_takeover()
                .await?;
            empty()
        }
        "conversations.recoverEntry" => {
            client.desktop()?;
            let seq = params["seq"]
                .as_i64()
                .ok_or_else(|| bad_request("Missing held entry"))?;
            let discard = params["discard"] == true;
            let params: ThreadIdParams = parse(params)?;
            let blocks = core.recover_entry(params.thread_id, seq, discard).await?;
            output(core.recovery_payload(seq, blocks).await?)
        }
        "conversations.resume" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            core.thread(&params.thread_id)
                .await?
                .resume_stopped()
                .await?;
            empty()
        }
        "conversations.cachedCommands" => {
            client.desktop()?;
            output(core.composer_catalogue(parse(params)?)?)
        }
        "conversations.targets" => {
            client.desktop()?;
            let cwd = params["cwd"]
                .as_str()
                .ok_or_else(|| bad_request("Missing workspace"))?;
            output(core.targets(cwd))
        }
        "conversations.bindings" => {
            client.desktop()?;
            let params: ThreadLookupParams = parse(params)?;
            output(core.bindings(params.thread_ids).await?)
        }
        "conversations.timeline" => {
            client.desktop()?;
            output(core.timeline_page(parse(params)?).await?)
        }
        "conversations.activeMember" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            output(core.active_member(params.thread_id).await?)
        }
        "conversations.status" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            core.check_thread_visible(&params.thread_id)?;
            use arco_proto::conversation::{Phase, ReservationStatus};
            let thread = core
                .sessions
                .get(&params.thread_id)
                .ok_or_else(|| bad_request("Thread no longer open"))?;
            let phase = match thread
                .reservation
                .load(std::sync::atomic::Ordering::Acquire)
            {
                1 => Some(Phase::Queued),
                2 => Some(Phase::Held),
                3 => Some(Phase::Dispatching),
                4 => Some(Phase::Possible),
                5 => Some(Phase::Cancelled),
                _ => None,
            };
            output(ReservationStatus {
                thread_id: params.thread_id,
                phase,
            })
        }
        "conversations.cancel" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            let thread = core
                .sessions
                .get(&params.thread_id)
                .ok_or_else(|| bad_request("Thread no longer open"))?;
            if !thread.cancel_takeover() {
                return Err(AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    "Switch already dispatched. Interrupt requested, delivery is possible.",
                ));
            }
            empty()
        }
        "conversations.chooseRoute" => {
            client.desktop()?;
            let expected = params["expectedActive"]
                .as_str()
                .ok_or_else(|| bad_request("Expected active member required"))?
                .to_owned();
            let params: ThreadIdParams = parse(params)?;
            core.choose_route(params.thread_id, expected).await?;
            empty()
        }
        "conversations.prepareResend" => {
            client.desktop()?;
            if params["duplicateRiskAccepted"] != true
                || params["checkedHistory"] != true
                || params["chosenThreadId"] != params["threadId"]
            {
                return Err(bad_request(
                    "Review native history and explicitly choose the retry member",
                ));
            }
            let seq = params["seq"]
                .as_i64()
                .ok_or_else(|| bad_request("Missing operation"))?;
            let p: ThreadIdParams = parse(params)?;
            let blocks = core
                .acknowledge_unknown(p.thread_id.clone(), seq, p.thread_id, true)
                .await?;
            output(core.recovery_payload(seq, blocks).await?)
        }
        "conversations.acknowledgeUnknown" => {
            client.desktop()?;
            let seq = params["seq"]
                .as_i64()
                .ok_or_else(|| bad_request("Missing operation"))?;
            if params["checkedHistory"] != true {
                return Err(bad_request("Check native history first"));
            }
            let chosen = params["chosenThreadId"]
                .as_str()
                .ok_or_else(|| bad_request("Choose a route explicitly"))?
                .to_owned();
            let params: ThreadIdParams = parse(params)?;
            core.acknowledge_unknown(params.thread_id, seq, chosen, false)
                .await?;
            empty()
        }
        "conversations.page" => {
            client.desktop()?;
            output(core.conversation_page(parse(params)?).await?)
        }
        "conversations.usage" => {
            client.desktop()?;
            let params: ThreadIdParams = parse(params)?;
            output(core.conversation_usage(params.thread_id).await?)
        }
        "conversations.preview" => {
            client.desktop()?;
            let core = core.clone();
            let intent = parse(params)?;
            output(
                tokio::spawn(async move { core.preview(intent).await })
                    .await
                    .map_err(internal)??,
            )
        }
        "conversations.submit" => {
            client.desktop()?;
            let core = core.clone();
            let intent: arco_proto::conversation::Intent = parse(params)?;
            let key = intent.client_message_id.clone();
            let thread = tokio::spawn(async move { core.takeover(intent).await })
                .await
                .map_err(internal)??;
            output(state.core.receipt(key, thread).await)
        }
        "threads.send" => {
            let params: ThreadSendParams = parse(params)?;
            let recover_only = params.recover_only.unwrap_or_default();
            let key = client_message_key(client, params.client_message_id, recover_only)?;
            if recover_only {
                let thread = core
                    .sessions
                    .get(&params.thread_id)
                    .ok_or_else(delivery_unknown)?;
                let key = key.ok_or_else(delivery_unknown)?;
                return if thread.confirm_send(&key).await {
                    empty()
                } else {
                    Err(delivery_unknown())
                };
            }
            let thread = core.thread(&params.thread_id).await?;
            let sent = if let Some(key) = key {
                let mut stopping = state.stopping.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        biased;
                        _ = stopping.wait_for(|stopping| *stopping) => {
                            Err(AgentError::new(ErrorCode::Busy, "Arco is shutting down"))
                        }
                        result = thread.send(params.content, params.mode, Some(key)) => result,
                    }
                })
                .await
                .map_err(internal)??
            } else {
                thread.send(params.content, params.mode, None).await?
            };
            if sent {
                core.wake_archived_thread(&params.thread_id);
            }
            empty()
        }
        "threads.cancelQueued" | "threads.editQueued" => {
            let params: ThreadQueueCancelParams = parse(params)?;
            let removed = core
                .thread(&params.thread_id)
                .await?
                .cancel_queued(
                    &params.queue_id,
                    client.device_key(),
                    method == "threads.cancelQueued",
                )
                .await?;
            if method == "threads.editQueued" && !removed {
                return Err(AgentError::new(
                    ErrorCode::NotFound,
                    "The message is no longer queued.",
                ));
            }
            empty()
        }
        "threads.steerQueued" => {
            let params: ThreadQueueCancelParams = parse(params)?;
            let thread = core.thread(&params.thread_id).await?;
            // Finish updating the queue even if the requesting client disconnects.
            let device = client.device_key().to_owned();
            tokio::spawn(async move { thread.steer_queued(&params.queue_id, &device).await })
                .await
                .map_err(internal)??;
            empty()
        }
        "threads.interrupt" => {
            let params: ThreadIdParams = parse(params)?;
            core.thread(&params.thread_id).await?.interrupt().await?;
            empty()
        }
        "threads.setOption" => {
            let params: ThreadSetOptionParams = parse(params)?;
            let thread = core.thread(&params.thread_id).await?;
            // Once sent to the agent, the change is recorded even if the requesting client leaves.
            output(
                tokio::spawn(async move { thread.set_option(params).await })
                    .await
                    .map_err(internal)??,
            )
        }
        "threads.respond" => {
            let params: ThreadRespondParams = parse(params)?;
            let thread = core.thread(&params.thread_id).await?;
            tokio::spawn(async move { thread.respond(params).await })
                .await
                .map_err(internal)??;
            empty()
        }
        "projects.archiveThreads" => {
            if client.remote() && core.home.read_state(|s| !s.provisional.is_empty()) {
                return Err(crate::conversation::busy());
            }
            let params = parse(params)?;
            let core = state.core.clone();
            output(
                tokio::task::spawn_blocking(move || core.archive_project_threads(params))
                    .await
                    .map_err(internal)??,
            )
        }
        "threads.update" => {
            let params = parse(params)?;
            let core = core.clone();
            let thread = tokio::task::spawn_blocking(move || core.update_thread(params))
                .await
                .map_err(internal)??;
            output(ThreadResult { thread })
        }
        "threads.acknowledgeFailure" => {
            let params = parse(params)?;
            output(ThreadResult {
                thread: off_runtime(core, move |core| core.acknowledge_failure(params)).await?,
            })
        }
        "threads.detach" => {
            let params: ThreadDetachParams = parse(params)?;
            core.thread(&params.thread_id)
                .await?
                .detach(params.force.unwrap_or(false))
                .await?;
            empty()
        }
        "threads.raw" => {
            let params: ThreadRawParams = parse(params)?;
            output(core.thread_raw(params)?)
        }
        "search.threads" => {
            let params = parse(params)?;
            let core = core.clone();
            let worker = core.clone();
            let remote = client.remote();
            let cancel = connection.search_cancel.take().unwrap_or_default();
            let mut result = tokio::task::spawn_blocking(move || {
                cancel.scope(|| {
                    arco_agent_api::blocking::check()?;
                    worker.search_visible(params, None, None, remote)
                })
            })
            .await
            .map_err(internal)??;
            if client.remote() {
                result.hits.retain(|h| !core.private_summary(&h.thread));
            }
            output(result)
        }
        "fs.list" => {
            let params: FsListParams = parse(params)?;
            let path = params
                .path
                .map(PathBuf::from)
                .unwrap_or_else(|| core.home.user_home().to_owned());
            if client.remote() {
                let path = remote_path(state, &path)?;
                let roots = core.projects()?;
                let mut result = tokio::task::spawn_blocking(move || files::list(&path))
                    .await
                    .map_err(internal)??;
                if result
                    .parent
                    .as_ref()
                    .is_some_and(|parent| !in_project(Path::new(parent), &roots))
                {
                    result.parent = None;
                }
                return output(result);
            }
            output(
                tokio::task::spawn_blocking(move || files::list(&path))
                    .await
                    .map_err(internal)??,
            )
        }
        "fs.find" => {
            let mut params: FsFindParams = parse(params)?;
            if client.remote() {
                params.cwd = remote_path(state, Path::new(&params.cwd))?
                    .to_string_lossy()
                    .into_owned();
            }
            // Queue on the async side so rapid typing cannot start overlapping walks.
            let mut finder = core.file_finder.clone().lock_owned().await;
            output(
                tokio::task::spawn_blocking(move || finder.find(params))
                    .await
                    .map_err(internal)??,
            )
        }
        "workspace.gitStatus" => {
            let params: WorkspacePathParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_status(&cwd, client.remote()).await?)
        }
        "workspace.gitDiff" => {
            let params: GitDiffParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_diff(&cwd, &params.path, client.remote()).await?)
        }
        "workspace.gitReview" => {
            let params: GitReviewParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_review(&cwd, &params, client.remote()).await?)
        }
        "workspace.gitReviewContext" => {
            let params: GitReviewContextParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(
                core.git_review_context(&cwd, &params, client.remote())
                    .await?,
            )
        }
        "workspace.gitLog" => {
            let params: GitLogParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_log(&cwd, params, client.remote()).await?)
        }
        "workspace.gitCommit" => {
            let params: GitCommitParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_commit(&cwd, params, client.remote()).await?)
        }
        "workspace.gitCommitDiff" => {
            let params: GitCommitDiffParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_commit_diff(&cwd, params, client.remote()).await?)
        }
        "workspace.gitBlame" => {
            let params: GitBlameParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_blame(&cwd, params, client.remote()).await?)
        }
        "workspace.listFiles" => {
            let params: WorkspaceFileParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(
                tokio::task::spawn_blocking(move || {
                    files::workspace_entries(&files::directory(&cwd)?, &params.path)
                })
                .await
                .map_err(internal)??,
            )
        }
        "workspace.saveReview" => {
            let params: ReviewSaveParams = parse(params)?;
            let cwd = (params.side != ReviewSide::Source)
                .then(|| workspace_cwd(state, client, &params.cwd))
                .transpose()?;
            output(core.save_review(cwd, params, client.remote()).await?)
        }
        "workspace.readFile" => output(
            core.read_workspace_file(parse(params)?, client.remote())
                .await?,
        ),
        "workspace.inlineImage" => {
            client.desktop()?;
            let params: WorkspaceFileParams = parse(params)?;
            output(
                tokio::task::spawn_blocking(move || {
                    crate::workspace::read_inline_image(Path::new(&params.cwd), &params.path)
                })
                .await
                .map_err(internal)??,
            )
        }
        "workspace.worktrees" => {
            let params: WorkspacePathParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.worktrees(&cwd, client.remote()).await?)
        }
        "workspace.gitBranches" => {
            let params: WorkspacePathParams = parse(params)?;
            let cwd = workspace_cwd(state, client, &params.cwd)?;
            output(core.git_branches(&cwd, client.remote()).await?)
        }
        "workspace.createWorktree" => {
            client.desktop()?;
            let params: CreateWorktreeParams = parse(params)?;
            let core = core.clone();
            // Finish or clean up the checkout even if the requesting client disconnects.
            output(
                tokio::spawn(async move { core.create_worktree(params).await })
                    .await
                    .map_err(internal)??,
            )
        }
        "workspace.openExternal" => {
            client.desktop()?;
            core.open_external(parse(params)?).await?;
            empty()
        }
        "app.notify" => {
            client.desktop()?;
            core.notify(parse(params)?);
            empty()
        }
        "app.setBadge" => {
            client.desktop()?;
            let params: BadgeParams = parse(params)?;
            core.set_badge(params.count);
            empty()
        }
        "app.checkUpdate" => output(core.check_update(client.remote()).await?),
        "app.installUpdate" => {
            client.desktop()?;
            output(core.install_update(parse(params)?).await?)
        }
        "settings.get" => {
            let mut settings = core.home.settings();
            if client.remote() {
                for agent in settings.agents.values_mut() {
                    agent
                        .env
                        .values_mut()
                        .for_each(|value| *value = "***".into());
                }
                for agent in &mut settings.custom_acp_agents {
                    agent
                        .env
                        .values_mut()
                        .for_each(|value| *value = "***".into());
                }
            }
            output(settings)
        }
        "prefs.get" => output(Prefs {
            prefs: core.home.prefs(client.device_key()),
        }),
        "prefs.set" => {
            let params: Prefs = parse(params)?;
            let device = client.device_key().to_owned();
            off_runtime(core, move |core| core.prefs_set(&device, params.prefs)).await?;
            empty()
        }
        "app.presence" => {
            let params: PresenceParams = parse(params)?;
            if let Some(id) = connection.presence {
                core.set_presence(id, params.visible);
            }
            empty()
        }
        "settings.update" => {
            client.desktop()?;
            output(core.update_settings(parse(params)?).await?)
        }
        "remote.status" => {
            if !client.remote() {
                state.auth.refresh(state).await;
            }
            output(auth::status(state, Some(client)))
        }
        "remote.set" => {
            client.desktop()?;
            state.auth.change(state, parse(params)?).await?;
            let status = auth::status(state, Some(client));
            core.publish(ServerEvent::RemoteUpdated {
                status: status.clone(),
            });
            output(status)
        }
        "remote.createPairing" => {
            client.desktop()?;
            let pairing = state.auth.create_pairing()?;
            core.publish(ServerEvent::RemoteUpdated {
                status: auth::status(state, None),
            });
            output(pairing)
        }
        "remote.revokeDevice" => {
            let params: RemoteRevokeParams = parse(params)?;
            output(auth::revoke(state, client, &params.device_id)?)
        }
        "voice.status" => output(core.voice_status()?),
        "voice.install" => {
            client.desktop()?;
            output(core.voice_install(parse(params)?).await?)
        }
        "voice.uninstall" => {
            client.desktop()?;
            output(core.voice_uninstall(parse(params)?).await?)
        }
        "voice.transcribe" => output(core.voice_transcribe(parse(params)?).await?),
        "voice.cleanup" => output(core.voice_cleanup(parse(params)?).await?),
        "voice.warmup" => {
            core.voice_warmup();
            empty()
        }
        _ => Err(AgentError::new(
            ErrorCode::NotFound,
            format!("Unknown RPC method: {method}"),
        )),
    }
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

fn checked_cwd(state: &HttpState, cwd: &str) -> Result<String> {
    Ok(remote_path(state, Path::new(cwd))?
        .to_string_lossy()
        .into_owned())
}

fn workspace_cwd(state: &HttpState, client: &Client, cwd: &str) -> Result<PathBuf> {
    let path = Path::new(cwd);
    if client.remote() {
        remote_path(state, path)
    } else {
        Ok(path.to_owned())
    }
}

fn remote_path(state: &HttpState, path: &Path) -> Result<PathBuf> {
    let forbidden = || {
        AgentError::new(
            ErrorCode::Unauthorized,
            "Path is outside known project roots",
        )
    };
    let path = files::directory(path).map_err(|_| forbidden())?;
    check_project_path(&path, &state.core.projects()?)?;
    Ok(path)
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

fn output(value: impl Serialize) -> Result<Box<RawValue>> {
    serde_json::value::to_raw_value(&value).map_err(internal)
}

fn empty() -> Result<Box<RawValue>> {
    output(Empty::default())
}
