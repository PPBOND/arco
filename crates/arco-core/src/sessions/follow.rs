//! Shows a child at work as it works. Its agent runs it inside the session of its parent and saves
//! what it has completed. That session tells the rest as it happens.
use super::{
    Arc, AtomicU64, Core, ItemDraft, ItemKind, Ordering, Result, SessionEvent, Thread, ThreadEvent,
    ThreadSummary, Timeline, ToolStatus, Transcript, Weak, events::Events, internal, mpsc,
};
use arco_agent_api::EventFlow;

/// The conversation of a child takes the events of its work. Letting go of this ends that.
pub(super) struct Following {
    number: u64,
    task: tokio::task::AbortHandle,
}

/// What the session of its parent tells about a child from now on.
struct Heard {
    events: mpsc::UnboundedReceiver<SessionEvent>,
    flow: Arc<EventFlow>,
    /// Names that session to a paired device.
    incarnation: Option<String>,
}

impl Drop for Following {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A provisional viewer until the RPC owns a subscription, including cancellation during open.
pub(crate) struct ChildWatch(Arc<Thread>);

impl Drop for ChildWatch {
    fn drop(&mut self) {
        self.0.remove_subscriber();
    }
}

impl Core {
    /// Opens the conversation of a child at work with all that it did, and shows each step from
    /// then on. Any other conversation stays as it is.
    pub(super) async fn follow_child(self: &Arc<Self>, id: &str) -> Option<ChildWatch> {
        if !self.runs_child(id) {
            return None;
        }
        let followed = async {
            let thread = match self.sessions.get(id) {
                Some(thread) => thread,
                None => {
                    let store = self.store.clone();
                    let key = id.to_owned();
                    let indexed = tokio::task::spawn_blocking(move || store.get_catalog(&key))
                        .await
                        .map_err(internal)??;
                    let Some(summary) = indexed.filter(|child| self.child_works(child)) else {
                        return Ok(None);
                    };
                    let mut state = Timeline::new(summary);
                    state.paged_history = true;
                    self.sessions.insert(Arc::new(Thread::new(self, state)))
                }
            };
            thread.add_subscriber();
            let watch = ChildWatch(thread);
            watch.0.follow().await?;
            Ok(Some(watch))
        };
        let result: Result<_> = followed.await;
        match result {
            Ok(watch) => watch,
            Err(error) => {
                self.home.log(&format!(
                    "Following {id} failed ({:?}): {error}",
                    error.code
                ));
                None
            }
        }
    }

    /// Whether a session here has a child of this id at work. Opening asks this of every
    /// conversation, so it reads nothing.
    fn runs_child(&self, id: &str) -> bool {
        let native = id.split_once(':').map_or(id, |(_, native)| native);
        self.sessions.snapshot().iter().any(|thread| {
            let state = thread.state.lock().unwrap();
            let child = state.child_activity.get(native);
            child.is_some_and(|child| child.works())
        })
    }

    fn listen_to_child(&self, child: &ThreadSummary) -> Option<Heard> {
        let owner = self.child_owner(child)?;
        let (session, incarnation) = {
            let state = owner.state.lock().unwrap();
            (state.session.clone()?, state.relay.incarnation())
        };
        let (sink, events) = mpsc::unbounded_channel();
        Some(Heard {
            flow: session.follow_child(&child.native_id, sink)?,
            events,
            incarnation,
        })
    }

    fn child_works(&self, child: &ThreadSummary) -> bool {
        self.child_activity(child).is_some_and(|now| now.works())
    }

    /// Shows a child live that works, that somebody looks at and whose parent is known. Each of the
    /// three can be the last one to become true.
    pub(crate) fn follow_if_open(self: &Arc<Self>, id: &str) {
        let open = self.sessions.get(id).is_some_and(|thread| {
            let state = thread.state.lock().unwrap();
            state.subscribers > 0 && state.following.is_none()
        });
        if open && self.runs_child(id) {
            let core = self.clone();
            let id = id.to_owned();
            tokio::spawn(async move {
                let _watch = core.follow_child(&id).await;
            });
        }
    }

    /// Whether an open conversation has to show what is read for the index. One that shows a child
    /// at work already has all of that and more.
    pub(crate) fn shows_history(&self, id: &str) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|thread| !thread.shows_work())
    }
}

impl Thread {
    async fn follow(self: &Arc<Self>) -> Result<()> {
        let core = self.core();
        let _operation = self.operations.lock().await;
        let summary = {
            let state = self.state.lock().unwrap();
            if state.following.is_some() || state.session.is_some() || state.history_reload_needed {
                return Ok(());
            }
            state.summary.clone()
        };
        if !core.child_works(&summary) {
            return Ok(());
        }
        let Some(heard) = core.listen_to_child(&summary) else {
            return Ok(());
        };
        // What is not saved by now comes as an event.
        self.read_what_is_saved(&core, summary).await?;
        self.show_what_follows(&core, heard);
        Ok(())
    }

    async fn read_what_is_saved(
        self: &Arc<Self>,
        core: &Arc<Core>,
        summary: ThreadSummary,
    ) -> Result<()> {
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        let transcript = core
            .user_agent_call_on(&registry, &summary.agent_id, || {
                core.read_history_items(&agent, &summary)
            })
            .await?;
        let thread = self.clone();
        let store = core.store.clone();
        tokio::task::spawn_blocking(move || {
            let stored = store.get(&summary.id)?.unwrap_or(summary);
            thread.refresh_history(stored, transcript);
            Ok(())
        })
        .await
        .map_err(internal)?
    }

    fn show_what_follows(self: &Arc<Self>, core: &Core, heard: Heard) {
        let mut state = self.state.lock().unwrap();
        if state.paged_history || state.session.is_some() {
            return;
        }
        state.relay.follow(heard.incarnation);
        let consumer = heard.flow.consumer();
        let mut events = heard.events;
        while let Ok(event) = events.try_recv() {
            consumer.consumed(&event);
            state.take_child_event(core, event);
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let events = Events::new(events, Some(consumer));
        let task = tokio::spawn(Self::show_child(Arc::downgrade(self), number, events));
        state.following = Some(Following {
            number,
            task: task.abort_handle(),
        });
    }

    async fn show_child(thread: Weak<Self>, number: u64, mut events: Events) {
        loop {
            let event = events.recv().await;
            let Some(thread) = thread.upgrade() else {
                return;
            };
            let Some(core) = thread.core.upgrade() else {
                return;
            };
            let mut state = thread.state.lock().unwrap();
            let mine = |following: &mut Following| following.number == number;
            match event {
                Some(event) if state.following.as_mut().is_some_and(mine) => {
                    state.take_child_event(&core, event);
                }
                _ => {
                    // The agent has unloaded the child, or its parent's session is gone.
                    state.following.take_if(mine);
                    return;
                }
            }
        }
    }

    /// Shows how a conversation is linked to others. One can be open before anybody knows whose
    /// child it is.
    pub(crate) fn show_links(&self, summary: &ThreadSummary) {
        self.refresh_links(summary);
        self.core().follow_if_open(&summary.id);
    }

    /// Shows what was read for the index. A child at work that still needs that goes live now.
    pub(crate) fn show_indexed(&self, summary: ThreadSummary, transcript: Transcript) {
        let id = summary.id.clone();
        self.refresh_history(summary, transcript);
        self.core().follow_if_open(&id);
    }

    /// Whether this is a child at work that shows each of its steps.
    fn shows_work(&self) -> bool {
        let summary = {
            let state = self.state.lock().unwrap();
            if state.following.is_none() {
                return false;
            }
            state.summary.clone()
        };
        self.core
            .upgrade()
            .is_some_and(|core| core.child_works(&summary))
    }
}

impl Timeline {
    /// Nobody looks at this child any more. What it asks waits in the session of its parent, which
    /// tells it again to whoever looks next.
    pub(super) fn stop_following(&mut self, core: &Core) {
        if self.following.take().is_some() {
            self.cancel_pending(core, |_| true);
        }
    }

    /// The status and the settings of a child come from the session of its parent.
    fn take_child_event(&mut self, core: &Core, event: SessionEvent) {
        let change = match event {
            SessionEvent::Item(draft) if !self.is_behind(&draft) => {
                if let ItemKind::Request(request) = &draft.kind
                    && request.resolution.is_none()
                {
                    self.relay.request(&request.request_id);
                }
                self.apply_item(draft, true, true)
            }
            SessionEvent::TextDelta { item_id, delta } if !self.is_complete(&item_id) => {
                self.delta(item_id, delta)
            }
            SessionEvent::Usage(usage) => {
                let before = self.usage.clone();
                self.usage.output_speed = usage.output_speed;
                self.merge_history_usage(usage);
                (self.usage != before).then(|| ThreadEvent::Usage {
                    usage: self.usage.clone(),
                })
            }
            _ => None,
        };
        if let Some(change) = change {
            self.emit(core, change);
        }
    }

    /// The history can already show the end of an item whose beginning is still on its way here.
    fn is_behind(&self, draft: &ItemDraft) -> bool {
        under_way(&draft.kind) && self.is_complete(&draft.id)
    }

    pub(super) fn is_complete(&self, id: &str) -> bool {
        let item = self.by_id.get(id).map(|&at| &self.items[at]);
        item.is_some_and(|item| !under_way(&item.kind))
    }
}

fn under_way(kind: &ItemKind) -> bool {
    match kind {
        ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } => {
            *streaming
        }
        ItemKind::ToolCall(call) => {
            matches!(call.status, ToolStatus::Pending | ToolStatus::InProgress)
        }
        _ => false,
    }
}
