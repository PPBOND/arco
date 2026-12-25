use super::{
    AgentError, Arc, BTreeMap, Core, ErrorCode, HandoffCache, Intent, LiveOrigin,
    OptionalExtension, Preview, Result, Route, ThreadOpenResult, ThreadStatus, TransactionBehavior,
    access, anchor, automatic_allowance, bad_request, blocks, busy, check_pending_delivery,
    check_reservation_clear, command, digest, estimate, extract, handoff_capacity, inactive_member,
    internal, observe, occupancy, params, prepare_history, prior_prefixes, render_section,
    require_route_choice, route, same_source, scoped_history, select_history, source_scope,
    strip_prior_handoffs, target_capacity, warning_threshold,
};

use super::{Section, prefix::PrefixProof, retained::RetainedHistory};
use arco_proto::conversation::Target;
use rusqlite::Transaction;

mod ledger;
mod projection;

struct SourceReview {
    candidate: Option<HandoffCache>,
    reuse: Option<u64>,
    origin: Option<LiveOrigin>,
    pages: u8,
}

struct RouteState {
    route: Route,
    source: ThreadOpenResult,
    prefixes: Vec<PrefixProof>,
    model_room: Option<u64>,
    model_warn_room: Option<u64>,
}

struct Capacity {
    available: u64,
    window_remaining: Option<u64>,
    work_reserve: u64,
    warning_at: Option<u64>,
}

#[derive(Default)]
struct Transfer {
    sections: Vec<Section>,
    permissions: Vec<String>,
    omissions: Vec<String>,
}

type EarlierSource = (ThreadOpenResult, Vec<PrefixProof>, Option<RetainedHistory>);

impl Core {
    pub(super) async fn prepare_route(
        self: &Arc<Self>,
        intent: &Intent,
        content_key: &str,
    ) -> Result<(Route, ThreadOpenResult, Preview)> {
        let native = intent
            .thread_id
            .split_once(':')
            .is_some_and(|(agent, _)| agent == intent.target.agent_id);
        let (source, review) = self.review_source(intent, native).await?;
        let mut state = self.read_route(intent, native, source).await?;
        if state.route.active != intent.thread_id {
            return Err(inactive_member());
        }
        let cross = state.source.thread.agent_id != intent.target.agent_id;
        if cross {
            state.route.replace_deleted(|id| self.thread_deleted(id));
        } else {
            state.route.destination = Some(intent.thread_id.clone());
        }
        let allowance = review
            .reuse
            .unwrap_or_else(|| automatic_allowance(&state.source, intent.history_pages));
        let mut transfer = Transfer::default();
        let capacity = self
            .transfer_capacity(intent, &mut state, &mut transfer, native, allowance)
            .await?;
        if let Some(mode) = &intent.target.permission_mode
            && (!cross
                || intent.target.agent_id != "dario"
                || state.route.inherited.get("mode") != Some(mode))
        {
            return Err(bad_request(
                "Destination permission mode is no longer available",
            ));
        }
        if cross {
            if command(&intent.content) {
                transfer
                    .omissions
                    .push("Native slash command · no handoff".into());
            } else {
                (state, transfer) = self
                    .project_route(
                        intent,
                        state,
                        review,
                        transfer,
                        allowance,
                        capacity.available,
                    )
                    .await?;
            }
        }
        if state.route.gap.is_some() {
            transfer
                .omissions
                .push("Deleted destination · a new session will start".into());
        }
        let preview = self.route_preview(intent, content_key, &state, capacity, transfer)?;
        Ok((state.route, state.source, preview))
    }

    fn cached_review(&self, intent: &Intent, native: bool) -> Option<HandoffCache> {
        if !native && intent.approval.is_some() && !command(&intent.content) {
            self.ledger_store
                .preview
                .lock()
                .unwrap()
                .take()
                .filter(|v| v.created.elapsed().as_secs() <= 90)
        } else {
            None
        }
    }

    async fn review_source(
        self: &Arc<Self>,
        intent: &Intent,
        native: bool,
    ) -> Result<(ThreadOpenResult, SourceReview)> {
        let pages = intent.history_pages.min(3);
        let actor = self.sessions.get(&intent.thread_id);
        let stamp = actor.as_ref().and_then(|a| a.handoff_revision());
        let candidate = self.cached_review(intent, native);
        let reuse = candidate
            .as_ref()
            .filter(|v| {
                v.origin.as_ref().is_some_and(|origin| {
                    origin.pages == pages
                        && stamp == Some(origin.revision)
                        && actor
                            .as_ref()
                            .is_some_and(|a| origin.actor.ptr_eq(&Arc::downgrade(a)))
                })
            })
            .map(|c| c.allowance);
        let minimal = native || reuse.is_some();
        let limit = if minimal {
            0
        } else {
            192 * (1 + usize::from(pages))
        };
        let source = self
            .handoff_sample(&intent.thread_id, limit, !minimal)
            .await?;
        let origin = actor
            .as_ref()
            .zip(stamp)
            .filter(|(a, rev)| a.handoff_revision() == Some(*rev) && source.seq == rev.1)
            .map(|(a, revision)| LiveOrigin {
                actor: Arc::downgrade(a),
                revision,
                pages,
            });
        if reuse.is_some() && origin.is_none() {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Review refreshed context before sending",
            ));
        }
        self.validate_destination(intent, &source)?;
        Ok((
            source,
            SourceReview {
                candidate,
                reuse,
                origin,
                pages,
            },
        ))
    }

    fn validate_destination(&self, intent: &Intent, source: &ThreadOpenResult) -> Result<()> {
        let cwd = source
            .thread
            .cwd
            .as_deref()
            .ok_or_else(|| bad_request("Missing workspace"))?;
        if !self.valid_target(cwd, &intent.target) {
            return Err(bad_request("Refresh the model catalogue"));
        }
        Ok(())
    }
    async fn inspect_destination(
        self: &Arc<Self>,
        intent: &Intent,
        state: &mut RouteState,
        permissions: &mut Vec<String>,
        native: bool,
    ) -> Result<(Option<u64>, (Option<u64>, Option<u64>))> {
        let source = &state.source;
        let route = &mut state.route;
        if native {
            // Some providers reset mode or approvals when the model changes.
            route.inherited = source
                .options
                .iter()
                .filter(|o| {
                    arco_agent_api::is_access_option(o)
                        && !o.current_value.is_empty()
                        && o.choices.iter().any(|c| c.value == o.current_value)
                })
                .map(|o| (o.id.clone(), o.current_value.clone()))
                .collect();
            return Ok((
                occupancy(source),
                target_capacity(source, &intent.target.model),
            ));
        }
        let Some(destination) = &route.destination else {
            self.default_access(intent, source, route, permissions);
            return Ok((None, (None, None)));
        };
        let dest = self.handoff_sample(destination, 0, false).await?;
        if dest.thread.cwd != source.thread.cwd || dest.thread.agent_id != intent.target.agent_id {
            return Err(busy());
        }
        if source.thread.agent_id != intent.target.agent_id {
            route.review_permissions(source, &intent.target, &dest.options, permissions, false);
        }
        let used = occupancy(&dest);
        let capacity = target_capacity(&dest, &intent.target.model);
        if dest.thread.id != source.thread.id
            && !matches!(
                dest.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            )
        {
            let baseline = dest;
            self.ledger(move |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                observe(&tx, &baseline).map_err(internal)?;
                tx.commit().map_err(internal)
            })
            .await?;
        }
        Ok((used, capacity))
    }

    fn default_access(
        &self,
        intent: &Intent,
        source: &ThreadOpenResult,
        route: &mut Route,
        permissions: &mut Vec<String>,
    ) {
        let params = arco_proto::rpc::AgentOptionsParams {
            agent_id: intent.target.agent_id.clone(),
            cwd: source.thread.cwd.clone(),
            selected: Some(BTreeMap::from([(
                intent.target.option_id.clone(),
                intent.target.model.clone(),
            )])),
            prepare: Some(false),
            thread_id: None,
        };
        let catalog = self.cached_catalogue(&params);
        let start = permissions.len();
        route.review_permissions(source, &intent.target, &catalog.options, permissions, true);
        if let Some(owner) = self.sessions.get(&intent.thread_id)
            && let Some(observed) = owner.changed_access.lock().unwrap().as_ref()
            && observed.target == intent.target
            && observed.cwd == source.thread.cwd
            && observed.inherited == route.inherited
        {
            permissions.truncate(start);
            route.reviewed_access.clone_from(&observed.access);
            permissions.extend(
                observed
                    .access
                    .iter()
                    .map(|v| format!("Target updated · {v}")),
            );
            if observed.access.is_empty() {
                permissions.push("Target permissions unknown".into());
            }
        }
    }

    async fn transfer_capacity(
        self: &Arc<Self>,
        intent: &Intent,
        state: &mut RouteState,
        transfer: &mut Transfer,
        native: bool,
        allowance: u64,
    ) -> Result<Capacity> {
        let cross = state.source.thread.agent_id != intent.target.agent_id;
        let body = blocks(&intent.content);
        let mut available = intent
            .allowance
            .unwrap_or(allowance)
            .min(arco_proto::conversation::COMPLEX_CONTEXT);
        transfer.permissions = access(&state.source.options)
            .into_iter()
            .map(|v| format!("Source · {v}"))
            .collect();
        let (used, capacity) = self
            .inspect_destination(intent, state, &mut transfer.permissions, native)
            .await?;
        let context = used.unwrap_or_default();
        let route = &state.route;
        let (ceiling, window_remaining, work_reserve) =
            handoff_capacity(available, capacity.0, capacity.1, body);
        if cross {
            available = ceiling;
        }
        if cross && (used.is_none() || window_remaining.is_none()) {
            transfer
                .omissions
                .push("Destination capacity unknown · conservative limit".into());
        }
        available = limit_by_budget(intent, state, context, body, available);
        let warning_room = intent
            .warning
            .or(route.warn)
            .filter(|w| *w > 0)
            .map(|w| w.saturating_sub(route.spent))
            .into_iter()
            .chain(state.model_warn_room)
            .min();
        let warning_at = warning_threshold(warning_room, context, body);
        Ok(Capacity {
            available,
            window_remaining,
            work_reserve,
            warning_at,
        })
    }

    fn preview_digest(
        account: &Option<Option<String>>,
        intent: &Intent,
        content_key: &str,
        state: &RouteState,
        capacity: &Capacity,
        text: &str,
        (permissions, omissions): (&[String], &[String]),
    ) -> Result<String> {
        let route = &state.route;
        let source = &state.source;
        let Capacity {
            available,
            window_remaining,
            work_reserve,
            warning_at,
        } = *capacity;
        let key = digest((
            &intent.thread_id,
            &intent.target,
            content_key,
            (&route.destination, &route.gap, &permissions, &omissions),
            route.revision,
            &source.thread.cwd,
            account,
            &text,
            (available, window_remaining, work_reserve, warning_at),
            intent.budget,
            intent.model_budget,
            intent.warning,
            intent.history_pages,
        ))?;
        if intent.current_source_only {
            digest((&key, intent.current_source_only))
        } else {
            Ok(key)
        }
    }

    fn route_preview(
        &self,
        intent: &Intent,
        content_key: &str,
        state: &RouteState,
        capacity: Capacity,
        transfer: Transfer,
    ) -> Result<Preview> {
        let Transfer {
            sections,
            permissions,
            omissions,
        } = transfer;

        let source = &state.source;
        let route = &state.route;
        let cross = source.thread.agent_id != intent.target.agent_id;
        let truncated = !omissions.is_empty();
        let text = render_handoff(&sections);
        let tokens = estimate(&text);
        let account = self.target_account(&source.thread.agent_id);
        let digest = Self::preview_digest(
            &account,
            intent,
            content_key,
            state,
            &capacity,
            &text,
            (&permissions, &omissions),
        )?;

        Ok(Preview {
            sections,
            omissions,
            access: permissions,
            requires_access: cross,
            enrolls: !self.managed_thread(&intent.thread_id),
            source: format!(
                "{} · {}",
                source.thread.agent_id,
                account.flatten().as_deref().unwrap_or("?")
            ),
            destination: format!(
                "{} · {}",
                intent.target.agent_id,
                intent.target.account.as_deref().unwrap_or("?")
            ),
            digest,
            text,
            tokens,
            available: capacity.available,
            window_remaining: capacity.window_remaining,
            work_reserve: capacity.work_reserve,
            spent: route.spent,
            warning: capacity.warning_at.is_some_and(|at| tokens >= at),
            warning_at: capacity.warning_at,
            truncated,
            resume: route.destination.is_some(),
        })
    }
}

fn limit_by_budget(
    intent: &Intent,
    state: &RouteState,
    context: u64,
    body: u64,
    mut available: u64,
) -> u64 {
    let route = &state.route;
    let conversation_room = intent
        .budget
        .or(route.limit)
        .filter(|limit| *limit > 0)
        .map(|n| n.saturating_sub(route.spent));
    if let Some(headroom) = conversation_room.into_iter().chain(state.model_room).min() {
        let room = headroom.saturating_sub(1024) / 3;
        let safe = room
            .saturating_sub(context)
            .saturating_sub(64)
            .saturating_mul(4)
            / 5;
        available = available.min(safe.saturating_sub(body));
    }
    available
}

fn render_handoff(sections: &[Section]) -> String {
    if sections.is_empty() {
        String::new()
    } else {
        format!(
            "{}{}\n",
            arco_proto::conversation::HANDOFF_HEADER,
            sections.iter().map(render_section).collect::<String>()
        )
    }
}
