use super::{
    AgentError, Arc, ConfigCategory, Core, ErrorCode, Intent, Result, ThreadSetOptionParams,
    ThreadSummary, bad_request, busy, permissions::Carried, proven_rejection,
    reconciliation::idle_summary, takeover::check_with,
};
use crate::sessions::Thread;
use arco_proto::ConfigOption;

impl Core {
    pub(crate) async fn resume_target(
        self: &Arc<Self>,
        id: &str,
        p: &Intent,
        carried: Carried,
    ) -> Result<ThreadSummary> {
        let thread = self.thread(id).await?;
        // Only the attached agent can confirm the options needed for rollback.
        let summary = idle_summary(&thread)?;
        let native = id == p.thread_id;
        let mut original = thread
            .confirmed_route_options(&p.target.option_id, native)
            .await?;
        arco_agent_api::normalize_option_danger(&mut original);
        let agent = summary.agent_id.clone();
        let carried = if native {
            // Another model must not change what the conversation may do.
            Carried::new(&agent, Some(original.clone()))
        } else {
            carried
        };
        let usual = self.usual_options(summary.cwd.clone(), &p.target);
        let rule = carried.clone().rule(agent.clone(), usual.clone());
        check_with(rule.clone());
        idle_summary(&thread)?;
        let option = original
            .iter()
            .find(|o| {
                o.category == ConfigCategory::Model
                    && o.id == p.target.option_id
                    && match o
                        .choices
                        .iter()
                        .find(|choice| choice.value == p.target.model)
                    {
                        Some(choice) => !choice.danger,
                        None => {
                            crate::history::is_codex(&agent)
                                && agent == p.target.agent_id
                                && summary
                                    .cwd
                                    .as_deref()
                                    .is_some_and(|cwd| self.valid_target(cwd, &p.target))
                        }
                    }
            })
            .ok_or_else(|| bad_request("Model no longer available"))?;
        let change = |option: &str, value: &str| ThreadSetOptionParams {
            thread_id: id.into(),
            option_id: option.into(),
            value: value.into(),
        };
        let setting_error = |error: AgentError| {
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
        };
        let saved = self.home.saved_thread_options(id);
        let mut before = Some(original.clone());
        let model_change = if option.current_value != p.target.model || !summary.live {
            Some(
                thread
                    .apply_option(change(&option.id, &p.target.model), Some(&mut before))
                    .await,
            )
        } else {
            None
        };
        let model_applied = model_change.as_ref().is_some_and(|result| result.is_ok());
        let prior = before
            .as_deref_mut()
            .and_then(|options| Thread::model_rollback_options(options, &option.id));
        let mut restore = prior
            .iter()
            .map(|(model, _)| model.clone())
            .collect::<Vec<_>>();
        restore.extend(
            before
                .iter()
                .flatten()
                .filter(|o| super::membership::inference_option(o))
                .cloned(),
        );
        let mut touched = model_change.is_some();
        let rollback = async |options: &[ConfigOption], touched: bool| {
            // A provider can restore a live value as a side effect, while the temporary
            // choice remains saved for the next attachment.
            let persisted = self.home.restore_saved_thread_options(id, &saved);
            if touched && (model_applied || before.is_some() || summary.live || thread.is_live()) {
                let (_, previous_access) =
                    prior.as_ref().ok_or_else(|| self.target_restore_failed())?;
                thread
                    .restore_live_options(id, options, previous_access)
                    .await
                    .map_err(|_| self.target_restore_failed())?;
                if thread.live_options().is_none_or(|current| {
                    before
                        .iter()
                        .flatten()
                        .filter(|o| super::membership::inference_option(o))
                        .any(|old| {
                            !current.iter().any(|option| {
                                option.id == old.id && option.current_value == old.current_value
                            })
                        })
                }) {
                    return Err(self.target_restore_failed());
                }
            }
            persisted.map_err(|_| self.target_restore_failed())
        };
        let mut options = if let Some(result) = model_change {
            let applied = match result.map_err(setting_error) {
                Ok(applied) => applied,
                Err(error) => {
                    rollback(&restore, touched).await?;
                    return Err(error);
                }
            };
            if !applied
                .options
                .iter()
                .any(|o| o.id == option.id && o.current_value == p.target.model)
            {
                rollback(&restore, touched).await?;
                return Err(busy());
            }
            applied.options
        } else {
            original.clone()
        };
        // The client chooses only how the model works. The core alone decides about the access.
        for (key, value) in &p.target.inference {
            let Some(current) = options.iter().find(|o| {
                &o.id == key
                    && super::membership::inference_option(o)
                    && o.choices.iter().any(|c| &c.value == value)
            }) else {
                rollback(&restore, touched).await?;
                return Err(bad_request("Model setting no longer available"));
            };
            if &current.current_value == value {
                continue;
            }
            if !restore.iter().any(|o| &o.id == key) {
                // Restore model-specific controls before they disappear.
                restore.insert(0, current.clone());
            }
            touched = true;
            let applied = thread.apply_option(change(key, value), None).await;
            match applied.map_err(setting_error) {
                Ok(applied) => options = applied.options,
                Err(error) => {
                    rollback(&restore, touched).await?;
                    return Err(error);
                }
            }
        }
        let confirmed = |options: &[ConfigOption], id: &str, value: &str| {
            let mut options = options.iter();
            options.any(|o| o.id == id && o.current_value == value)
        };
        let settings = carried.settings(&agent, &options, &usual);
        for (key, value) in &settings {
            if !confirmed(&options, key, value) {
                touched = true;
                // An agent can refuse one of them. What counts is what it may do in the end.
                if let Ok(applied) = thread.apply_option(change(key, value), None).await {
                    options = applied.options;
                }
            }
        }
        let live = || {
            let mut options = thread.confirmed_options();
            arco_agent_api::normalize_option_danger(&mut options);
            options
        };
        for (key, value) in rule(&live()).into_iter().flat_map(|excess| excess.change) {
            touched = true;
            let _ = thread.apply_option(change(&key, &value), None).await;
        }
        let options = live();
        if let Some(excess) = rule(&options) {
            rollback(&restore, touched).await?;
            let reason = format!("{}{}", arco_agent_api::TARGET_ACCESS_WIDER, excess.what);
            return Err(bad_request(reason));
        }
        let mut inference = p.target.inference.iter();
        if !confirmed(&options, &option.id, &p.target.model)
            || !inference.all(|(key, value)| confirmed(&options, key, value))
        {
            rollback(&restore, touched).await?;
            return Err(busy());
        }
        let sent = Self::submit_target(&thread, p).await;
        if let Err(e) = sent {
            if proven_rejection(e.code) {
                rollback(&restore, touched).await?;
            }
            return Err(e);
        }
        if matches!(sent, Ok(false)) {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Receipt already used",
            ));
        }
        Ok(thread.header().thread)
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
