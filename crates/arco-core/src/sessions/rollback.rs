use super::{
    AgentError, Arc, ContentBlock, Duration, ErrorCode, ItemKind, NoticeLevel, Path, Result,
    RewindFilesResult, ServerEvent, SideQuestion, Thread, ThreadOpenResult, ThreadSummary,
    bad_request, now, rollback_reload_error,
};

impl Thread {
    pub(crate) async fn rollback(
        &self,
        before_turn_id: &str,
        last_seen_user_message_id: &str,
    ) -> Result<ThreadOpenResult> {
        let _gate = self
            .route_gate
            .try_read()
            .map_err(|_| crate::conversation::busy())?;
        let core = self.core();
        let id = self.state.lock().unwrap().summary.id.clone();
        // The route gate keeps membership stable during this preflight.
        let managed = core.membership_ready(&id).await;
        let _operation = self.operations.lock().await;
        let summary = self.state.lock().unwrap().editable_history()?;
        core.check_agent_enabled(&summary.agent_id)?;
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        if !agent.history_edit_capabilities().rollback_conversation {
            return Err(bad_request("Agent does not support conversation rollback"));
        }
        let _history_guard = core.history_edits.write().await;
        self.release(false, Some(Duration::ZERO)).await?;
        let last_seen_native_id = self.rollback_target(last_seen_user_message_id)?;
        if managed {
            core.invalidate_coverage(summary.id.clone()).await?;
        }
        core.user_agent_call_on(&registry, &summary.agent_id, || {
            agent.rollback_conversation(
                &summary.native_id,
                summary.cwd.as_deref().map(Path::new),
                before_turn_id,
                &last_seen_native_id,
            )
        })
        .await?;
        if let Err(error) = core.home.change_state(|state| {
            state
                .threads
                .entry(summary.id.clone())
                .or_default()
                .history_rolled_back = true;
        }) {
            core.home.log(&format!(
                "Could not record history rollback for {}: {error}",
                summary.id
            ));
        }
        self.reload_after_rollback(&summary).await?;
        Ok(self.snapshot(None))
    }

    fn rollback_target(&self, last_seen_user_message_id: &str) -> Result<String> {
        let state = self.state.lock().unwrap();
        state.editable_history()?;
        let latest = state
            .items
            .iter()
            .rfind(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        if !latest.is_some_and(|item| item.id == last_seen_user_message_id) {
            return Err(bad_request(
                "The conversation changed. Reopen the message and try again",
            ));
        }
        if state.session.is_some() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Wait for the agent to become idle before editing history",
            ));
        }
        Ok(state
            .native_user_ids
            .get(last_seen_user_message_id)
            .map_or(last_seen_user_message_id, String::as_str)
            .to_owned())
    }

    pub(super) async fn retry_history_reload(&self) -> Result<()> {
        let _operation = self.operations.lock().await;
        let summary = {
            let state = self.state.lock().unwrap();
            if !state.history_reload_needed {
                return Ok(());
            }
            state.summary.clone()
        };
        let core = self.core();
        let _history_guard = core.history_edits.write().await;
        self.reload_after_rollback(&summary).await
    }

    async fn reload_after_rollback(&self, summary: &ThreadSummary) -> Result<()> {
        let core = self.core();
        let registry = core.registry();
        let transcript = core
            .user_agent_call_on(&registry, &summary.agent_id, || async {
                let agent = registry.get(&summary.agent_id)?;
                core.read_authoritative_history_items(&agent, summary).await
            })
            .await;
        let mut state = self.state.lock().unwrap();
        if transcript.is_ok() || !state.history_reload_needed {
            state.clear_items();
            let error = match transcript {
                Ok(transcript) => {
                    state.load_items(transcript.items);
                    state.merge_history_usage(transcript.usage);
                    None
                }
                Err(error) => Some(error),
            };
            state.history_reload_needed = error.is_some();
            state.update_status();
            state.index_pending.request_body();
            state.summary.updated_at = state.summary.updated_at.max(now());
            state.events.clear();
            state.seq += 1;
            state.history_since = state.seq;
            state.publish_change(&core);
            core.publish(ServerEvent::AppResync {});
            return error.map_or(Ok(()), Err).map_err(rollback_reload_error);
        }
        transcript.map(|_| ()).map_err(rollback_reload_error)
    }

    /// Runs beside the conversation, so it holds no operation lock while the agent answers.
    pub(crate) async fn side_question(self: &Arc<Self>, question: &str) -> Result<String> {
        let core = self.core();
        let agent_id = self.state.lock().unwrap().summary.agent_id.clone();
        if !core.agent_info(&agent_id).await?.capabilities.side_question {
            return Err(bad_request("Agent does not support side questions"));
        }
        let member = self.state.lock().unwrap().summary.id.clone();
        let (session, seq) = {
            let _gate = self
                .route_gate
                .try_read()
                .map_err(|_| crate::conversation::busy())?;
            let bound = core.membership_ready(&member).await;
            let _operation = self.operations.lock().await;
            let session = self.attach(None).await?;
            let seq = if bound {
                core.admit_native(
                    self.meter_snapshot(8, false),
                    &[ContentBlock::Text {
                        text: question.into(),
                    }],
                    None,
                    true,
                )
                .await?
            } else {
                None
            };
            self.state.lock().unwrap().side_questions += 1;
            (session, seq)
        };
        let _pending = SideQuestion(self);
        let registry = core.registry();
        if let Some((seq, expected)) = seq {
            let result = if expected.agent != agent_id
                || expected.account != core.target_account(&agent_id).flatten()
            {
                Err(bad_request("Review the side question destination again."))
            } else if let Err(error) = expected.verify(session.as_ref()) {
                Err(error)
            } else {
                core.submit_once(&registry, &agent_id, || session.side_question(question))
                    .await
            };
            if core
                .settle_side(seq, result.as_ref().err().map(|e| e.code))
                .await
                .is_err()
            {
                core.home.log("Side usage requires reconciliation");
            }
            result
        } else {
            core.user_agent_call_on(&registry, &agent_id, || session.side_question(question))
                .await
        }
    }

    pub(crate) async fn rewind_files(
        self: &Arc<Self>,
        user_message_id: &str,
        dry_run: bool,
        displays_skipped_links: bool,
    ) -> Result<RewindFilesResult> {
        let _operation = self.operations.lock().await;
        let summary = self.state.lock().unwrap().editable_history()?;
        let core = self.core();
        core.check_agent_enabled(&summary.agent_id)?;
        let registry = core.registry();
        let capabilities = registry.get(&summary.agent_id)?.history_edit_capabilities();
        if dry_run && !capabilities.preview_rewind_files {
            return Err(bad_request("Agent does not support file rewind previews"));
        }
        if !dry_run && !capabilities.rewind_files {
            return Err(bad_request("Agent does not support file rewind"));
        }
        let session = self.attach(None).await?;
        let _guard = registry.enter(&summary.agent_id, true).await?;
        let result = session.rewind_files(user_message_id, dry_run).await?;
        if !dry_run && !displays_skipped_links && result.can_rewind && result.skipped_links > 0 {
            let mut state = self.state.lock().unwrap();
            let event = state.notice_with_level(
                NoticeLevel::Warning,
                format!(
                    "File rewind skipped {} files because of links in their paths.",
                    result.skipped_links
                ),
            );
            state.emit(&core, event);
            state.changed(&core);
        }
        Ok(result)
    }
}
