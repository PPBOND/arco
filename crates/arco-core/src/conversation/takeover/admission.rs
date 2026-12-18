use super::*;

struct CheckedTransfer {
    intent: Intent,
    source: ThreadOpenResult,
    route: Route,
    anchors: Vec<String>,
    context: Option<u64>,
    hash: Option<String>,
    handoff_bytes: usize,
    receipt: ReceiptContext,
    end: u64,
    expected: WriteTarget,
    reviewed: Vec<String>,
}
struct Operation {
    receipt: String,
    source_id: String,
    target: arco_proto::conversation::Target,
    source: ThreadOpenResult,
    route: Route,
    original_account: Option<String>,
    limit: Option<u64>,
    model_budget: Option<u64>,
    cost: u64,
    fingerprint: String,
    hash: Option<String>,
    handoff_bytes: usize,
    serialized_guard: String,
    unknown_context: bool,
    draft: Vec<u8>,
    body_hash: String,
    next: u64,
    end: u64,
    anchors: Vec<String>,
}

impl Core {
    pub(super) async fn admit_transfer(
        self: &Arc<Self>,
        transfer: ReviewedTransfer,
        destination: Option<&Arc<Thread>>,
        stop: &watch::Receiver<u64>,
        fingerprint: String,
    ) -> Result<(DispatchPlan, ReceiptContext)> {
        let checked = self.check_transfer(transfer, destination, stop).await?;
        self.prepare_operation(checked, fingerprint).await
    }

    async fn check_transfer(
        self: &Arc<Self>,
        transfer: ReviewedTransfer,
        destination: Option<&Arc<Thread>>,
        stop: &watch::Receiver<u64>,
    ) -> Result<CheckedTransfer> {
        let current = self
            .open_with_output(&transfer.intent.thread_id, Some(1), true)
            .await?
            .0;
        let cross = transfer.cross;
        let (end, next) = transfer_boundaries(&current, destination, cross);
        let image_input = self.validate_transfer(&transfer, &current, stop).await?;
        let ReviewedTransfer {
            mut intent,
            source,
            route,
            text,
            anchors,
            ..
        } = transfer;
        let (handoff_bytes, hash) = self.attach_handoff(&mut intent, text, &source, image_input)?;
        let context = if let Some(dest) = destination {
            occupancy(&dest.snapshot(Some(1)))
        } else if cross {
            Some(0)
        } else {
            occupancy(&current)
        };
        let reviewed = if cross {
            route.reviewed_access.clone()
        } else {
            access(&source.options)
        };
        let expected = WriteTarget {
            agent: intent.target.agent_id.clone(),
            account: intent.target.account.clone(),
            model: intent.target.model.clone(),
            access: Some(reviewed.clone()),
        };
        let receipt = ReceiptContext::new(&route, &intent, next, current.thread.model);
        Ok(CheckedTransfer {
            intent,
            source,
            route,
            anchors,
            context,
            hash,
            handoff_bytes,
            receipt,
            end,
            expected,
            reviewed,
        })
    }

    async fn prepare_operation(
        self: &Arc<Self>,
        checked: CheckedTransfer,
        fingerprint: String,
    ) -> Result<(DispatchPlan, ReceiptContext)> {
        let CheckedTransfer {
            mut intent,
            source,
            route,
            anchors,
            context,
            hash,
            handoff_bytes,
            receipt,
            end,
            expected,
            reviewed,
        } = checked;
        let serialized_guard = serde_json::to_string(&expected).map_err(internal)?;
        let launch_cwd = source.thread.cwd.clone();
        let cost = reserve(context.unwrap_or_default(), blocks(&intent.content))?;
        let destination = route.destination.clone();
        let inherited = route.inherited.clone();
        let original_account = self.target_account(&source.thread.agent_id).flatten();
        let (draft, body_hash) = encode_submission(&mut intent).await?;
        let operation = Operation {
            receipt: receipt.receipt.clone(),
            source_id: intent.thread_id.clone(),
            target: intent.target.clone(),
            source,
            route,
            original_account,
            limit: receipt.limit,
            model_budget: intent.model_budget,
            cost,
            fingerprint,
            hash,
            handoff_bytes,
            serialized_guard,
            unknown_context: context.is_none() || destination.is_none(),
            draft,
            body_hash,
            next: receipt.next,
            end,
            anchors,
        };
        let (writer_wait, admission) = self.commit_operation(operation).await?;
        Ok((
            DispatchPlan {
                intent,
                destination,
                expected,
                reviewed,
                inherited,
                launch_cwd,
                writer_wait,
                admission,
            },
            receipt,
        ))
    }

    fn attach_handoff(
        &self,
        intent: &mut Intent,
        text: String,
        source: &ThreadOpenResult,
        image_input: bool,
    ) -> Result<(usize, Option<String>)> {
        let handoff_bytes = text.len();
        let hash = if text.is_empty() {
            None
        } else {
            let hash = digest(&text)?;
            intent.content.insert(0, ContentBlock::Text { text });
            Some(hash)
        };
        let cwd = std::path::Path::new(
            source
                .thread
                .cwd
                .as_deref()
                .ok_or_else(|| bad_request("Missing workspace"))?,
        );
        self.registry()
            .get(&intent.target.agent_id)?
            .validate_takeover(&intent.content, cwd, image_input)?;
        Ok((handoff_bytes, hash))
    }

    async fn commit_operation(self: &Arc<Self>, operation: Operation) -> Result<(u128, u128)> {
        let start = (*TIMING).then(std::time::Instant::now);
        self.ledger(move |db| {
            let admitted = start.map(|_| std::time::Instant::now());
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            operation.check(&tx)?;
            let seq = operation.insert(&tx)?;
            operation.retain(&tx, seq)?;
            tx.commit().map_err(internal)?;
            Ok(match (start, admitted) {
                (Some(s), Some(a)) => (a.duration_since(s).as_micros(), a.elapsed().as_micros()),
                _ => (0, 0),
            })
        })
        .await
    }
}

impl ReceiptContext {
    fn new(route: &Route, intent: &Intent, next: u64, previous_model: Option<String>) -> Self {
        Self {
            receipt: intent.client_message_id.clone(),
            root: route.root.clone(),
            agent: intent.target.agent_id.clone(),
            next,
            gap: route.gap.clone(),
            limit: intent.budget.or(route.limit),
            warning: intent.warning.or(route.warn),
            previous_model,
            fresh: route.destination.is_none(),
        }
    }
}

fn transfer_boundaries(
    current: &ThreadOpenResult,
    destination: Option<&Arc<Thread>>,
    cross: bool,
) -> (u64, u64) {
    let end = current
        .items
        .last()
        .map_or(0, |i| i.ordinal.saturating_add(1));
    let next = if let Some(dest) = destination {
        dest.snapshot(Some(1))
            .items
            .last()
            .map_or(0, |i| i.ordinal.saturating_add(1))
    } else if cross {
        0
    } else {
        end
    };
    (end, next)
}

async fn encode_submission(intent: &mut Intent) -> Result<(Vec<u8>, String)> {
    let serialized = std::mem::take(&mut intent.content);
    let (content, draft, body_hash) = tokio::task::spawn_blocking(move || {
        let draft = body_bytes(&serialized)?;
        let hash = crate::sha256_hex(&draft);
        Ok::<_, AgentError>((serialized, draft, hash))
    })
    .await
    .map_err(internal)??;
    intent.content = content;
    Ok((draft, body_hash))
}

impl Operation {
    fn check(&self, tx: &Transaction<'_>) -> Result<()> {
        let root = &self.route.root;
        let id = &self.source_id;
        let origin = &self.source.thread.agent_id;
        let target = &self.target;
        let cost = self.cost;
        tx.execute(
            "INSERT OR IGNORE INTO route(root,active) VALUES(?1,?1)",
            [&root],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
            params![id, root, origin],
        )
        .map_err(internal)?;
        bind_source(tx, &self.source, self.original_account.clone())?;
        if let Some(projection) = &self.route.projection {
            save_history(tx, id, projection)?;
        }
        let latest = route(tx, id, &target.agent_id).map_err(internal)?;
        require_route_choice(tx, &latest.root)?;
        check_pending_delivery(tx, &latest.root)?;
        if latest.active != *id || latest.root != *root || latest.revision != self.route.revision {
            return Err(busy());
        }
        if self
            .limit
            .is_some_and(|n| n > 0 && latest.spent.saturating_add(cost + 1024) > n)
        {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Token budget paused this send",
            ));
        }
        check_model(
            tx,
            &target.agent_id,
            &target.model,
            self.model_budget,
            cost + 1024,
        )?;
        Ok(())
    }

    fn insert(&self, tx: &Transaction<'_>) -> Result<i64> {
        let Self {
            receipt,
            source_id: id,
            target,
            cost,
            fingerprint,
            hash,
            handoff_bytes,
            serialized_guard,
            unknown_context,
            ..
        } = self;
        let root = &self.route.root;
        tx.execute(
            "INSERT INTO operation(receipt, root, source, agent, model, fingerprint,
                      phase, created, estimate, reserved, handoff_hash, handoff_bytes) VALUES(?,
                      ?, ?, ?, ?, ?, 'dispatching', ?, ?, 1024, ?, ?)",
            params![
                receipt,
                root,
                id,
                target.agent_id,
                target.model,
                fingerprint,
                crate::now(),
                cost,
                hash,
                handoff_bytes
            ],
        )
        .map_err(|_| busy())?;
        let seq = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO dispatch_guard VALUES(?,?)",
            params![seq, serialized_guard],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO billing VALUES(?,?,?)",
            params!["takeoverEstimate", seq, unknown_context],
        )
        .map_err(internal)?;
        Ok(seq)
    }

    fn retain(self, tx: &Transaction<'_>, seq: i64) -> Result<()> {
        let Self {
            route,
            draft,
            body_hash,
            next,
            end,
            anchors,
            ..
        } = self;
        let intended = route.destination;
        let root = route.root;
        let draft = stage_body(tx, format!("o:{seq}"), &root, draft)?;
        tx.execute(
            "INSERT INTO custody VALUES(?,'local',?,'pending')",
            params![seq, draft],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO evidence(seq, original_revision, body_hash, target, first,
                      source_end) VALUES(?,?,?,?,?,?)",
            params![seq, route.revision, body_hash, intended, next, end],
        )
        .map_err(internal)?;
        if let Some(id) = intended {
            tx.execute(
                "UPDATE operation SET target=? WHERE seq=?",
                params![id, seq],
            )
            .map_err(internal)?;
            tx.execute("INSERT INTO awaiting VALUES(?,?,?)", params![seq, id, next])
                .map_err(internal)?;
        }
        for anchor in anchors {
            tx.execute(
                "INSERT OR IGNORE INTO pending_anchor VALUES(?,?)",
                params![seq, anchor],
            )
            .map_err(internal)?;
        }
        Ok(())
    }
}
