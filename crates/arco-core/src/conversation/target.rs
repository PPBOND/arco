use super::{
    AgentError, Arc, ConfigCategory, Core, ErrorCode, Intent, Result, ThreadSetOptionParams,
    ThreadSummary, bad_request, busy, ensure_idle, proven_rejection,
};

impl Core {
    pub(super) async fn resume_target(
        self: &Arc<Self>,
        id: &str,
        p: &Intent,
    ) -> Result<ThreadSummary> {
        let thread = self.thread(id).await?;
        let snapshot = thread.snapshot(Some(1));
        ensure_idle(&snapshot)?;
        let option = snapshot
            .options
            .iter()
            .find(|o| {
                o.category == ConfigCategory::Model
                    && o.id == p.target.option_id
                    && o.choices
                        .iter()
                        .any(|c| c.value == p.target.model && !c.danger)
            })
            .ok_or_else(|| bad_request("Model no longer available"))?;
        let change = |value: String| ThreadSetOptionParams {
            thread_id: id.into(),
            option_id: option.id.clone(),
            value,
        };
        let changed = option.current_value != p.target.model;
        let restore = || self.restore_target_model(&thread, id, option, changed);
        if changed || !snapshot.thread.live {
            let applied = thread.apply_option(change(p.target.model.clone())).await?;
            if !applied
                .options
                .iter()
                .any(|o| o.id == option.id && o.current_value == p.target.model)
            {
                restore().await?;
                return Err(busy());
            }
        }
        let sent = Self::submit_target(&thread, p).await;
        if let Err(e) = sent {
            if proven_rejection(e.code) {
                restore().await?;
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

    async fn restore_target_model(
        &self,
        thread: &Arc<crate::sessions::Thread>,
        id: &str,
        option: &arco_proto::ConfigOption,
        changed: bool,
    ) -> Result<()> {
        let change = |value: String| ThreadSetOptionParams {
            thread_id: id.into(),
            option_id: option.id.clone(),
            value,
        };
        if changed
            && !thread
                .apply_option(change(option.current_value.clone()))
                .await
                .is_ok_and(|state| {
                    state
                        .options
                        .iter()
                        .any(|o| o.id == option.id && o.current_value == option.current_value)
                })
        {
            let _ = arco_agent_api::SUBMISSION_TRACE.try_with(|t| {
                t.restore_failed
                    .store(true, std::sync::atomic::Ordering::Release)
            });
            self.home
                .log("Model restore failed after a rejected prompt");
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Rejected delivery. Model restoration failed. Open Usage on the desktop to confirm the live model.",
            ));
        }
        Ok(())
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
