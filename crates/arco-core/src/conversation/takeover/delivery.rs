use super::*;

impl Core {
    pub(super) async fn prepare_member(self: &Arc<Self>, plan: &DispatchPlan) -> Result<()> {
        let intent = &plan.intent;
        let receipt = &intent.client_message_id;
        let mut prepared = self.remember_member(intent.thread_id.clone()).await;
        if prepared.is_ok() && plan.destination.is_none() {
            let core = self.clone();
            let key = receipt.clone();
            let agent = intent.target.agent_id.clone();
            prepared = tokio::task::spawn_blocking(move || {
                core.home.change_state(|state| {
                    state.provisional.insert(key, (agent, None));
                })
            })
            .await
            .map_err(internal)?;
        }
        if let Err(error) = prepared {
            let receipt = receipt.clone();
            self.ledger(move |db| {
                db.execute(
                    "UPDATE operation SET phase='rejected', estimate=0, reserved=0
                      WHERE receipt=?",
                    [receipt],
                )
                .map_err(internal)?;
                Ok(())
            })
            .await?;
            return Err(error);
        }
        Ok(())
    }

    pub(super) async fn dispatch_transfer(
        self: &Arc<Self>,
        plan: DispatchPlan,
        owner: &Thread,
        stop: &watch::Receiver<u64>,
    ) -> Delivery {
        let DispatchPlan {
            intent,
            destination,
            expected,
            reviewed,
            inherited,
            launch_cwd,
            writer_wait,
            admission,
        } = plan;
        let cancelled = stop.has_changed().unwrap_or(true) || self.is_shutting_down();
        let (reply_tx, reply_rx) = tokio::sync::mpsc::unbounded_channel();
        let trace = Arc::new(arco_agent_api::SubmissionTrace::default());
        let _ = trace.reservation.set(owner.reservation.clone());
        let _ = trace.target.set(expected);
        let fresh = destination
            .is_none()
            .then(|| (intent.target.clone(), launch_cwd.clone(), inherited.clone()));
        if *TIMING {
            let _ = trace.adapter_started.set(std::time::Instant::now());
        }
        let result = arco_agent_api::SUBMISSION_TRACE
            .scope(
                trace.clone(),
                arco_agent_api::REVIEWED_ACCESS.scope(
                    reviewed,
                    arco_agent_api::SUBMISSION_REPLY.scope(
                        reply_tx,
                        self.deliver_intent(cancelled, destination, launch_cwd, intent, inherited),
                    ),
                ),
            )
            .await;
        report_timing(&trace, writer_wait, admission);
        // A new session has no destination snapshot to consult on the next preview.
        if let Some((target, cwd, inherited)) = fresh {
            *owner.changed_access.lock().unwrap() = trace.changed_access.get().map(|access| {
                Box::new(super::super::ChangedAccess {
                    target,
                    cwd,
                    inherited,
                    access: access.clone(),
                })
            });
        }
        let cancelled =
            cancelled || owner.reservation.load(std::sync::atomic::Ordering::Acquire) == 5;
        if stop.has_changed().unwrap_or(true)
            && let Ok(summary) = &result
            && let Ok(thread) = self.thread(&summary.id).await
        {
            let _ = thread.interrupt().await;
        }
        Delivery {
            result,
            trace,
            cancelled,
            reply_rx,
        }
    }

    async fn deliver_intent(
        self: &Arc<Self>,
        cancelled: bool,
        destination: Option<String>,
        launch_cwd: Option<String>,
        intent: Intent,
        inherited: std::collections::BTreeMap<String, String>,
    ) -> Result<ThreadSummary> {
        if cancelled {
            Err(AgentError::new(ErrorCode::Busy, "Takeover cancelled"))
        } else if let Some(id) = destination.as_deref() {
            self.resume_target(id, &intent, &inherited).await
        } else {
            let mut options = intent.target.inference;
            options.extend(inherited);
            options.insert(intent.target.option_id, intent.target.model);
            self.start_with_delivery(
                ThreadStartParams {
                    parent_id: None,
                    agent_id: intent.target.agent_id,
                    cwd: launch_cwd.unwrap_or_default(),
                    content: intent.content,
                    options,
                    client_message_id: None,
                    recover_only: None,
                },
                true,
            )
            .await
            .map(|(summary, _)| summary)
        }
    }
}

fn report_timing(trace: &SubmissionTrace, writer_wait: u128, admission: u128) {
    if let Some(start) = trace.adapter_started.get() {
        use std::io::Write;
        let first = trace.first_write.get().map(|t| t.as_micros());
        let _ = writeln!(
            std::io::stderr().lock(),
            "arco-takeover writer_wait_us={writer_wait} admission_us={admission} adapter_to_write_us={first:?} adapter_total_us={}",
            start.elapsed().as_micros()
        );
    }
}
