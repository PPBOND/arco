use super::{
    AgentError, Arc, BTreeMap, ConfigCategory, ContentBlock, Core, ErrorCode, Result,
    ThreadOpenResult, ThreadSetOptionParams, ThreadStatus, TransactionBehavior, bad_request,
    blocks, body_bytes, busy, check_model, check_pending_delivery, digest, inactive_member,
    internal, observe, occupancy, params, require_route_choice, reserve_requests, route,
    stage_body, target_from_db,
};

struct Admission {
    snapshot: ThreadOpenResult,
    first: u64,
    estimate: u64,
    unknown_context: bool,
    key: Option<String>,
    owner: Option<String>,
    side: bool,
    isolated: bool,
    body: Vec<u8>,
    fingerprint: String,
}

impl Core {
    pub(crate) async fn record_provider_usage(
        self: &Arc<Self>,
        id: String,
        turn: String,
        prompt: String,
        models: BTreeMap<String, arco_proto::TokenUsage>,
    ) -> Result<()> {
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            tx.execute(
                "INSERT OR IGNORE INTO turn_alias VALUES(?,?,?)",
                params![id, turn, prompt],
            )
            .map_err(internal)?;
            for (name, u) in models {
                tx.execute(
                    "INSERT OR IGNORE INTO provider_delta VALUES(?,?,?,?,?,?,?)",
                    params![
                        id,
                        turn,
                        name,
                        u.input,
                        u.cached_input,
                        u.output,
                        u.reasoning
                    ],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)
        })
        .await
    }
    pub(crate) async fn admit_model_change(
        self: &Arc<Self>,
        s: ThreadOpenResult,
        change: &ThreadSetOptionParams,
    ) -> Result<()> {
        if !s
            .options
            .iter()
            .any(|o| o.id == change.option_id && o.category == ConfigCategory::Model)
        {
            return Ok(());
        }
        self.ledger_ready().await;
        if !self.managed_thread(&s.thread.id) {
            return Ok(());
        }
        let model = change.value.clone();
        self.ledger(move |db| {
            if !matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            ) {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                observe(&tx, &s).map_err(internal)?;
                tx.commit().map_err(internal)?;
            }
            let r = route(db, &s.thread.id, &s.thread.agent_id).map_err(internal)?;
            require_route_choice(db, &r.root)?;
            if r.active != s.thread.id {
                return Err(inactive_member());
            }
            check_pending_delivery(db, &r.root)?;
            if db.query_row("SELECT EXISTS(SELECT 1 FROM operation WHERE root=? AND phase IN ('queued','held'))",[&r.root],|r|r.get::<_,bool>(0)).map_err(internal)?{
                return Err(busy());
            }
            let running = matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            );
            if running
                && db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM model_budget
                      WHERE agent=? AND model=? AND limit_tokens>0)",
                        params![s.thread.agent_id, model],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(internal)?
            {
                return Err(busy());
            }
            check_model(db, &s.thread.agent_id, &model, None, 1)
        })
        .await
    }
    pub(crate) async fn admit_native(
        self: &Arc<Self>,
        snapshot: (ThreadOpenResult, u64),
        content: &[ContentBlock],
        attempt: Option<&(String, String)>,
        side: bool,
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        self.admit_native_inner(snapshot, content, attempt, side, false)
            .await
    }

    pub(crate) async fn admit_side_chat(
        self: &Arc<Self>,
        snapshot: (ThreadOpenResult, u64),
        content: &[ContentBlock],
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        self.admit_native_inner(snapshot, content, None, true, true)
            .await
    }

    async fn admit_native_inner(
        self: &Arc<Self>,
        (s, first): (ThreadOpenResult, u64),
        content: &[ContentBlock],
        attempt: Option<&(String, String)>,
        side: bool,
        isolated: bool,
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        if !self.managed_thread(&s.thread.id) {
            return Ok(None);
        }
        let s = self.with_current_options(s).await?;
        let context = occupancy(&s);
        let estimate = reserve_requests(
            context.unwrap_or_default(),
            blocks(content),
            if side { 1 } else { 3 },
        )?;
        let key = attempt.map(|a| digest((&s.thread.id, a))).transpose()?;
        let (body, fingerprint) = Self::encode_content(content).await?;
        let account = self.target_account(&s.thread.agent_id).flatten();
        let owner = attempt.map(|a| a.0.clone());
        let request = Admission {
            snapshot: s,
            first,
            estimate,
            unknown_context: context.is_none(),
            key,
            owner,
            side,
            isolated,
            body,
            fingerprint,
        };
        self.ledger(move |db| request.admit(db, account)).await
    }

    async fn encode_content(content: &[ContentBlock]) -> Result<(Vec<u8>, String)> {
        if content.iter().any(|v| {
            matches!(v, ContentBlock::Image { .. })
                || matches!(v,ContentBlock::Text{text} if text.len()>32768)
        }) {
            let parts = content.to_vec();
            tokio::task::spawn_blocking(move || {
                let body = body_bytes(&parts)?;
                let hash = crate::sha256_hex(&body);
                Ok::<_, AgentError>((body, hash))
            })
            .await
            .map_err(internal)?
        } else {
            let body = body_bytes(content)?;
            let hash = crate::sha256_hex(&body);
            Ok((body, hash))
        }
    }
}

impl Admission {
    fn admit(
        self,
        db: &mut rusqlite::Connection,
        account: Option<String>,
    ) -> Result<Option<(i64, arco_agent_api::WriteTarget)>> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let route = self.check_route(&tx)?;
        let snapshot = &self.snapshot;
        let id = &snapshot.thread.id;
        let agent = &snapshot.thread.agent_id;
        let model = snapshot
            .options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
            .map(|o| o.current_value.as_str())
            .or(snapshot.thread.model.as_deref())
            .unwrap_or("unknown");
        let expectation = target_from_db(&tx, id, agent, model, account)?;
        check_model(&tx, agent, model, None, self.estimate + 1024)?;
        let seq = self.insert_operation(&tx, &route, model)?;
        if !self.side {
            self.retain_body(&tx, &route, seq)?;
        }
        tx.commit().map_err(internal)?;
        Ok(Some((seq, expectation)))
    }

    fn check_route(&self, tx: &rusqlite::Transaction<'_>) -> Result<super::Route> {
        let s = &self.snapshot;
        let id = &s.thread.id;
        let agent = &s.thread.agent_id;
        if !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM member WHERE thread=?)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(internal)?
        {
            return Err(busy());
        }
        if self.key.is_none() && !self.side {
            return Err(bad_request("Managed sends require clientMessageId"));
        }
        if !self.isolated
            && !matches!(
                s.thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            )
        {
            observe(tx, s).map_err(internal)?;
        }
        let r = route(tx, id, agent).map_err(internal)?;
        require_route_choice(tx, &r.root)?;
        if &r.active != id {
            return Err(inactive_member());
        }
        check_pending_delivery(tx, &r.root)?;
        if r.limit
            .is_some_and(|n| n > 0 && r.spent.saturating_add(self.estimate + 1024) > n)
        {
            return Err(AgentError::new(
                ErrorCode::Busy,
                "Token budget paused this send",
            ));
        }
        Ok(r)
    }

    fn insert_operation(
        &self,
        tx: &rusqlite::Transaction<'_>,
        r: &super::Route,
        model: &str,
    ) -> Result<i64> {
        let id = &self.snapshot.thread.id;
        let agent = &self.snapshot.thread.agent_id;
        tx.execute(
            "INSERT INTO operation(receipt, root, source, target, agent, model,
                    fingerprint, phase, created, estimate, reserved) VALUES(coalesce(?,
                    hex(randomblob(16))), ?, ?, ?, ?, ?, ?, ?, ?, ?, 1024)",
            params![
                self.key,
                r.root,
                id,
                id,
                agent,
                model,
                self.fingerprint,
                if self.side { "possible" } else { "dispatching" },
                crate::now(),
                self.estimate,
            ],
        )
        .map_err(|_| {
            AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Check native history before retrying",
            )
        })?;
        if !self.isolated {
            tx.execute(
                "UPDATE route SET revision=revision+1 WHERE root=?",
                [&r.root],
            )
            .map_err(internal)?;
        }
        let seq = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO billing VALUES(?,?,?)",
            params![
                if self.side {
                    "sideEstimate"
                } else {
                    "estimate"
                },
                seq,
                self.unknown_context
            ],
        )
        .map_err(internal)?;
        Ok(seq)
    }

    fn retain_body(self, tx: &rusqlite::Transaction<'_>, r: &super::Route, seq: i64) -> Result<()> {
        let id = &self.snapshot.thread.id;
        let Self {
            body,
            owner,
            first,
            fingerprint,
            ..
        } = self;
        tx.execute(
            "INSERT INTO awaiting VALUES(?,?,?)",
            params![seq, id, first],
        )
        .map_err(internal)?;
        let body = stage_body(tx, format!("o:{seq}"), &r.root, body)?;
        tx.execute(
            "INSERT INTO custody VALUES(?,?,?,'pending')",
            params![seq, owner, body],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO evidence(seq,original_revision,body_hash,target,first)
                      VALUES(?,?,?,?,?)",
            params![seq, r.revision + 1, fingerprint, id, first],
        )
        .map_err(internal)?;
        Ok(())
    }
}
