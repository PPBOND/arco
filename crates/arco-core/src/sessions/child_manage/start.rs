//! Starts a child in a task of its own. A worktree of a large repository can take longer than the
//! clients of the tools wait. The call then gets a ticket, the start goes on, and the parent uses
//! the ticket like the id of the child.
use super::super::child_access::Caller;
use super::super::child_news::ChildNews;
use super::super::hosted_children::Outcome;
use super::super::{
    Arc, ChildTurnResult, Core, HashSet, Mutex, Result, Thread, ThreadSummary, bad_request,
    internal,
};
use super::Called;
use crate::access::Access;
use arco_agent_api::{ChildCall, children::REPLACES};
use serde_json::{Map, Value, json};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{Notify, Semaphore, oneshot},
    time::Instant,
};

/// What a ticket begins with. No agent is called so.
const TICKET: &str = "starting:";
/// How many starts are remembered for parents that still use their tickets.
const REMEMBERED: usize = 64;
const CANCELLED: &str = "It was stopped before it began";

/// Whether this stands for a child that has no session.
pub(in crate::sessions) fn is_ticket(id: &str) -> bool {
    id.starts_with(TICKET)
}

#[derive(Default)]
pub(in crate::sessions) struct Starts(Mutex<VecDeque<Arc<Start>>>);

/// A child that was asked for.
pub(in crate::sessions) struct Start {
    ticket: String,
    parent: String,
    call: String,
    title: Option<String>,
    /// What the parent could do when it asked. The child gets no more, whatever changes later.
    pub(in crate::sessions) access: Access,
    /// The call comes from a client that gives up at some point. The start then goes on, also after
    /// the turn that asked for it.
    pub(in crate::sessions) lasts: bool,
    cancelled: AtomicBool,
    progress: Mutex<Progress>,
    changed: Notify,
    /// What there is to say beside the turn of the child.
    about: Mutex<Map<String, Value>>,
}

#[derive(Clone)]
enum Progress {
    Pending,
    /// With the thread of the child.
    Started(String),
    /// With the reason.
    Failed(String),
}

impl Starts {
    fn open(
        &self,
        caller: &Caller,
        parent: &str,
        call: &str,
        title: Option<String>,
    ) -> Result<Arc<Start>> {
        let start = Arc::new(Start {
            ticket: format!("{TICKET}{}", crate::home::secret(4)?),
            parent: parent.into(),
            call: call.into(),
            title,
            access: caller.access(),
            lasts: caller.patience.is_some(),
            cancelled: AtomicBool::new(false),
            progress: Mutex::new(Progress::Pending),
            changed: Notify::new(),
            about: Mutex::default(),
        });
        let mut starts = self.0.lock().unwrap();
        while starts.len() >= REMEMBERED
            && let Some(at) = starts.iter().position(|start| !start.is_pending())
        {
            starts.remove(at);
        }
        starts.push_back(start.clone());
        Ok(start)
    }

    fn find(&self, parent: &str, ticket: &str) -> Option<Arc<Start>> {
        let starts = self.0.lock().unwrap();
        let mut own = starts.iter().filter(|start| start.parent == parent);
        own.find(|start| start.ticket == ticket).cloned()
    }

    /// The children of a conversation that have no session yet.
    pub(super) fn pending(&self, parent: &str) -> Vec<Arc<Start>> {
        let starts = self.0.lock().unwrap();
        let own = starts.iter().filter(|start| start.parent == parent);
        own.filter(|start| start.is_pending()).cloned().collect()
    }

    /// The calls of the same conversation that asked for a child before this one and still do.
    pub(super) fn before(&self, start: &Arc<Start>) -> HashSet<String> {
        let starts = self.0.lock().unwrap();
        let earlier = starts.iter().take_while(|other| !Arc::ptr_eq(other, start));
        earlier
            .filter(|other| other.parent == start.parent && other.is_pending())
            .map(|other| other.call.clone())
            .collect()
    }

    /// The title of a child whose start failed, for the message about that.
    pub(in crate::sessions) fn title(&self, ticket: &str) -> Option<String> {
        let starts = self.0.lock().unwrap();
        let start = starts.iter().find(|start| start.ticket == ticket)?;
        start.title.clone()
    }
}

impl Start {
    pub(super) fn parent(&self) -> &str {
        &self.parent
    }

    fn is_pending(&self) -> bool {
        matches!(*self.progress.lock().unwrap(), Progress::Pending)
    }

    pub(in crate::sessions) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn finish(&self, progress: Progress) {
        *self.progress.lock().unwrap() = progress;
        self.changed.notify_waiters();
    }

    /// Adds something that the parent has to know, such as the folder of the child.
    pub(super) fn say(&self, name: &str, value: Value) {
        self.about.lock().unwrap().insert(name.into(), value);
    }

    fn about(&self) -> Map<String, Value> {
        self.about.lock().unwrap().clone()
    }

    /// How this start stands, for a parent that asks by the ticket.
    pub(super) fn report(&self) -> Value {
        let mut report = json!({"id": self.ticket});
        if let Some(title) = &self.title {
            report["title"] = title.as_str().into();
        }
        match &*self.progress.lock().unwrap() {
            Progress::Failed(why) => {
                report["status"] = "failed".into();
                report["error"] = why.as_str().into();
            }
            Progress::Pending if self.is_cancelled() => report["status"] = "stopped".into(),
            Progress::Pending => {
                report["status"] = "starting".into();
                report["note"] = "It goes on without you, for example while its worktree is made. Use this id until Arco tells you the end of its turn. Do not poll.".into();
            }
            Progress::Started(id) => report["id"] = id.as_str().into(),
        }
        report
    }
}

impl Core {
    /// Starts a child and waits for it as long as the client of the tool does.
    pub(super) async fn start_child(
        self: &Arc<Self>,
        caller: &Caller,
        parent: ThreadSummary,
        starting: Arc<Semaphore>,
        call: ChildCall,
    ) -> Result<Called> {
        let ChildCall::Start {
            title,
            call_id,
            options,
            ..
        } = &call
        else {
            return Err(internal("Expected the start of a child"));
        };
        let replaces = options.get(REPLACES);
        let replaces: Vec<String> = replaces
            .map(|ids| ids.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        let starts = &self.child_tools.starts;
        let start = starts.open(caller, &parent.id, call_id, title.clone())?;
        if let Err(error) = self.admit_child(&start, &replaces).await {
            start.finish(Progress::Failed(error.message.clone()));
            return Err(error);
        }
        let (deliver, mut delivered) = oneshot::channel();
        let mut starter = caller.clone();
        starter.start = Some(start.clone());
        let task = Task {
            core: self.clone(),
            caller: starter,
            parent,
            replaces,
            start: start.clone(),
        };
        tokio::spawn(task.run(starting, call, deliver));
        let outcome = match caller.patience {
            None => (&mut delivered).await.ok(),
            Some(patience) => match tokio::time::timeout(patience, &mut delivered).await {
                Ok(outcome) => outcome.ok(),
                Err(_) => {
                    delivered.close();
                    delivered.try_recv().ok()
                }
            },
        };
        match outcome {
            Some(started) => Ok(Called::Done(started?, start.about())),
            None if start.lasts => Ok(start.report().to_string().into()),
            None => Err(internal("The start of the child broke off")),
        }
    }

    /// Puts the id of the child in the place of a ticket. The error is the answer to a call about a
    /// child that has no session, because it has yet to start or could not.
    pub(super) async fn past_start(
        &self,
        caller: &Caller,
        parent: &str,
        mut call: ChildCall,
    ) -> Result<std::result::Result<ChildCall, String>> {
        let (id, wait, stop, write) = match &mut call {
            ChildCall::Read { id, wait, .. } => (id, *wait, false, false),
            ChildCall::Message { id, .. } => (id, true, false, true),
            ChildCall::Stop { id, .. } => (id, false, true, false),
            _ => return Ok(Ok(call)),
        };
        if !is_ticket(id) {
            return Ok(Ok(call));
        }
        let start = self.child_tools.starts.find(parent, id).ok_or_else(|| {
            bad_request("Arco no longer knows this start. arco_list_children has the children of this conversation")
        })?;
        if stop {
            start.cancel();
        }
        let gives_up = caller.patience.map(|patience| Instant::now() + patience);
        loop {
            let changed = start.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let progress = start.progress.lock().unwrap().clone();
            let left = gives_up.map(|at| at.saturating_duration_since(Instant::now()));
            match progress {
                Progress::Started(thread) => {
                    *id = thread;
                    return Ok(Ok(call));
                }
                Progress::Pending
                    if wait && caller.waits() && left.is_none_or(|left| !left.is_zero()) =>
                {
                    let look = std::time::Duration::from_secs(5);
                    let look = left.map_or(look, |left| left.min(look));
                    let _ = tokio::time::timeout(look, changed).await;
                }
                Progress::Pending if write => {
                    return Err(bad_request(
                        "This child is still being started, so your message was not sent. Send it once it works",
                    ));
                }
                _ => {
                    // This says how things stand, so no message has to.
                    self.withdraw_news(parent, id, None);
                    return Ok(Err(start.report().to_string()));
                }
            }
        }
    }
}

impl Thread {
    /// The user stopped this conversation, so what it asked for does not begin any more.
    pub(in crate::sessions) fn cancel_starts(&self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        let id = self.state.lock().unwrap().summary.id.clone();
        for start in core.child_tools.starts.pending(&id) {
            start.cancel();
        }
    }
}

struct Task {
    core: Arc<Core>,
    caller: Caller,
    parent: ThreadSummary,
    replaces: Vec<String>,
    start: Arc<Start>,
}

impl Task {
    async fn run(
        self,
        starting: Arc<Semaphore>,
        call: ChildCall,
        deliver: oneshot::Sender<Result<Outcome>>,
    ) {
        let outcome = self.start(starting, call).await;
        if let Err(outcome) = deliver.send(outcome) {
            self.leave_to_news(outcome);
        }
    }

    async fn start(&self, starting: Arc<Semaphore>, call: ChildCall) -> Result<Outcome> {
        // Only a few start at a time. The others wait here instead of being refused.
        let _permit = starting.acquire_owned().await.map_err(internal)?;
        let outcome = if self.start.is_cancelled() {
            Err(bad_request(CANCELLED))
        } else {
            // The turn that asks has been looked at, so nobody else holds this one back.
            let alone = Arc::new(Semaphore::new(1));
            let parent = self.parent.clone();
            let call = self.core.run_child_call(&self.caller, parent, alone, call);
            call.await
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let why = match self.start.is_cancelled() {
                    true => CANCELLED.to_owned(),
                    false => error.message.clone(),
                };
                self.start.finish(Progress::Failed(why));
                return Err(error);
            }
        };
        let Outcome::Child(child, _) = &outcome else {
            return Err(internal("The start of the child gave no child"));
        };
        let id = child.state.lock().unwrap().summary.id.clone();
        self.start.finish(Progress::Started(id));
        self.make_room().await;
        if self.start.is_cancelled() {
            // It began just before that.
            child.stop_for_parent().await?;
        }
        Ok(outcome)
    }

    /// Puts the children away that the new one takes the place of.
    async fn make_room(&self) {
        if self.replaces.is_empty() {
            return;
        }
        let ids = self.replaces.clone();
        let report = match self.core.archive_children(&self.parent.id, ids).await {
            Ok(archived) => archived.report(),
            Err(error) => json!({"archived": [], "error": error.message}),
        };
        self.start.say("replaced", report);
    }

    /// The call was answered with the ticket, so the parent hears of the rest in a message.
    fn leave_to_news(&self, outcome: Result<Outcome>) {
        match outcome {
            Ok(Outcome::Child(child, answer)) => answer.leave_to_news(&child),
            Err(_) if !self.start.is_cancelled() => {
                let news = ChildNews {
                    child: self.start.ticket.clone(),
                    turn: None,
                    result: ChildTurnResult::Failed,
                    answered: None,
                };
                self.core.tell_parent(&self.parent.id, news, false);
            }
            _ => {}
        }
    }
}
