use super::{
    AgentError, Arc, ConfigCategory, Core, ErrorCode, Intent, Result, ThreadSetOptionParams,
    ThreadSummary, bad_request, busy, ensure_idle, proven_rejection,
};
use arco_agent_api::is_access_option;

impl Core {
    pub(crate) async fn resume_target(
        self: &Arc<Self>,
        id: &str,
        p: &Intent,
        inherited: &std::collections::BTreeMap<String, String>,
    ) -> Result<ThreadSummary> {
        let thread = self.thread(id).await?;
        let mut snapshot = self.with_current_options(thread.snapshot(Some(1))).await?;
        ensure_idle(&snapshot)?;
        if snapshot.thread.live {
            snapshot.options = thread.confirmed_options();
            arco_agent_api::normalize_option_danger(&mut snapshot.options);
        }
        let option = snapshot
            .options
            .iter()
            .find(|o| {
                o.category == ConfigCategory::Model
                    && o.id == p.target.option_id
                    && (o
                        .choices
                        .iter()
                        .any(|c| c.value == p.target.model && !c.danger)
                        || (snapshot.thread.live
                            && crate::history::is_codex(&snapshot.thread.agent_id)
                            && snapshot
                                .thread
                                .cwd
                                .as_deref()
                                .is_some_and(|cwd| self.valid_target(cwd, &p.target))))
            })
            .ok_or_else(|| bad_request("Model no longer available"))?;
        let change = |value: String| ThreadSetOptionParams {
            thread_id: id.into(),
            option_id: option.id.clone(),
            value,
        };
        let changed = option.current_value != p.target.model;
        let mut restore = vec![option.clone()];
        let previous_access: Vec<_> = snapshot
            .options
            .iter()
            .filter(|o| is_access_option(o))
            .cloned()
            .collect();
        let saved = self.home.read_state(|state| {
            state
                .threads
                .get(id)
                .map(|overlay| overlay.options.clone())
                .unwrap_or_default()
        });
        let rollback = async |options: &[arco_proto::ConfigOption]| {
            // A provider can restore a live value as a side effect, while the temporary
            // choice remains saved for the next attachment.
            let persisted = if self.home.read_state(|state| {
                state
                    .threads
                    .get(id)
                    .is_some_and(|overlay| overlay.options != saved)
            }) {
                self.home.change_state(|state| {
                    if let Some(overlay) = state.threads.get_mut(id) {
                        overlay.options.clone_from(&saved);
                    }
                })
            } else {
                Ok(())
            };
            if snapshot.thread.live || thread.is_live() {
                self.restore_target_options(&thread, id, options, &previous_access)
                    .await?;
            }
            persisted.map_err(|_| self.target_restore_failed())
        };
        let apply = async |params| {
            thread.apply_option(params, true).await.map_err(|error| {
                if proven_rejection(error.code) {
                    error
                } else {
                    AgentError::new(
                        ErrorCode::AgentUnavailable,
                        format!(
                            "Destination settings failed before sending. {}",
                            error.message
                        ),
                    )
                }
            })
        };
        let mut options = if changed || !snapshot.thread.live {
            let applied = match apply(change(p.target.model.clone())).await {
                Ok(applied) => applied,
                Err(error) => {
                    rollback(&restore).await?;
                    return Err(error);
                }
            };
            if !applied
                .options
                .iter()
                .any(|o| o.id == option.id && o.current_value == p.target.model)
            {
                rollback(&restore).await?;
                return Err(busy());
            }
            applied.options
        } else {
            snapshot.options.clone()
        };
        // Only the core can supply access changes. Picker input remains inference-only.
        for (key, value) in p.target.inference.iter().chain(inherited) {
            let allowed = |o: &arco_proto::ConfigOption| {
                if inherited.contains_key(key) {
                    is_access_option(o)
                } else {
                    super::membership::inference_option(o)
                }
            };
            let Some(current) = options.iter().find(|o| {
                &o.id == key && allowed(o) && o.choices.iter().any(|c| &c.value == value)
            }) else {
                rollback(&restore).await?;
                return Err(bad_request("Model setting no longer available"));
            };
            if &current.current_value == value {
                continue;
            }
            if !inherited.contains_key(key) {
                if let Some(previous) = snapshot.options.iter().find(|o| &o.id == key && allowed(o))
                {
                    restore.push(previous.clone());
                } else {
                    // Restore model-specific controls before they disappear.
                    restore.insert(0, current.clone());
                }
            }
            match apply(ThreadSetOptionParams {
                thread_id: id.into(),
                option_id: key.clone(),
                value: value.clone(),
            })
            .await
            {
                Ok(applied) => options = applied.options,
                Err(error) => {
                    rollback(&restore).await?;
                    return Err(error);
                }
            }
        }
        if !options
            .iter()
            .any(|o| o.id == option.id && o.current_value == p.target.model)
            || !p
                .target
                .inference
                .iter()
                .chain(inherited)
                .all(|(key, value)| {
                    options
                        .iter()
                        .any(|o| &o.id == key && &o.current_value == value)
                })
        {
            rollback(&restore).await?;
            return Err(busy());
        }
        let sent = Self::submit_target(&thread, p).await;
        if let Err(e) = sent {
            if proven_rejection(e.code) {
                rollback(&restore).await?;
            }
            return Err(e);
        }
        if matches!(sent, Ok(false)) {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Receipt already used",
            ));
        }
        Ok(thread.snapshot(Some(1)).thread)
    }

    async fn restore_target_options(
        &self,
        thread: &Arc<crate::sessions::Thread>,
        id: &str,
        options: &[arco_proto::ConfigOption],
        access: &[arco_proto::ConfigOption],
    ) -> Result<()> {
        let mut current = thread.confirmed_options();
        for option in options.iter().chain(access) {
            if current
                .iter()
                .any(|o| o.id == option.id && o.current_value == option.current_value)
            {
                continue;
            }
            let change = |value: String| ThreadSetOptionParams {
                thread_id: id.into(),
                option_id: option.id.clone(),
                value,
            };
            match thread
                .apply_option(change(option.current_value.clone()), false)
                .await
            {
                Ok(applied)
                    if applied
                        .options
                        .iter()
                        .any(|o| o.id == option.id && o.current_value == option.current_value) =>
                {
                    current = applied.options;
                }
                _ => return Err(self.target_restore_failed()),
            }
        }
        let current = thread.confirmed_options();
        if arco_agent_api::reviewed_access(&current) != arco_agent_api::reviewed_access(access)
            || options
                .iter()
                .filter(|o| o.category == ConfigCategory::Model)
                .any(|option| {
                    !current
                        .iter()
                        .any(|o| o.id == option.id && o.current_value == option.current_value)
                })
        {
            return Err(self.target_restore_failed());
        }
        Ok(())
    }

    fn target_restore_failed(&self) -> AgentError {
        let _ = arco_agent_api::SUBMISSION_TRACE.try_with(|t| {
            t.restore_failed
                .store(true, std::sync::atomic::Ordering::Release)
        });
        self.home
            .log("Model or permission restoration failed after a rejected prompt");
        AgentError::new(
            ErrorCode::Busy,
            "Rejected delivery. Model or permission restoration failed. Open Usage to check the live settings.",
        )
    }

    async fn submit_target(thread: &Arc<crate::sessions::Thread>, p: &Intent) -> Result<bool> {
        let cancelled = arco_agent_api::SUBMISSION_TRACE
            .try_with(|t| {
                t.reservation
                    .get()
                    .is_some_and(|r| r.load(std::sync::atomic::Ordering::Acquire) == 5)
            })
            .unwrap_or(false);
        if cancelled {
            Err(AgentError::new(
                ErrorCode::Busy,
                "Takeover cancelled before sending",
            ))
        } else {
            thread
                .send_inner(
                    p.content.clone(),
                    Some(arco_proto::rpc::ThreadSendMode::Queue),
                    Some(("local".into(), p.client_message_id.clone())),
                    true,
                )
                .await
        }
    }
}
