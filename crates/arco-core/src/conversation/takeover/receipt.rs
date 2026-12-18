//! Check idempotence before acquiring the route gate or contacting an agent.
use super::{
    AgentError, Arc, Core, ErrorCode, Intent, Result, ThreadSummary, bad_request, digest, internal,
};
use rusqlite::OptionalExtension;

pub(super) struct Request {
    pub(super) intent: Intent,
    pub(super) fingerprint: String,
    pub(super) content_key: String,
}

pub(super) async fn prepare(intent: Intent) -> Result<Request> {
    if intent.client_message_id.is_empty()
        || intent.client_message_id.len() > 128
        || intent.content.is_empty()
    {
        return Err(bad_request("Expected a receipt and message"));
    }
    tokio::task::spawn_blocking(move || {
        let content_key = digest(&intent.content)?;
        let fingerprint = digest((
            &intent.thread_id,
            &intent.target,
            &content_key,
            &intent.handoff,
            &intent.approval,
            intent.allow_access_change,
            intent.allow_transfer,
            &intent.approved_sources,
            intent.history_pages,
            intent.budget,
            intent.model_budget,
            intent.warning,
        ))?;
        let fingerprint = if intent.current_source_only {
            digest((&fingerprint, intent.current_source_only))?
        } else {
            fingerprint
        };
        Ok(Request {
            intent,
            fingerprint,
            content_key,
        })
    })
    .await
    .map_err(internal)?
}

impl Core {
    pub(super) async fn previous_delivery(
        self: &Arc<Self>,
        intent: &Intent,
        fingerprint: &str,
    ) -> Result<Option<ThreadSummary>> {
        let receipt = intent.client_message_id.clone();
        let prior = self
            .ledger({
                move |db| {
                    db.query_row(
                        "SELECT fingerprint,target,phase FROM operation WHERE receipt=?",
                        [receipt],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(internal)
                }
            })
            .await?;
        let Some((hash, target, phase)) = prior else {
            return if intent.recover_only {
                Err(unknown_delivery())
            } else {
                Ok(None)
            };
        };
        if hash == fingerprint
            && matches!(phase.as_str(), "confirmed" | "possible" | "settled")
            && let Some(id) = target
        {
            return Ok(Some(self.thread(&id).await?.snapshot(Some(1)).thread));
        }
        if hash != fingerprint && !legacy_match(intent, &hash)? {
            return Err(bad_request("Receipt belongs to a different intent"));
        }
        if matches!(phase.as_str(), "rejected" | "cancelled" | "superseded") {
            return Err(AgentError::new(
                ErrorCode::Busy,
                format!("Stored disposition: {phase}"),
            ));
        }
        Err(unknown_delivery())
    }
}

fn unknown_delivery() -> AgentError {
    AgentError::new(
        ErrorCode::DeliveryUnknown,
        "Check the native history before sending again",
    )
}

fn legacy_match(intent: &Intent, hash: &str) -> Result<bool> {
    // Receipts written by the earlier desktop candidate predate historyPages.
    if !intent.recover_only
        || intent.current_source_only
        || intent.history_pages != 0
        || !intent.approved_sources.is_empty()
    {
        return Ok(false);
    }
    Ok(hash
        == digest((
            &intent.thread_id,
            &intent.target,
            &intent.content,
            &intent.handoff,
            &intent.approval,
            intent.allow_access_change,
            intent.allow_transfer,
            intent.budget,
            intent.model_budget,
            intent.warning,
        ))?)
}
