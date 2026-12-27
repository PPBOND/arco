use super::{
    Arc, ConfigCategory, ContentBlock, Core, ErrorCode, OptionalExtension, Result,
    SettlementRepair, ThreadOpenResult, ThreadStatus, TransactionBehavior, apply_reply, blocks,
    busy, check_pending_delivery, guard_model_id, internal, latch_dispatch_warning, observe,
    occupancy, params, read_body, require_route_choice, reserve, retry_record, route,
    target_from_db,
};
use arco_agent_api::SubmissionReply;
use rusqlite::{Connection, Transaction};
use tokio::sync::mpsc::UnboundedReceiver;

impl Core {
    pub(crate) fn track_submission(
        self: &Arc<Self>,
        replies: UnboundedReceiver<SubmissionReply>,
        seq: Option<i64>,
        key: Option<String>,
    ) {
        self.track_reply(replies, seq, key, false);
    }

    pub(crate) fn track_steer(
        self: &Arc<Self>,
        seq: i64,
        replies: UnboundedReceiver<SubmissionReply>,
    ) {
        self.track_reply(replies, Some(seq), None, true);
    }

    fn track_reply(
        self: &Arc<Self>,
        mut replies: UnboundedReceiver<SubmissionReply>,
        seq: Option<i64>,
        key: Option<String>,
        steer: bool,
    ) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let reply = replies.recv().await;
            if steer && matches!(reply, None | Some(SubmissionReply::Unknown)) {
                return;
            }
            let Some(core) = weak.upgrade() else { return };
            let notice = core
                .ledger(move |db| {
                    let tx = db
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(internal)?;
                    let seq = match seq {
                        Some(n) => n,
                        None => tx
                            .query_row("SELECT seq FROM operation WHERE receipt=?", [key], |r| {
                                r.get::<_, i64>(0)
                            })
                            .map_err(internal)?,
                    };
                    if steer && reply == Some(SubmissionReply::Received) {
                        // This receipt cannot switch routes or supersede the user's recovery.
                        let changed = tx
                            .execute(
                                "UPDATE operation SET phase='settled',estimate=0,reserved=0
                                 WHERE seq=? AND phase='unknown'",
                                [seq],
                            )
                            .map_err(internal)?;
                        if changed == 1 {
                            tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                                .map_err(internal)?;
                            tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                                .map_err(internal)?;
                            tx.execute("DELETE FROM evidence WHERE seq=?", [seq])
                                .map_err(internal)?;
                        }
                    } else {
                        apply_reply(&tx, seq, reply).map_err(internal)?;
                    }
                    let notify = if reply == Some(SubmissionReply::Rejected) {
                        tx.query_row(
                            "SELECT target FROM operation WHERE seq=? AND phase='rejected'",
                            [seq],
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()
                        .map_err(internal)?
                        .flatten()
                    } else {
                        None
                    };
                    tx.commit().map_err(internal)?;
                    Ok(notify)
                })
                .await;
            match notice {
                Ok(Some(id)) => {
                    if let Some(thread) = core.sessions.get(&id) {
                        thread.notify_rejection();
                    }
                }
                Ok(None) => {}
                Err(_) => core
                    .home
                    .log("Could not record the correlated provider reply"),
            }
        });
    }

    pub(crate) async fn settle_side(
        self: &Arc<Self>,
        seq: i64,
        failure: Option<ErrorCode>,
    ) -> Result<()> {
        let phase = match failure {
            None => "confirmed",
            Some(ErrorCode::DeliveryUnknown) => "possible",
            Some(_) => "rejected",
        };
        self.ledger(move |db| {
            retry_record(db, |db| {
                db.execute(
                    "UPDATE operation SET reserved=0, estimate=CASE
                    WHEN ?1='rejected' THEN 0 ELSE estimate END, phase=?1
                    WHERE seq=?2 AND phase='possible'",
                    params![phase, seq],
                )
                .map_err(internal)?;
                Ok(())
            })
        })
        .await
    }

    pub(crate) async fn hold_queue(
        self: &Arc<Self>,
        seqs: Vec<i64>,
        reason: &'static str,
    ) -> Result<()> {
        self.ledger(move |db| {
            retry_record(db, |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                for &seq in &seqs {
                    let changed = tx
                        .execute(
                            "UPDATE operation SET phase='held'
                      WHERE seq=? AND phase IN ( 'queued', 'held', 'dispatching')",
                            [seq],
                        )
                        .map_err(internal)?;
                    if changed != 1 {
                        return Err(busy());
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO hold_reason VALUES(?,?)",
                        params![seq, reason],
                    )
                    .map_err(internal)?;
                    if tx
                        .execute(
                            "UPDATE custody SET reason=? WHERE seq=?",
                            params![reason, seq],
                        )
                        .map_err(internal)?
                        != 1
                    {
                        return Err(busy());
                    }
                }
                tx.commit().map_err(internal)
            })
        })
        .await
    }

    pub(crate) async fn queued_transition(
        self: &Arc<Self>,
        seq: i64,
        snapshot: Option<(ThreadOpenResult, u64)>,
    ) -> Result<Option<arco_agent_api::WriteTarget>> {
        let account = snapshot
            .as_ref()
            .and_then(|(s, _)| self.target_account(&s.thread.agent_id).flatten());
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let expectation = if let Some((snapshot, first)) = snapshot {
                Self::reserve_queued_message(&tx, seq, &snapshot)?;
                let target = Self::queued_target(&tx, seq, &snapshot, account)?;
                Self::begin_dispatch(&tx, seq, first)?;
                Some(target)
            } else {
                Self::cancel_held_operation(&tx, seq)?;
                None
            };
            tx.commit().map_err(internal)?;
            Ok(expectation)
        })
        .await
    }

    fn reserve_queued_message(
        tx: &Transaction<'_>,
        seq: i64,
        snapshot: &ThreadOpenResult,
    ) -> Result<()> {
        if !matches!(
            snapshot.thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        ) {
            observe(tx, snapshot).map_err(internal)?;
        }
        let body: Vec<u8> = tx
            .query_row("SELECT body FROM custody WHERE seq=?", [seq], |row| {
                row.get(0)
            })
            .map_err(internal)?;
        let submitted: Vec<ContentBlock> =
            serde_json::from_slice(&read_body(tx, body)?).map_err(internal)?;
        let revised = reserve(occupancy(snapshot).unwrap_or_default(), blocks(&submitted))?;
        tx.execute(
            "UPDATE operation SET estimate=? WHERE seq=? AND phase IN ('queued','held')",
            params![revised, seq],
        )
        .map_err(internal)?;
        let route = route(tx, &snapshot.thread.id, &snapshot.thread.agent_id).map_err(internal)?;
        require_route_choice(tx, &route.root)?;
        check_pending_delivery(tx, &route.root)?;
        if route.active != snapshot.thread.id
            || route.limit.is_some_and(|n| n > 0 && route.spent > n)
        {
            return Err(busy());
        }
        Ok(())
    }

    fn queued_target(
        tx: &Transaction<'_>,
        seq: i64,
        snapshot: &ThreadOpenResult,
        account: Option<String>,
    ) -> Result<arco_agent_api::WriteTarget> {
        let (agent, model) = tx
            .query_row(
                "SELECT agent,model FROM operation WHERE seq=?",
                [seq],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .map_err(internal)?;
        let effective = snapshot
            .options
            .iter()
            .find(|o| o.category == ConfigCategory::Model)
            .map(|o| o.current_value.as_str())
            .or(snapshot.thread.model.as_deref())
            .unwrap_or("unknown");
        if effective != model || agent != snapshot.thread.agent_id {
            return Err(busy());
        }
        let target = target_from_db(tx, &snapshot.thread.id, &agent, &model, account)?;
        guard_model_id(tx, &agent, &model)?;
        let paused = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM operation o
                      JOIN model_budget b USING(agent, model)
                      LEFT JOIN model_policy p USING(agent,model)
                      WHERE o.seq=? AND b.limit_tokens>0
                      AND b.exposure-coalesce(p.baseline,0)>b.limit_tokens)",
                [seq],
                |r| r.get::<_, bool>(0),
            )
            .map_err(internal)?;
        if paused {
            return Err(busy());
        }
        Ok(target)
    }

    fn begin_dispatch(tx: &Transaction<'_>, seq: i64, first: u64) -> Result<()> {
        let updated = tx
            .execute(
                "UPDATE operation SET phase='dispatching'
                      WHERE seq=? AND phase IN ('queued', 'held')",
                [seq],
            )
            .map_err(|_| busy())?;
        if updated != 1 {
            return Err(busy());
        }
        tx.execute(
            "UPDATE awaiting SET first=? WHERE seq=?",
            params![first, seq],
        )
        .map_err(internal)?;
        tx.execute(
            "UPDATE evidence SET first=? WHERE seq=?",
            params![first, seq],
        )
        .map_err(internal)?;
        Ok(())
    }

    fn cancel_held_operation(tx: &Transaction<'_>, seq: i64) -> Result<()> {
        if tx
            .execute(
                "UPDATE operation SET phase='cancelled', estimate=0, reserved=0
                      WHERE seq=? AND phase IN ('queued', 'held')",
                [seq],
            )
            .map_err(internal)?
            != 1
        {
            return Err(busy());
        }
        tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
            .map_err(internal)?;
        tx.execute("DELETE FROM custody WHERE seq=?", [seq])
            .map_err(internal)?;
        Ok(())
    }

    /// A steer has its own receipt but shares the original turn's usage.
    /// Never let it compete with that turn for the next meter reading.
    pub(crate) async fn settle_steer(
        self: &Arc<Self>,
        seq: i64,
        turn: String,
        failure: Option<ErrorCode>,
        queued: bool,
    ) -> Result<()> {
        let phase = match failure {
            None => "settled",
            Some(ErrorCode::DeliveryUnknown) => "unknown",
            Some(_) if queued => "queued",
            Some(_) => "rejected",
        };
        let mut repair = SettlementRepair {
            core: self.clone(),
            seq,
            phase: if phase == "settled" { "unknown" } else { phase },
            armed: true,
        };
        self.ledger(move |db| {
            let result = retry_record(db, |db| {
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let changed = tx
                    .execute(
                        "UPDATE operation SET phase=?1,
                       estimate=CASE WHEN ?1='queued' THEN estimate ELSE 0 END,
                       reserved=CASE WHEN ?1='queued' THEN reserved ELSE 0 END
                     WHERE seq=?2 AND phase='dispatching'",
                        params![phase, seq],
                    )
                    .map_err(internal)?;
                if changed != 1 {
                    return Err(busy());
                }
                if phase != "queued" {
                    tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                        .map_err(internal)?;
                }
                if matches!(phase, "settled" | "unknown") {
                    tx.execute("INSERT INTO turn_binding VALUES(?,?)", params![seq, turn])
                        .map_err(internal)?;
                }
                if phase == "unknown" {
                    // The owning turn can end with only the local steer echo in its history.
                    tx.execute("UPDATE evidence SET first=NULL WHERE seq=?", [seq])
                        .map_err(internal)?;
                }
                if matches!(phase, "settled" | "rejected") {
                    tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                        .map_err(internal)?;
                    tx.execute("DELETE FROM evidence WHERE seq=?", [seq])
                        .map_err(internal)?;
                }
                tx.commit().map_err(internal)
            });
            repair.armed = result.is_err();
            drop(repair);
            result
        })
        .await
    }

    pub(crate) async fn settle_native(
        self: &Arc<Self>,
        seq: i64,
        result: &Result<bool>,
        queued: bool,
        turn: Option<String>,
        ordering: Option<(
            tokio::sync::MutexGuard<'_, ()>,
            std::sync::Weak<crate::sessions::Thread>,
        )>,
        immediate: Option<Option<arco_agent_api::SubmissionReply>>,
    ) -> Result<bool> {
        let phase = Self::delivery_phase(result, queued);
        // Only a positive provider receipt permits a fast acknowledgement.
        // Acquire the writer before unlocking the thread. Follow-up admissions,
        // metering and recovery therefore cannot run ahead of this settlement.
        let notify = ordering
            .as_ref()
            .filter(|_| {
                matches!(result, Ok(true))
                    && !queued
                    && immediate == Some(Some(arco_agent_api::SubmissionReply::Received))
            })
            .map(|(_, thread)| thread.clone());
        let fallback = if phase == "possible" {
            "unknown"
        } else {
            phase
        };
        let mut repair = SettlementRepair {
            core: self.clone(),
            seq,
            phase: fallback,
            armed: true,
        };
        let job = self
            .ledger_task(ordering, move |db| {
                let result = retry_record(db, |db| {
                    Self::record_dispatch(db, seq, phase, turn.as_deref(), immediate)
                });
                repair.armed = result.is_err();
                drop(repair);
                result
            })
            .await?;
        if let Some(thread) = notify {
            tokio::spawn(async move {
                if let Some(owner) = thread.upgrade() {
                    match job.await {
                        Ok(Ok(true)) => owner.notify_budget_warning(),
                        Ok(Ok(false)) => {}
                        _ => owner.notify_settle_failure(),
                    }
                }
            });
            return Ok(false);
        }
        job.await.map_err(internal)?
    }

    fn delivery_phase(result: &Result<bool>, queued: bool) -> &'static str {
        match result {
            Ok(_) if queued => "queued",
            Ok(_) => "possible",
            Err(error) if error.code == ErrorCode::DeliveryUnknown => "unknown",
            Err(_) => "rejected",
        }
    }

    fn record_dispatch(
        db: &mut Connection,
        seq: i64,
        phase: &str,
        turn: Option<&str>,
        immediate: Option<Option<arco_agent_api::SubmissionReply>>,
    ) -> Result<bool> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let db = &tx;
        if let Some(key) = turn {
            db.execute(
                "INSERT OR IGNORE INTO turn_binding VALUES(?,?)",
                params![seq, key],
            )
            .map_err(internal)?;
        }
        let changed = db
            .execute(
                "UPDATE operation SET phase=?1, estimate=CASE
                      WHEN ?1='rejected' THEN 0 ELSE estimate END, reserved=CASE
                      WHEN ?1='rejected' THEN 0 ELSE reserved END
                      WHERE seq=?2 AND phase='dispatching'",
                params![phase, seq],
            )
            .map_err(internal)?;
        if changed != 1 {
            return Err(busy());
        }
        if let Some(reply) = immediate {
            apply_reply(db, seq, reply).map_err(internal)?;
        }
        let warn = latch_dispatch_warning(db, seq)?;
        tx.commit().map_err(internal)?;
        Ok(warn)
    }
}
