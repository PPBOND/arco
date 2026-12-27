use super::{
    AgentError, Arc, BTreeMap, Core, ErrorCode, HandoffCache, Intent, LiveOrigin,
    OptionalExtension, Preview, Result, Route, ThreadOpenResult, ThreadStatus, ThreadSummary,
    TransactionBehavior, access, anchor, automatic_allowance, bad_request, blocks, busy,
    check_pending_delivery, check_reservation_clear, command, digest, estimate, extract,
    handoff_capacity, inactive_member, internal, observe, occupancy, params, prepare_history,
    prior_prefixes, render_section, require_route_choice, route, same_source, scoped_history,
    select_history, source_scope, strip_prior_handoffs, target_capacity, warning_threshold,
};

use super::{Section, permissions::Carried, prefix::PrefixProof, retained::RetainedHistory};
use crate::access::Access;
use arco_proto::{ConfigOption, conversation::Target};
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
    /// How the destination begins a new conversation.
    usual: Vec<ConfigOption>,
}

impl RouteState {
    fn offers_mode(&self, mode: &str) -> bool {
        let mut modes = self.usual.iter().filter(|option| option.id == "mode");
        modes.any(|option| option.choices.iter().any(|choice| choice.value == mode))
    }
}

/// How long a switch waits until the session of its source says what that may do.
const LONGEST_LOOK: std::time::Duration = std::time::Duration::from_secs(20);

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
            && !(cross && state.offers_mode(mode))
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
        if !native
            && intent.approval.is_none()
            && let Some(actor) = &actor
        {
            self.learn_access(actor).await;
        }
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
    /// Finds out what a conversation may do that has had no session in Arco yet, for example because
    /// it began in another program. Only its agent knows, so its session is opened. Nothing is sent
    /// there. If that fails, the user wants to go on with full access, see `Carried::level`.
    async fn learn_access(self: &Arc<Self>, source: &Arc<crate::sessions::Thread>) {
        let ThreadOpenResult {
            thread, options, ..
        } = source.snapshot(Some(1));
        // The modes of any other agent mean nothing to Arco, and count as full access anyway.
        if !Access::knows(&thread.agent_id) || self.carried(&thread, &options).await.is_known() {
            return;
        }
        let core = self.clone();
        // A session that is only half open when nobody waits any more would be lost.
        let opened = tokio::spawn(async move {
            // Pages of the history can only be read while no session runs, so all of it comes first.
            let source = core.thread(&thread.id).await?;
            source.confirmed_route_options("model", true).await
        });
        match tokio::time::timeout(LONGEST_LOOK, opened).await {
            Ok(Ok(Ok(_))) => {}
            Ok(Ok(Err(error))) => self.home.log(&format!(
                "Could not learn what a conversation may do: {error}"
            )),
            Ok(Err(_)) | Err(_) => self
                .home
                .log("Could not learn in time what a conversation may do"),
        }
    }

    /// What a conversation may do without asking, as far as somebody has said so.
    pub(super) async fn carried(
        self: &Arc<Self>,
        thread: &ThreadSummary,
        options: &[ConfigOption],
    ) -> Carried {
        let (core, thread, options) = (self.clone(), thread.clone(), options.to_vec());
        let known = tokio::task::spawn_blocking(move || {
            Carried::new(&thread.agent_id, core.known_access(&thread, options))
        });
        known.await.unwrap_or_default()
    }

    /// How an agent begins a new conversation with this model, from what is cached.
    pub(super) fn usual_options(&self, cwd: Option<String>, target: &Target) -> Vec<ConfigOption> {
        let model = (target.option_id.clone(), target.model.clone());
        let params = arco_proto::rpc::AgentOptionsParams {
            agent_id: target.agent_id.clone(),
            cwd,
            selected: Some(BTreeMap::from([model])),
            prepare: Some(false),
            thread_id: None,
        };
        let mut options = self.cached_catalogue(&params).options;
        if options.is_empty() {
            // The same agent offers the same access everywhere.
            let mut others = self.cached_agent_options(&target.agent_id).into_iter();
            options = others
                .find(|options| !options.is_empty())
                .unwrap_or_default();
        }
        arco_agent_api::normalize_option_danger(&mut options);
        options
    }

    async fn inspect_destination(
        self: &Arc<Self>,
        intent: &Intent,
        state: &mut RouteState,
        permissions: &mut Vec<String>,
        native: bool,
    ) -> Result<(Option<u64>, (Option<u64>, Option<u64>))> {
        let source = &state.source;
        if native {
            return Ok((
                occupancy(source),
                target_capacity(source, &intent.target.model),
            ));
        }
        let agent = &intent.target.agent_id;
        let carried = &state.route.carried;
        let usual = &state.usual;
        let Some(destination) = &state.route.destination else {
            permissions.extend(carried.labels(agent, usual, usual));
            return Ok((None, (None, None)));
        };
        let dest = self.handoff_sample(destination, 0, false).await?;
        if dest.thread.cwd != source.thread.cwd || dest.thread.agent_id != *agent {
            return Err(busy());
        }
        // Its own session has the last word once it runs, see `resume_target`.
        let known = dest.options.iter().any(arco_agent_api::is_access_option);
        let now = if known { &dest.options } else { usual };
        permissions.extend(carried.labels(agent, now, usual));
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
        if cross {
            let cwd = state.source.thread.cwd.clone();
            state.usual = self.usual_options(cwd, &intent.target);
            let source = &state.source;
            let carried = self.carried(&source.thread, &source.options).await;
            state.route.carried = carried.for_client(intent);
        }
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
            access_checked: true,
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
        return String::new();
    }
    let mut text = arco_proto::conversation::HANDOFF_HEADER.to_owned();
    text.extend(sections.iter().map(render_section));
    text.push('\n');
    text
}
