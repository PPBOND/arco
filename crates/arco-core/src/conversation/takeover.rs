use super::{
    AgentError, Arc, AuthState, ContentBlock, Core, ErrorCode, Intent, Reservation, Result,
    ThreadStartParams, ThreadSummary, TransactionBehavior, align_segments, approved_anchors,
    bad_request, bind_source, blocks, body_bytes, busy, check_model, check_pending_delivery,
    command, digest, ensure_idle, estimate, handoff_capacity, internal, latch_dispatch_warning,
    occupancy, params, promote_target, proven_rejection, redact, remember_prefix, repair_pending,
    require_route_choice, reserve, retry_record, route, save_history, stage_body, target_capacity,
};

use super::{Preview, Route, ThreadOpenResult, permissions::Carried, preview::free_route};
use crate::sessions::Thread;
use arco_agent_api::{SubmissionReply, SubmissionTrace, WriteTarget};
use rusqlite::{Connection, Transaction};
use std::sync::atomic::Ordering;
use tokio::sync::{mpsc::UnboundedReceiver, watch};
mod admission;
mod delivery;
pub(super) use delivery::check_with;
mod settlement;

// Opt-in diagnostics. No message, thread, account or model identifiers.
static TIMING: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("ARCO_TAKEOVER_TIMING").is_some());

struct ReviewedTransfer {
    intent: Intent,
    source: ThreadOpenResult,
    route: Route,
    preview: Preview,
    text: String,
    anchors: Vec<String>,
    cross: bool,
}

struct DispatchPlan {
    intent: Intent,
    destination: Option<String>,
    expected: WriteTarget,
    carried: Carried,
    launch_cwd: Option<String>,
    writer_wait: u128,
    admission: u128,
}

struct ReceiptContext {
    receipt: String,
    root: String,
    agent: String,
    next: u64,
    gap: Option<String>,
    limit: Option<u64>,
    warning: Option<u64>,
    previous_model: Option<String>,
    fresh: bool,
}

struct Delivery {
    result: Result<ThreadSummary>,
    trace: Arc<SubmissionTrace>,
    cancelled: bool,
    reply_rx: UnboundedReceiver<SubmissionReply>,
}

mod approval;
mod receipt;
impl Core {
    pub(crate) async fn takeover(self: &Arc<Self>, submission: Intent) -> Result<ThreadSummary> {
        let receipt::Request {
            intent,
            fingerprint,
            content_key,
        } = receipt::prepare(submission).await?;
        if let Some(existing) = self.previous_delivery(&intent, &fingerprint).await? {
            return Ok(existing);
        }
        let _lifecycle = self.ledger_store.lifecycle.try_read().map_err(|_| busy())?;
        let owner = self.preview_owner(&intent.thread_id).await?;
        let _gate = free_route(&owner).await?;
        let mut stop = owner.cancel_route.subscribe();
        owner.reservation.store(1, Ordering::Release);
        let _reservation = Reservation(&owner.reservation);
        self.wait_for_turn(&owner, &mut stop, &intent).await?;
        let transfer = self.review_transfer(intent, &content_key).await?;
        let destination = match &transfer.route.destination {
            Some(id) if id != &transfer.intent.thread_id => Some(self.thread(id).await?),
            _ => None,
        };
        let _dest_gate = match &destination {
            Some(destination) => Some(free_route(destination).await?),
            None => None,
        };
        let (plan, context) = self
            .admit_transfer(transfer, destination.as_ref(), &stop, fingerprint)
            .await?;
        self.prepare_member(&plan).await?;
        let delivery = self.dispatch_transfer(plan, &owner, &stop).await;
        let target = self.record_transfer(context, delivery).await?;
        // The first message can arrive before the route commits. Refresh both open views
        // after the commit without forcing unrelated conversations to reopen.
        let previous = owner.header().thread;
        if previous.id != target.id {
            let current = self
                .sessions
                .get(&target.id)
                .map_or_else(|| target.clone(), |thread| thread.header().thread);
            self.publish(arco_proto::rpc::ServerEvent::ThreadsUpserted {
                threads: vec![previous, current],
            });
        }
        Ok(target)
    }

    async fn review_transfer(
        self: &Arc<Self>,
        mut intent: Intent,
        content_key: &str,
    ) -> Result<ReviewedTransfer> {
        let (route, source, preview) = self.prepare_route(&intent, content_key).await?;
        let cross = source.thread.agent_id != intent.target.agent_id;
        if intent.approval.as_ref() != Some(&preview.digest) {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        if preview.requires_access && !intent.allow_access_change {
            return Err(bad_request("Review destination permissions first"));
        }
        let text = intent.handoff.take().unwrap_or_default();
        let verified = tokio::task::spawn_blocking(move || {
            approval::verify_quotes(&intent, &preview, &text)?;
            let anchors = approved_anchors(&source, &preview.sections, &text)?;
            Ok::<_, AgentError>((anchors, source, preview, text, intent))
        })
        .await
        .map_err(internal)??;
        let (anchors, source, preview, text, intent) = verified;
        if (!cross && !text.is_empty()) || estimate(&text) > preview.available {
            return Err(bad_request("Review handoff size"));
        }
        Ok(ReviewedTransfer {
            intent,
            source,
            preview,
            route,
            text,
            anchors,
            cross,
        })
    }

    async fn validate_transfer(
        self: &Arc<Self>,
        transfer: &ReviewedTransfer,
        current: &ThreadOpenResult,
        stop: &watch::Receiver<u64>,
    ) -> Result<bool> {
        let ReviewedTransfer {
            intent,
            source,
            route,
            preview,
            text,
            cross,
            ..
        } = transfer;
        ensure_idle(current)?;
        if *cross
            && !(self.carried(&current.thread, &current.options).await).is_like(&route.carried)
        {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        if current.thread.cwd != source.thread.cwd
            || !self.valid_target(
                current.thread.cwd.as_deref().unwrap_or_default(),
                &intent.target,
            )
        {
            return Err(busy());
        }
        let info = self.agent_info(&intent.target.agent_id).await?;
        if info.auth.account != intent.target.account
            || !info.installed
            || info.auth.state == AuthState::Required
            || info.error.is_some()
        {
            return Err(bad_request("Target unavailable"));
        }
        if !info.capabilities.image_input
            && intent
                .content
                .iter()
                .any(|c| matches!(c, ContentBlock::Image { .. }))
        {
            return Err(bad_request("Target cannot accept images"));
        }
        if stop.has_changed().unwrap_or(true) {
            return Err(AgentError::new(ErrorCode::Busy, "Takeover cancelled"));
        }
        if let Some(id) = &route.destination {
            let dest = self.open_with_output(id, Some(1), true).await?.0;
            ensure_idle(&dest)?;
            if *cross {
                Self::validate_handoff(current, &dest, intent, preview, text)?;
            }
        }
        Ok(info.capabilities.image_input)
    }

    fn validate_handoff(
        current: &ThreadOpenResult,
        dest: &ThreadOpenResult,
        intent: &Intent,
        preview: &Preview,
        text: &str,
    ) -> Result<()> {
        let (window, used) = target_capacity(dest, &intent.target.model);
        let capacity_now =
            handoff_capacity(preview.available, window, used, blocks(&intent.content)).0;
        if estimate(text) > capacity_now {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        if dest.thread.cwd != current.thread.cwd {
            return Err(busy());
        }
        Ok(())
    }
}
