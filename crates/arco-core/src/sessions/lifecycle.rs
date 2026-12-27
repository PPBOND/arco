use super::child_reports::Look;
use super::{
    AgentError, Arc, Duration, ErrorCode, Result, StopReason, Thread, ThreadSetDeletedParams,
    ThreadStatus, internal,
};
struct ReleasedSession {
    session: Arc<dyn super::Session>,
    id: String,
    generation: u64,
}
/// What a release makes of processes that the agent left running.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Leftover {
    /// They keep the session, and a request that needs it closed fails.
    Keep,
    /// As above, except for the helpers that belong to the agent's CLI and end with it.
    KeepWork,
    /// The user was told and goes on. They can end with the agent's runtime.
    End,
}

impl Thread {
    pub(crate) async fn purge(self: &Arc<Self>, force: bool) -> Result<()> {
        let _operation = self.operations.lock().await;
        let core = self.core();
        let summary = {
            let state = self.state.lock().unwrap();
            core.check_thread_visible(&state.summary.id)?;
            if !state.can_release_idle(Duration::ZERO) {
                return Err(AgentError::new(
                    ErrorCode::Busy,
                    "Finish the active turn before deleting the conversation",
                ));
            }
            state.summary.clone()
        };
        self.release_for_edit(force).await?;
        let _history = core.begin_history_edit().await;
        // A spontaneous Closed event may still have an attached row in SQLite.
        // Retire it before the native deletion becomes irreversible.
        let actor = Arc::clone(self);
        let changes = tokio::task::spawn_blocking(move || actor.flush_index(true))
            .await
            .map_err(internal)??;
        core.publish_history(changes);
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        let _agent = registry.enter(&summary.agent_id, true).await?;
        agent.delete_conversation(&summary.native_id).await?;
        let actor = Arc::clone(self);
        let core = Arc::clone(&core);
        tokio::task::spawn_blocking(move || {
            let id = summary.id;
            let hidden = core.set_thread_deleted(ThreadSetDeletedParams {
                thread_id: id.clone(),
                deleted: true,
                purge: Some(true),
                force: None,
            });
            let raw = {
                let mut saved = actor.raw_save.lock().unwrap();
                saved.generation = u64::MAX;
                core.home.remove_raw(&id)
            };
            let removed = core.store.remove(vec![id.clone()]).map(|changes| {
                core.publish_history(changes);
            });
            core.sessions.forget(&id);
            hidden?;
            raw?;
            removed
        })
        .await
        .map_err(internal)?
    }

    pub(crate) fn background_processes(&self) -> usize {
        let session = self.state.lock().unwrap().session.clone();
        session.map_or(0, |session| session.background_processes())
    }

    /// Processes other than the helpers of the agent's own CLI.
    pub(super) fn background_work(&self) -> usize {
        let session = self.state.lock().unwrap().session.clone();
        session.map_or(0, |session| session.exit_background_count().unwrap_or(1))
    }

    pub(super) async fn release(&self, force: bool, idle: Option<Duration>) -> Result<()> {
        let reason = match (force, idle) {
            (true, _) => "shutdown",
            (false, Some(idle)) if idle.is_zero() => "restart",
            (false, Some(_)) => "idle",
            (false, None) => "user detach",
        };
        self.release_inner(force, idle, Leftover::Keep, reason)
            .await
    }

    /// Closes the session before its history changes. MCP servers keep running beside a
    /// conversation, and nothing tells them from work that the agent left in the background. So
    /// this fails with `background_work` until the user, who then knows about them, asks again.
    pub(super) async fn release_for_edit(&self, force: bool) -> Result<()> {
        let leftover = if force {
            Leftover::End
        } else {
            Leftover::KeepWork
        };
        self.release_inner(false, Some(Duration::ZERO), leftover, "history edit")
            .await
    }

    pub(super) async fn release_inner(
        &self,
        force: bool,
        idle: Option<Duration>,
        leftover: Leftover,
        reason: &str,
    ) -> Result<()> {
        let core = self.core();
        let automatic = idle.is_some_and(|idle| !idle.is_zero());
        let agent_id = {
            let state = self.state.lock().unwrap();
            if state.session.is_none() {
                return Ok(());
            }
            if idle.is_some_and(|idle| !state.can_release_idle(idle)) {
                return Ok(());
            }
            state.summary.agent_id.clone()
        };
        let registry = core.registry();
        let _guard = if registry.get(&agent_id).is_ok() {
            registry.enter(&agent_id, false).await.ok()
        } else {
            None
        };
        let Some(background) = self.release_background(leftover, idle, automatic)? else {
            return Ok(());
        };
        let Some(ReleasedSession {
            session,
            id,
            generation,
        }) = self.take_session(&core, force, idle)?
        else {
            return Ok(());
        };
        core.home.log(&format!(
            "Released {id} ({reason}); {background} background process(es) were running"
        ));
        session.detach().await;
        self.persist_log(&core, &id, session, generation, false)
            .await;
        // Its events do not count any more, and a parent can wait for the turn that was cut off.
        if let Some(actor) = core.sessions.get(&id) {
            actor.settle_asks(Look::Settled);
        }
        registry.request_release(&agent_id);
        Self::flush_detached(&core, &id, force).await
    }

    fn release_background(
        &self,
        leftover: Leftover,
        idle: Option<Duration>,
        automatic: bool,
    ) -> Result<Option<usize>> {
        let background = if leftover == Leftover::KeepWork {
            self.background_work()
        } else {
            self.background_processes()
        };
        if leftover != Leftover::End && idle.is_some() && background > 0 {
            if automatic {
                return Ok(None);
            }
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                format!(
                    "{background} background process(es) in this agent runtime are still running"
                ),
            ));
        }
        Ok(Some(background))
    }

    fn take_session(
        &self,
        core: &super::Core,
        force: bool,
        idle: Option<Duration>,
    ) -> Result<Option<ReleasedSession>> {
        let mut state = self.state.lock().unwrap();
        if !force && state.has_native_requests() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Thread has unanswered requests",
            ));
        }
        if idle.is_some_and(|idle| !state.can_release_idle(idle)) {
            return Ok(None);
        }
        // A message that the agent never read can come back to the queue at any time before this.
        if !force && idle.is_none() {
            state.check_detach()?;
        }
        let Some(session) = state.session.take() else {
            return Ok(None);
        };
        let generation = state.generation;
        let cut_off = state.turn_runs();
        state.generation += 1;
        state.child_tools = Default::default();
        state.relay = Default::default();
        // What rests goes out in the next session.
        if !state.queue_rests {
            state.clear_queue(core);
        }
        state.cancel_pending(core, |_| true);
        state.summary.live = false;
        state.status = ThreadStatus::Idle;
        if cut_off {
            state.note_end(StopReason::Cancelled);
        }
        state.update_status();
        state.changed_without_bump(core);
        Ok(Some(ReleasedSession {
            session,
            id: state.summary.id.clone(),
            generation,
        }))
    }

    async fn flush_detached(core: &super::Core, id: &str, force: bool) -> Result<()> {
        // An explicit detach or history edit must retire the attached row before
        // callers can refresh history or purge the thread. Shutdown drains all writers.
        if let Some(actor) = core.sessions.get(id).filter(|_| !force) {
            match tokio::task::spawn_blocking(move || actor.flush_index(true)).await {
                Ok(Ok(changes)) => core.publish_history(changes),
                Ok(Err(error)) => {
                    core.index_requested.notify_one();
                    core.home
                        .log(&format!("Writing detached thread {id}: {error}"));
                }
                Err(error) => return Err(internal(error)),
            }
        }
        Ok(())
    }

    pub(super) async fn maintain(self: &Arc<Self>, idle: Option<Duration>) {
        // Not everything that a message can wait for comes with an event.
        self.check_inbox();
        let Ok(_operation) = self.operations.try_lock() else {
            return;
        };
        if let Some(idle) = idle {
            let _ = self.release(false, Some(idle)).await;
        }
        let log = {
            let state = self.state.lock().unwrap();
            state
                .session
                .as_ref()
                .filter(|_| {
                    state
                        .raw_saved_at
                        .is_none_or(|saved| saved < state.last_activity)
                })
                .map(|session| {
                    (
                        session.clone(),
                        state.summary.id.clone(),
                        state.generation,
                        state.last_activity,
                    )
                })
        };
        if let Some((session, id, generation, activity)) = log
            && self
                .persist_log(&self.core(), &id, session, generation, true)
                .await
        {
            let mut state = self.state.lock().unwrap();
            if state.generation == generation {
                state.raw_saved_at = Some(activity);
            }
        }
    }

    pub(crate) async fn shutdown(&self) {
        let _operation = self.operations.lock().await;
        let _ = self.release(true, None).await;
    }
}
