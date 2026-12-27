//! A relay host takes an answer or a Stop only with its current guard values: the session
//! incarnation and the action or turn it waits on. Keep them per subscribed thread and read them
//! again when an approval arrives or a turn starts or ends, so the action leaves at once. The host
//! checks them before it acts, so a refused value changed nothing and is read once more.
use super::*;
use arco_proto::{ItemKind, ThreadEvent, ThreadStatus, rpc::RelayActions};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(super) struct Relay {
    /// The paired device this circuit authenticated as. Revoking itself names it.
    pub(super) device: String,
    pub(super) latency: RelayLatency,
    sample: Option<(u64, Instant)>,
    /// The latest guard values of each subscribed thread.
    known: HashMap<String, RelayActions>,
    /// The status last seen, so only a turn that starts or ends reads them again.
    statuses: HashMap<String, ThreadStatus>,
    /// Reads ahead of an action: request ID, thread and deadline.
    pub(super) ahead: HashMap<u64, (String, Instant)>,
    /// Threads that changed again while their read ahead was in flight.
    outdated: HashSet<String>,
    /// Reads that one answer or Stop waits for in the request table.
    pub(super) reads: HashSet<u64>,
    /// Answers and Stops sent with known values, which a refused value reads again once.
    pub(super) optimistic: HashSet<u64>,
}

impl Relay {
    pub(super) fn new(device: String) -> Self {
        Self {
            device,
            latency: Default::default(),
            sample: None,
            known: HashMap::new(),
            statuses: HashMap::new(),
            ahead: HashMap::new(),
            outdated: HashSet::new(),
            reads: HashSet::new(),
            optimistic: HashSet::new(),
        }
    }

    // A newer control request supersedes an older sample. No timer, probe or UI wake.
    pub(super) fn sent_control(&mut self, id: u64) {
        self.sample = Some((id, Instant::now()));
    }

    pub(super) fn received_control(&mut self, id: u64, reply: &Reply) {
        if let Some((_, start)) = self.sample.take_if(|(waiting, _)| *waiting == id)
            && reply.error().is_none()
            && start.elapsed() < std::time::Duration::from_secs(30)
        {
            self.latency.record(start.elapsed());
        }
    }

    /// The thread whose guard values an event may have changed: a new approval, or a turn that
    /// started or ended. A new title or a later timestamp leaves them as they are.
    pub(super) fn changed(
        &mut self,
        event: &ServerEvent,
        desired: &BTreeSet<String>,
    ) -> Option<String> {
        let ServerEvent::Thread {
            thread_id, event, ..
        } = event
        else {
            return None;
        };
        let changed = match event {
            ThreadEvent::ItemAdded { item } => {
                matches!(item.kind, ItemKind::Request(_)) && desired.contains(thread_id)
            }
            ThreadEvent::Summary { thread } if desired.contains(thread_id) => {
                let before = self.statuses.insert(thread_id.clone(), thread.status);
                before.is_some_and(|before| before != thread.status)
                    || (before.is_none() && !self.known.contains_key(thread_id))
            }
            _ => false,
        };
        changed.then(|| thread_id.clone())
    }

    /// Starts a read ahead for `thread`, or marks one in flight as outdated. Returns the read's
    /// request ID when one must be sent.
    pub(super) fn read_ahead(&mut self, thread: String, id: u64) -> Option<u64> {
        if self.ahead.values().any(|(waiting, _)| *waiting == thread) {
            self.outdated.insert(thread);
            return None;
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        self.ahead.insert(id, (thread, deadline));
        Some(id)
    }

    /// Keeps a read ahead's values. Returns the thread when it changed again meanwhile.
    pub(super) fn read(&mut self, id: u64, actions: Option<RelayActions>) -> Option<String> {
        let (thread, _) = self.ahead.remove(&id)?;
        match actions {
            Some(actions) => {
                self.known.insert(thread.clone(), actions);
            }
            None => {
                self.known.remove(&thread);
            }
        }
        self.outdated.remove(&thread).then_some(thread)
    }

    /// Keeps the values an open reply carries for its thread.
    pub(super) fn opened(&mut self, thread: &str, actions: RelayActions) {
        self.known.insert(thread.to_owned(), actions);
    }

    /// The relay form of an answer or a Stop with the values already known, if they still name
    /// what the view acts on.
    pub(super) fn known(&self, method: &str, params: &Value) -> Option<Value> {
        let actions = self.known.get(params["threadId"].as_str()?)?;
        guard(method, params, actions)
    }

    /// A closed thread is no longer told about, so its values would go stale.
    pub(super) fn forget(&mut self, thread: &str) {
        self.known.remove(thread);
        self.statuses.remove(thread);
        self.outdated.remove(thread);
        // A late read must not replace the guards of a later open of the same thread.
        self.ahead
            .retain(|_, (waiting, _)| waiting.as_str() != thread);
    }

    pub(super) fn expire(&mut self, now: Instant) {
        self.ahead.retain(|_, (thread, deadline)| {
            if *deadline <= now {
                self.outdated.remove(thread.as_str());
                return false;
            }
            true
        });
    }
}

/// The host refused a guard value before acting on the answer or Stop.
pub(super) fn refused(error: &RpcError) -> bool {
    error.code == "bad_request"
        && [
            "Stale or uncertain approval",
            "Session replaced",
            "Stale turn",
            "Turn ended",
        ]
        .iter()
        .any(|reason| error.message.starts_with(reason))
}

/// The relay form of an answer or a Stop, bound to the guard values the host reports. An answer
/// needs the occurrence of its request that is still pending. An uncertain occurrence may already
/// be applied and is never answered again.
pub(super) fn guard(method: &str, params: &Value, actions: &RelayActions) -> Option<Value> {
    let incarnation = actions.incarnation.as_deref()?;
    if params
        .get("incarnation")
        .is_some_and(|value| value.as_str() != Some(incarnation))
    {
        return None;
    }
    if method == "threads.interrupt"
        || (method == "threads.steerQueued" && params["stopAndSend"] == true)
    {
        let turn = actions.turn_id.as_deref()?;
        if params
            .get("turnId")
            .is_some_and(|value| value.as_str() != Some(turn))
        {
            return None;
        }
        let mut control = json!({
            "threadId": params["threadId"], "incarnation": incarnation, "turnId": turn
        });
        if method == "threads.steerQueued" {
            control["stopAndSend"] = json!(true);
            control["queueId"] = params["queueId"].clone();
        }
        return Some(control);
    }
    let request = params["requestId"].as_str()?;
    let action = actions.pending_actions.iter().find(|action| {
        action.request_id == request
            && action.request.request_id == request
            && action.request.resolution.is_none()
            && !action.uncertain
    })?;
    if params
        .get("actionId")
        .is_some_and(|value| value.as_str() != Some(&action.action_id))
    {
        return None;
    }
    let mut guarded = params.clone();
    guarded["incarnation"] = json!(incarnation);
    guarded["actionId"] = json!(action.action_id);
    Some(guarded)
}

#[test]
fn an_expired_guard_read_does_not_repeat_its_replacement() {
    let mut relay = Relay::new("desktop".into());
    assert_eq!(relay.read_ahead("A".into(), 1), Some(1));
    assert_eq!(relay.read_ahead("A".into(), 2), None);
    let deadline = relay.ahead[&1].1;
    relay.expire(deadline);
    assert_eq!(relay.read_ahead("A".into(), 3), Some(3));
    assert_eq!(relay.read(3, None), None);
}

#[test]
fn passive_latency_tracks_only_the_latest_successful_control_on_this_circuit() {
    let mut relay = Relay::new("desktop".into());
    let latency = relay.latency.clone();
    assert_eq!(latency.millis(), None);
    let Received::Reply(reply) = WireReply::parse(r#"{"id":2,"result":{}}"#.into()).unwrap() else {
        unreachable!()
    };
    relay.sent_control(1);
    relay.sent_control(2);
    relay.received_control(1, &reply);
    assert_eq!(latency.millis(), None);
    relay.sample = Some((2, Instant::now() - std::time::Duration::from_millis(150)));
    relay.received_control(2, &reply);
    let measured = latency.millis().unwrap();
    assert!(measured >= 150);
    relay.sent_control(3);
    let Received::Reply(error) =
        WireReply::parse(r#"{"id":3,"error":{"code":"busy"}}"#.into()).unwrap()
    else {
        unreachable!()
    };
    relay.received_control(3, &error);
    assert_eq!(latency.millis(), Some(measured));
    latency.clear();
    assert_eq!(relay.latency.millis(), None);
}
