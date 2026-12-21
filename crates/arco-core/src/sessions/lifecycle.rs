use super::{
    AgentError, Arc, Duration, ErrorCode, Result, Thread, ThreadSetDeletedParams, ThreadStatus,
    internal,
};
struct ReleasedSession {
    session: Arc<dyn super::Session>,
    id: String,
    generation: u64,
}
impl Thread {
    pub(crate) async fn purge(self: &Arc<Self>) -> Result<()> {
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
        self.release(false, Some(Duration::ZERO)).await?;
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
            });
            let raw = {
                let mut generation = actor.raw_generation.lock().unwrap();
                *generation = u64::MAX;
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

    pub(super) fn switch_background_count(&self) -> usize {
        let session = self.state.lock().unwrap().session.clone();
        session.map_or(0, |session| session.exit_background_count().unwrap_or(1))
    }

    pub(super) async fn release(&self, force: bool, idle: Option<Duration>) -> Result<()> {
        self.release_inner(force, idle, false).await
    }
    pub(super) async fn release_inner(
        &self,
        force: bool,
        idle: Option<Duration>,
        switching: bool,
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
        let Some(background) = self.release_background(switching, idle, automatic)? else {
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
        let reason = match (force, idle) {
            _ if switching => "CLI switch",
            (true, _) => "shutdown",
            (false, Some(idle)) if idle.is_zero() => "history edit",
            (false, Some(_)) => "idle",
            (false, None) => "user detach",
        };
        core.home.log(&format!(
            "Released {id} ({reason}); {background} background process(es) were running"
        ));
        session.detach().await;
        self.persist_log(&core, &id, session, generation, false)
            .await;
        registry.request_release(&agent_id);
        Self::flush_detached(&core, &id, force).await
    }

    fn release_background(
        &self,
        switching: bool,
        idle: Option<Duration>,
        automatic: bool,
    ) -> Result<Option<usize>> {
        let background = if switching {
            self.switch_background_count()
        } else {
            self.background_processes()
        };
        if idle.is_some() && background > 0 {
            if automatic {
                return Ok(None);
            }
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Wait for the agent's background processes before editing history",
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
        let Some(session) = state.session.take() else {
            return Ok(None);
        };
        let generation = state.generation;
        state.generation += 1;
        state.relay = Default::default();
        state.clear_queue(core);
        state.cancel_pending(core, |_| true);
        state.summary.live = false;
        state.status = ThreadStatus::Idle;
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

    pub(super) async fn maintain(&self, idle: Option<Duration>) {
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
