use super::{
    Arc, Core, ModelPolicy, Op, Phase, Policy, Receipt, Result, ThreadSummary, TransactionBehavior,
    Usage, bad_request, bind_source, busy, ensure_idle, internal, latch_warnings, observe, params,
    read_usage, route,
};

impl Core {
    pub(crate) async fn conversation_usage(self: &Arc<Self>, thread: String) -> Result<Usage> {
        self.check_thread_visible(&thread)?;
        let owner = self.sessions.get(&thread);
        let reservation_active = owner
            .as_ref()
            .is_some_and(|t| t.reservation.load(std::sync::atomic::Ordering::Acquire) != 0);
        let stopped = owner.as_ref().is_some_and(|t| {
            t.queue_blocked() || t.reservation.load(std::sync::atomic::Ordering::Acquire) == 2
        });
        self.ledger_ready().await;
        let core = self.clone();
        let (managed_roots, visible_roots) = tokio::task::spawn_blocking(move || {
            let members = core.ledger_store.members.read().unwrap().clone();
            core.store.root_coverage(&core.overlay_json()?, &members)
        })
        .await
        .map_err(internal)??;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .map_err(internal)?;
            let r = route(&tx, &thread, "").map_err(internal)?;
            let mut usage = read_usage(&tx, r, &thread, stopped).map_err(internal)?;
            usage.managed = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM member WHERE thread=?)",
                    [&thread],
                    |row| row.get(0),
                )
                .map_err(internal)?;
            usage.reservation_active = reservation_active;
            usage.managed_roots = managed_roots;
            usage.visible_roots = visible_roots;
            tx.commit().map_err(internal)?;
            if usage.warn_now {
                latch_warnings(db, &usage.conversation_id).map_err(internal)?;
            }
            Ok(usage)
        })
        .await
    }

    pub(crate) async fn close_estimate(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        expected: u64,
    ) -> Result<()> {
        self.check_thread_visible(&thread)?;
        self.ledger(move|db|{
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(internal)?;
            let n=tx.execute("UPDATE operation SET estimate=0 WHERE seq=?1 AND root=(SELECT root FROM member WHERE thread=?2)
              AND phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate=?3 AND estimate>0
              AND NOT EXISTS(SELECT 1 FROM attribution WHERE seq=?1 AND cost IS NOT NULL)
              AND NOT EXISTS(SELECT 1 FROM awaiting WHERE seq=?1)",params![seq,thread,expected]).map_err(internal)?;
            if n!=1{return Err(busy());}
            tx.execute("UPDATE billing SET kind='estimateClosed' WHERE seq=?",[seq]).map_err(internal)?;
            tx.commit().map_err(internal)
        }).await
    }

    pub(crate) async fn set_model_policy(self: &Arc<Self>, p: ModelPolicy) -> Result<()> {
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let changed = tx
                .execute(
                    "UPDATE model_budget SET limit_tokens=? WHERE agent=? AND model=?",
                    params![p.limit, p.agent, p.model],
                )
                .map_err(internal)?;
            if changed != 1 {
                return Err(bad_request("Unknown model budget"));
            }
            tx.execute(
                "INSERT INTO model_policy(agent,model,warn) VALUES(?,?,?)
                ON CONFLICT(agent,model) DO UPDATE SET warn=excluded.warn,warned=0",
                params![p.agent, p.model, p.warning],
            )
            .map_err(internal)?;
            if p.reset {
                tx.execute(
                    "UPDATE model_policy SET cut=(SELECT coalesce(max(seq),0) FROM operation),
                    baseline=max(0,(SELECT exposure FROM model_budget WHERE agent=?1 AND model=?2)
                    -(SELECT coalesce(sum(estimate+reserved),0) FROM operation
                    WHERE agent=?1 AND model=?2 AND reserved>0)) WHERE agent=?1 AND model=?2",
                    params![p.agent, p.model],
                )
                .map_err(internal)?;
            }
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn set_policy(self: &Arc<Self>, p: Policy) -> Result<()> {
        if p.limit.unwrap_or(0) == 0
            && p.warning.unwrap_or(0) == 0
            && !self.membership_ready(&p.thread_id).await
        {
            return Ok(());
        }
        let (snapshot, owner) = self.open_with_output(&p.thread_id, Some(16), true).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        if !owner.queue_blocked() {
            ensure_idle(&snapshot)?;
        }
        let id = p.thread_id.clone();
        let account = self.target_account(&snapshot.thread.agent_id).flatten();
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let r = route(&tx, &id, &snapshot.thread.agent_id).map_err(internal)?;
            if r.active != id {
                return Err(busy());
            }
            tx.execute(
                "INSERT OR IGNORE INTO route(root,active) VALUES(?1,?1)",
                [&r.root],
            )
            .map_err(internal)?;
            tx.execute(
                "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
                params![id, r.root, snapshot.thread.agent_id],
            )
            .map_err(internal)?;
            if snapshot.thread.live {
                bind_source(&tx, &snapshot, account)?;
            }
            observe(&tx, &snapshot).map_err(internal)?;
            tx.execute(
                "UPDATE route SET limit_tokens=?, warn=?, revision=revision+1
                    WHERE root=?",
                params![p.limit, p.warning, r.root],
            )
            .map_err(internal)?;
            tx.execute("INSERT OR IGNORE INTO period(root) VALUES(?)", [&r.root])
                .map_err(internal)?;
            tx.execute("UPDATE period SET warned=0 WHERE root=?", [&r.root])
                .map_err(internal)?;
            if p.reset {
                Self::save_policy(&tx, &r)?;
            }
            tx.commit().map_err(internal)
        })
        .await?;
        self.remember_member(p.thread_id).await
    }

    fn save_policy(tx: &rusqlite::Transaction<'_>, r: &crate::conversation::Route) -> Result<()> {
        tx.execute(
            "INSERT OR REPLACE INTO cutoff(root,seq)
                    SELECT ?1,coalesce(max(seq),0) FROM operation WHERE root=?1",
            [&r.root],
        )
        .map_err(internal)?;
        tx.execute(
            "UPDATE period SET baseline=(SELECT coalesce(sum(estimate), 0)
                      FROM operation WHERE root=?1 AND reserved=0
                      AND phase NOT IN ('queued', 'held', 'dispatching', 'unknown'))
                      WHERE root=?1",
            [&r.root],
        )
        .map_err(internal)?;
        Ok(())
    }

    pub(crate) async fn receipt(
        self: &Arc<Self>,
        operation_id: String,
        thread: ThreadSummary,
    ) -> Receipt {
        let key = operation_id.clone();
        let info = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT root, revision, phase,(SELECT group_concat(reason,',') FROM hold_reason h WHERE h.seq=o.seq) FROM operation o
                      JOIN route USING(root) WHERE receipt=?",
                    [key],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u64>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_,Option<String>>(3)?.unwrap_or_default(),
                        ))
                    },
                )
                .map_err(internal)
            })
            .await;
        let (conversation_id, revision, phase, reasons) =
            info.unwrap_or_else(|_| (thread.id.clone(), 0, "unknown".into(), String::new()));
        let phase =
            serde_json::from_value(serde_json::Value::String(phase)).unwrap_or(Phase::Unknown);
        Receipt {
            thread,
            op: Op {
                operation_id,
                conversation_id,
                revision,
                phase,
                reasons: reasons
                    .split(',')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
            },
        }
    }
}
