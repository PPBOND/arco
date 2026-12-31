use super::{
    AgentError, Arc, BTreeMap, Duration, ErrorCode, Instant, Path, Result, Session, SessionEvent,
    Thread, ThreadEvent, bad_request, internal, mpsc, remove_incompatible_option,
};

use super::{ConfigOption, Core, ThreadSummary};
use crate::registry::Registry;

/// Whether an option of an agent applies only to a session that starts with it.
pub(super) fn needs_restart(agent: &dyn arco_agent_api::Agent, option: &str) -> bool {
    option == arco_proto::CHILD_SESSIONS_OPTION || agent.resume_option_requires_detach(option)
}

fn is_access(option: &str) -> bool {
    matches!(
        option,
        "mode" | "permissions" | "approvalPolicy" | "sandbox" | arco_proto::ACCESS_OPTION
    )
}

enum Attachment {
    Existing(Arc<dyn Session>),
    Resume(Box<ThreadSummary>),
}
#[derive(Clone, Copy)]
pub(super) enum RestoreMode<'a> {
    All,
    Replace(&'a str),
    /// The user goes on with a model that this option chooses, but with the access from here.
    KeepAccess(&'a str),
    /// They bring that along as well, so what the session had does not matter.
    Settled(&'a str),
}

struct Restoration<'a> {
    core: &'a Arc<Core>,
    registry: &'a Arc<Registry>,
    summary: &'a ThreadSummary,
    session: &'a dyn Session,
    strict: bool,
}
impl Restoration<'_> {
    /// The user can go on with a conversation in another program and choose something else there.
    /// What the session resumed with, and never reported to Arco, is then newer than the choice
    /// made here. Access stays as the user set it in Arco.
    async fn drop_outdated(&self, choices: &mut Vec<(String, String)>) {
        let options = self.session.current_options().unwrap_or_default();
        let resumed = |id: &str| {
            let mut options = options.iter();
            let option = options.find(|option| option.id == id)?;
            (!option.current_value.is_empty() && !arco_agent_api::is_access_option(option))
                .then_some(&option.current_value)
        };
        if (choices.iter()).all(|(id, value)| resumed(id).is_none_or(|resumed| resumed == value)) {
            return;
        }
        let (core, id) = (self.core.clone(), self.summary.id.clone());
        let stored = tokio::task::spawn_blocking(move || core.store.thread_options(&id)).await;
        let seen = stored.ok().and_then(Result::ok).flatten();
        let seen = seen.map(|stored| stored.options).unwrap_or_default();
        let mut newer = Vec::new();
        choices.retain(|(id, value)| {
            let Some(resumed) = resumed(id).filter(|resumed| *resumed != value) else {
                return true;
            };
            let known = |o: &ConfigOption| o.id == *id && o.current_value == *resumed;
            if seen.iter().any(known) {
                return true;
            }
            newer.push((id.clone(), resumed.clone()));
            false
        });
        let saved = self.core.home.change_state(|state| {
            let overlay = state.threads.entry(self.summary.id.clone()).or_default();
            overlay.options.extend(newer);
        });
        if let Err(error) = saved {
            let id = &self.summary.id;
            (self.core.home).log(&format!(
                "Could not save the newer choices of {id}: {error}"
            ));
        }
    }

    async fn apply(&self, mut choices: Vec<(String, String)>, mode: RestoreMode<'_>) -> Result<()> {
        choices.sort_by_key(|(id, _)| match id.as_str() {
            "model" => 0,
            id if is_access(id) => 1,
            _ => 2,
        });
        for (id, value) in choices {
            // A deliberate replacement must still be possible when the old
            // model has disappeared. Never relax restoration of other options.
            if self.strict && matches!(mode, RestoreMode::Replace(key) if key == id) {
                continue;
            }
            let options = self.session.current_options();
            let access = is_access(&id);
            let replaced = match mode {
                RestoreMode::KeepAccess(model) => model == id,
                RestoreMode::Settled(model) => model == id || access,
                RestoreMode::All | RestoreMode::Replace(_) => false,
            };
            if replaced
                && options.as_ref().is_some_and(|values| {
                    values
                        .iter()
                        .any(|o| o.id == id && o.current_value == value)
                })
            {
                continue;
            }
            let is_model = || {
                let mut options = options.iter().flatten().filter(|option| option.id == id);
                id == "model" || options.any(|o| o.category == arco_proto::ConfigCategory::Model)
            };
            let critical = if access {
                !replaced && (self.strict || matches!(mode, RestoreMode::KeepAccess(_)))
            } else {
                self.strict && is_model()
            };
            if !options.as_ref().is_some_and(|options| {
                options.iter().any(|option| {
                    option.id == id && option.choices.iter().any(|choice| choice.value == value)
                })
            }) {
                if critical && !replaced {
                    self.session.detach().await;
                    return Err(bad_request(
                        "Saved model or access is unavailable. Select the destination again.",
                    ));
                }
                self.core.home.log(&format!(
                    "Keeping unavailable saved option {id}={value} unapplied on {}",
                    self.summary.id
                ));
                continue;
            }
            self.apply_option(id, value, critical).await?;
        }
        Ok(())
    }

    async fn apply_option(&self, id: String, value: String, critical: bool) -> Result<()> {
        match self
            .core
            .user_agent_call_on(self.registry, &self.summary.agent_id, || {
                self.session.set_option(&id, &value)
            })
            .await
        {
            Ok(options)
                if !critical
                    || options
                        .iter()
                        .any(|o| o.id == id && o.current_value == value) =>
            {
                Ok(())
            }
            Ok(_) => {
                self.session.detach().await;
                Err(bad_request(
                    "The provider did not restore the approved settings.",
                ))
            }
            Err(error) => {
                if critical {
                    self.session.detach().await;
                    return Err(bad_request(
                        "The approved model or access could not be restored. Nothing was sent.",
                    ));
                }
                self.core.home.log(&format!(
                    "Skipping unavailable saved option {id}={value} on {}: {error}",
                    self.summary.id
                ));
                Ok(())
            }
        }
    }
}

impl Thread {
    pub(super) async fn attach(
        self: &Arc<Self>,
        change: Option<(&str, &str)>,
    ) -> Result<Arc<dyn Session>> {
        self.attach_for(change, RestoreMode::All, true).await
    }

    /// Directory defaults can populate a dormant picker, but only the native
    /// thread can confirm which settings a failed change must restore. `keeps_access` says that
    /// the conversation goes on with the access that it had here.
    pub(crate) async fn confirmed_route_options(
        self: &Arc<Self>,
        model_id: &str,
        keeps_access: bool,
    ) -> Result<Vec<ConfigOption>> {
        let _operation = self.operations.lock().await;
        let mode = if keeps_access {
            RestoreMode::KeepAccess(model_id)
        } else {
            RestoreMode::Settled(model_id)
        };
        let session = self.attach_for(None, mode, false).await?;
        Ok(session.current_options().unwrap_or_default())
    }

    pub(super) async fn attach_for(
        self: &Arc<Self>,
        change: Option<(&str, &str)>,
        mode: RestoreMode<'_>,
        persist: bool,
    ) -> Result<Arc<dyn Session>> {
        let summary = match self.attachment_target(change)? {
            Attachment::Existing(session) => return Ok(session),
            Attachment::Resume(summary) => summary,
        };
        let core = self.core();
        core.check_agent_enabled(&summary.agent_id)?;
        let (sink, events) = mpsc::unbounded_channel();
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        if change.is_some_and(|(id, _)| needs_restart(agent.as_ref(), id)) {
            self.release(false, Some(Duration::ZERO)).await?;
        }
        let mut saved = Self::resume_options(&core, &summary, change);
        if core.team_step(&summary.id) {
            // Whatever was saved for it, a team step resumes without Arco's child tools.
            saved.insert(arco_proto::CHILD_SESSIONS_OPTION.into(), "disabled".into());
        }
        let tools = core.tools_for_resume(&summary, &saved).await?;
        saved.remove(arco_proto::CHILD_SESSIONS_OPTION);
        let (launch, choices): (BTreeMap<_, _>, BTreeMap<_, _>) = saved
            .into_iter()
            .partition(|(id, _)| agent.resume_option_at_launch(id));
        let mut choices: Vec<_> = choices.into_iter().collect();
        let result = core
            .user_agent_call_on(&registry, &summary.agent_id, || {
                let attach = agent.attach_with_options(
                    &summary.native_id,
                    summary.cwd.as_deref().map(Path::new),
                    launch.clone(),
                    sink.clone(),
                );
                tools.offer(attach)
            })
            .await;
        if let Err(error) = &result
            && change.is_none()
            && error.code == ErrorCode::NotResumable
        {
            let mut state = self.state.lock().unwrap();
            state.summary.resumable = false;
            // Finding out that a session cannot resume is not activity in it.
            state.changed_without_bump(&core);
        }
        let session = result?;
        Self::verify_attachment(&core, &summary, session.as_ref(), change, persist).await?;
        let restoration = Restoration {
            core: &core,
            registry: &registry,
            summary: &summary,
            session: session.as_ref(),
            strict: core.managed_thread(&summary.id) && change.is_none(),
        };
        if agent.keeps_settings() && !restoration.strict {
            restoration.drop_outdated(&mut choices).await;
        }
        restoration.apply(choices, mode).await?;
        drop(sink);
        self.state.lock().unwrap().child_tools = tools;
        self.activate_session(&core, &summary.id, session, events)
            .await
    }

    fn attachment_target(&self, change: Option<(&str, &str)>) -> Result<Attachment> {
        let summary = {
            let state = self.state.lock().unwrap();
            if let Some(session) = &state.session {
                let Some((id, _)) = change else {
                    return Ok(Attachment::Existing(session.clone()));
                };
                if !state.can_release_idle(Duration::ZERO) {
                    return Err(AgentError::new(
                        ErrorCode::Busy,
                        format!("Wait for the current turn to finish before changing {id}"),
                    ));
                }
            }
            state.summary.clone()
        };
        if change.is_some() && self.background_processes() > 0 {
            return Err(AgentError::new(
                ErrorCode::BackgroundWork,
                "Wait for the agent's background processes before restarting the session",
            ));
        }
        if !summary.resumable {
            return Err(AgentError::new(
                ErrorCode::NotResumable,
                "Thread is read-only",
            ));
        }
        Ok(Attachment::Resume(Box::new(summary)))
    }

    fn resume_options(
        core: &Core,
        summary: &ThreadSummary,
        change: Option<(&str, &str)>,
    ) -> BTreeMap<String, String> {
        let mut saved = core.home.saved_thread_options(&summary.id);
        if crate::history::is_codex(&summary.agent_id) && saved.contains_key("permissions") {
            saved.remove("sandbox");
        }
        if let Some((id, value)) = change {
            remove_incompatible_option(&summary.id, &mut saved, id);
            saved.insert(id.to_owned(), value.to_owned());
        }
        saved
    }

    async fn verify_attachment(
        core: &Core,
        summary: &ThreadSummary,
        session: &dyn Session,
        change: Option<(&str, &str)>,
        persist: bool,
    ) -> Result<()> {
        if session.native_id() != summary.native_id {
            session.detach().await;
            return Err(internal("Agent attached to a different native session"));
        }
        if let Some((id, value)) = change {
            let mut options = session.current_options().unwrap_or_default();
            if id == arco_proto::CHILD_SESSIONS_OPTION {
                // An agent that offers this choice took what Arco gave it.
                arco_agent_api::children::mark(&mut options, value == "enabled");
            }
            if !options
                .iter()
                .any(|option| option.id == id && option.current_value == value)
            {
                session.detach().await;
                return Err(bad_request(format!("Agent did not apply {id}={value}")));
            }
            if persist && let Err(error) = Self::save_option(core, &summary.id, id, value) {
                session.detach().await;
                return Err(error);
            }
        }
        Ok(())
    }

    async fn activate_session(
        self: &Arc<Self>,
        core: &Arc<Core>,
        id: &str,
        session: Arc<dyn Session>,
        events: mpsc::UnboundedReceiver<SessionEvent>,
    ) -> Result<Arc<dyn Session>> {
        // What holds now, with the restored choices. The queued reports are of the steps to it.
        let options = session.current_options().filter(|o| !o.is_empty());
        let (previous, previous_generation) = {
            let mut state = self.state.lock().unwrap();
            let previous_generation = state.generation;
            state.dismiss_choices(core);
            let previous = state.session.replace(session.clone());
            state.following = None;
            let running = state.active();
            state.relay.attach(running);
            if previous.is_some() {
                state.generation += 1;
            }
            if let Some(options) = options {
                let shown = std::mem::take(&mut state.options);
                state.set_options(&options);
                if state.options != shown {
                    let options = state.options.clone();
                    state.emit(core, ThreadEvent::Options { options });
                }
            }
            state.summary.live = true;
            state.count_turns();
            state.last_activity = Instant::now();
            state.raw_saved_at = None;
            // Opening a conversation attaches its session, which is not activity in it. Lists
            // order conversations by what happened in them, so selecting an old one leaves it
            // where it was.
            state.changed_without_bump(core);
            self.listen(state.generation, events, session.event_consumer());
            (previous, previous_generation)
        };
        if let Some(previous) = previous {
            self.persist_log(core, id, previous.clone(), previous_generation, false)
                .await;
            previous.detach().await;
        }
        self.request_index(core);
        Ok(session)
    }
}
