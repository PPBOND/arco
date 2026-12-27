use super::*;

impl Core {
    fn source_ancestor(&self, id: &str, source: &ThreadOpenResult) -> Option<String> {
        self.home
            .read_state(|s| s.threads.get(id).and_then(|t| t.fork_origin.clone()))
            .or_else(|| source.thread.parent.as_ref().map(|p| p.thread_id.clone()))
    }
    pub(super) async fn read_route(
        self: &Arc<Self>,
        intent: &Intent,
        native: bool,
        source: ThreadOpenResult,
    ) -> Result<RouteState> {
        let id = intent.thread_id.clone();
        let agent = intent.target.agent_id.clone();
        let model = intent.target.model.clone();
        let model_override = intent.model_budget;
        let ancestor = self.source_ancestor(&id, &source);
        let sample = source;
        let state = self
            .ledger(move |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                if !matches!(
                    sample.thread.status,
                    ThreadStatus::Running | ThreadStatus::AwaitingInput
                ) {
                    observe(&tx, &sample).map_err(internal)?;
                }
                let mut r = route(&tx, &id, &agent).map_err(internal)?;
                check_reservation_clear(&tx, &id)?;
                check_pending_delivery(&tx, &r.root)?;
                require_route_choice(&tx, &r.root)?;
                if !native {
                    read_previous(&tx, &mut r, &id, &agent)?;
                }
                let prefixes = if sample.thread.agent_id != agent {
                    source_prefixes(&tx, &id, ancestor)?
                } else {
                    Vec::new()
                };
                let (model_room, model_warn_room) =
                    model_capacity(&tx, &agent, &model, model_override)?;
                tx.commit().map_err(internal)?;
                Ok(RouteState {
                    route: r,
                    source: sample,
                    prefixes,
                    model_room,
                    model_warn_room,
                    usual: Vec::new(),
                })
            })
            .await?;
        if state.source.thread.agent_id == intent.target.agent_id {
            return Ok(state);
        }
        state.strip_prefixes().await
    }
}
impl RouteState {
    async fn strip_prefixes(self) -> Result<Self> {
        let mut state = self;
        {
            let mut source = state.source;
            let prefixes = state.prefixes;
            (state.source, state.prefixes) = tokio::task::spawn_blocking(move || {
                strip_prior_handoffs(&prefixes, &mut source)?;
                Ok::<_, AgentError>((source, prefixes))
            })
            .await
            .map_err(internal)??;
        }
        Ok(state)
    }
}
fn source_prefixes(
    tx: &Transaction<'_>,
    id: &str,
    ancestor: Option<String>,
) -> Result<Vec<PrefixProof>> {
    let mut hashes = prior_prefixes(tx, id)?;
    if let Some(parent) = ancestor {
        hashes.extend(prior_prefixes(tx, &parent)?);
        hashes.sort_by_key(|p| p.ordinal);
    }
    Ok(hashes)
}
fn read_previous(tx: &Transaction<'_>, r: &mut Route, id: &str, agent: &str) -> Result<()> {
    let mut prior = tx
        .prepare(
            "SELECT thread FROM member
                    WHERE root=? AND thread!=? AND agent!=? ORDER BY rowid DESC LIMIT 4",
        )
        .map_err(internal)?;
    r.earlier = prior
        .query_map(params![r.root, id, agent], |row| row.get(0))
        .map_err(internal)?
        .collect::<rusqlite::Result<_>>()
        .map_err(internal)?;
    drop(prior);
    if let Some(dest) = &r.destination {
        let mut q = tx
            .prepare(
                "SELECT anchor FROM delivered WHERE destination=?1
                                ORDER BY rowid DESC LIMIT 512",
            )
            .map_err(internal)?;
        r.delivered = q
            .query_map(params![dest], |row| row.get::<_, String>(0))
            .map_err(internal)?
            .collect::<rusqlite::Result<_>>()
            .map_err(internal)?;
    }
    Ok(())
}
fn model_capacity(
    tx: &Transaction<'_>,
    agent: &str,
    model: &str,
    model_override: Option<u64>,
) -> Result<(Option<u64>, Option<u64>)> {
    let (model_limit, used, model_warn) = tx
        .query_row(
            "SELECT b.limit_tokens,max(0,b.exposure-coalesce(p.baseline,0)),p.warn
                    FROM model_budget b LEFT JOIN model_policy p USING(agent,model)
                    WHERE b.agent=? AND b.model=?",
            params![agent, model],
            |row| {
                Ok((
                    row.get::<_, Option<u64>>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, Option<u64>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(internal)?
        .unwrap_or_default();
    let model_room = model_override
        .or(model_limit)
        .filter(|n| *n > 0)
        .map(|n| n.saturating_sub(used));
    Ok((
        model_room,
        model_warn
            .filter(|w| *w > 0)
            .map(|w| w.saturating_sub(used)),
    ))
}
