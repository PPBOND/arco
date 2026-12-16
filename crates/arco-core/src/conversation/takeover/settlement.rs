use super::*;

struct Outcome {
    context: ReceiptContext,
    target: Option<String>,
    rejected: bool,
    cancelled: bool,
    failed_restore: bool,
    trace: Arc<SubmissionTrace>,
}

impl Core {
    pub(super) async fn record_transfer(
        self: &Arc<Self>,
        context: ReceiptContext,
        delivery: Delivery,
    ) -> Result<ThreadSummary> {
        let Delivery {
            result,
            trace,
            cancelled,
            reply_rx,
        } = delivery;
        let failed_restore = trace
            .restore_failed
            .load(std::sync::atomic::Ordering::Acquire);
        let replaced = context.gap.clone();
        let reply_key = context.receipt.clone();
        let next = context.next;
        let target = result.as_ref().ok().map(|s| s.id.clone());
        let rejected = result.as_ref().is_err_and(|e| proven_rejection(e.code));
        let outcome = Outcome {
            context,
            target,
            rejected,
            cancelled,
            failed_restore,
            trace,
        };
        let recorded = self
            .ledger(move |db| retry_record(db, |db| outcome.record(db)))
            .await;
        if recorded.is_err() {
            self.home.log("Takeover receipt requires reconciliation");
            return match result {
                Ok(summary) => {
                    self.reconcile_transfer(summary.id, reply_key, reply_rx)
                        .await
                }
                Err(error) => Err(error),
            };
        }
        if matches!(recorded, Ok(true))
            && let Ok(summary) = &result
            && let Some(thread) = self.sessions.get(&summary.id)
        {
            thread.notify_budget_warning();
        }
        self.track_submission(reply_rx, None, Some(reply_key));
        if let Ok(summary) = &result {
            self.backup_member(summary, replaced, next).await;
        }
        result
    }

    async fn reconcile_transfer(
        self: &Arc<Self>,
        id: String,
        reply_key: String,
        reply_rx: UnboundedReceiver<SubmissionReply>,
    ) -> Result<ThreadSummary> {
        self.ledger_store
            .members
            .write()
            .unwrap()
            .insert(id.clone());
        let key = reply_key.clone();
        let core = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if core
                .home
                .change_state(|s| {
                    s.managed_threads.insert(id.clone());
                    s.pending_bindings.insert(id.clone(), reply_key.clone());
                })
                .is_err()
            {
                core.home.log("Could not persist pending native binding");
            }
            if let Some(db) = core.ledger_store.connection.lock().unwrap().as_ref() {
                repair_pending(&core.home, db);
                core.reconcile_candidates(db);
            }
        })
        .await;
        // Correlated ACP replies may already be buffered. Apply them only
        // after the destination has been recorded for reconciliation.
        self.track_submission(reply_rx, None, Some(key));
        Err(AgentError::new(
            ErrorCode::DeliveryUnknown,
            "Native send completed but receipt storage failed. Open Usage on the desktop to reconcile before sending again.",
        ))
    }

    async fn backup_member(
        self: &Arc<Self>,
        summary: &ThreadSummary,
        replaced: Option<String>,
        next: u64,
    ) {
        if self.remember_member(summary.id.clone()).await.is_err() {
            self.home.log("Could not persist managed member backup");
        }
        if let Some(id) = replaced {
            self.ledger_store.members.write().unwrap().remove(&id);
            let core = self.clone();
            if !matches!(
                tokio::task::spawn_blocking(move || core.home.change_state(|state| {
                    state.managed_threads.remove(&id);
                }))
                .await,
                Ok(Ok(_))
            ) {
                self.home.log("Could not update deleted member backup");
            }
        }
        if let Some(thread) = self.sessions.get(&summary.id)
            && let Some(end) = thread.recent_confirmation(next)
        {
            let _ = self
                .native_confirmation(thread.meter_snapshot(8, true).0, end)
                .await;
        }
    }
}

impl Outcome {
    fn record(&self, db: &mut Connection) -> Result<bool> {
        let receipt = &self.context.receipt;
        let target = &self.target;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let (seq, already): (i64, bool) = tx
            .query_row(
                "SELECT seq,phase!='dispatching' FROM operation WHERE receipt=?",
                [&receipt],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(internal)?;
        if already {
            let complete=tx.query_row("SELECT EXISTS(SELECT 1 FROM operation o JOIN member m ON m.root=o.root AND m.thread=o.target WHERE o.seq=?1 AND o.target=?2 AND o.phase IN ('possible','confirmed','settled'))",params![seq,target],|row|row.get::<_,bool>(0)).map_err(internal)?;
            if complete {
                return Ok(false);
            }
            return Err(busy());
        }
        if let Some(id) = target {
            self.promote(&tx, seq, id)?;
        }
        if self.cancelled || self.rejected {
            self.release(&tx, seq)?;
        }
        tx.execute(
            "UPDATE operation SET target=coalesce(?,target),
                        phase=CASE WHEN phase IN ('confirmed','settled') THEN phase ELSE ? END
                        WHERE receipt=?",
            params![target, self.phase(), receipt],
        )
        .map_err(internal)?;
        let warned = target.is_some() && latch_dispatch_warning(&tx, seq)?;
        tx.commit().map_err(internal)?;
        Ok(warned)
    }

    fn phase(&self) -> &'static str {
        if self.target.is_some() {
            "possible"
        } else if self.failed_restore {
            "rejected"
        } else if self.cancelled {
            "cancelled"
        } else if self.rejected {
            "rejected"
        } else {
            "unknown"
        }
    }

    fn promote(&self, tx: &Transaction<'_>, seq: i64, id: &str) -> Result<()> {
        let ReceiptContext {
            gap, root, agent, ..
        } = &self.context;
        if let Some(old) = gap {
            tx.execute(
                "DELETE FROM member WHERE thread=? AND root=?",
                params![old, root],
            )
            .map_err(internal)?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO member(thread,root,agent) VALUES(?,?,?)",
            params![id, root, agent],
        )
        .map_err(internal)?;
        if !tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM member WHERE thread=? AND root=? AND agent=?)",
                params![id, root, agent],
                |r| r.get::<_, bool>(0),
            )
            .map_err(internal)?
        {
            return Err(busy());
        }
        self.attach_turn(tx, seq, id)
    }

    fn attach_turn(&self, tx: &Transaction<'_>, seq: i64, id: &str) -> Result<()> {
        let ReceiptContext {
            root,
            fresh,
            next,
            receipt,
            previous_model,
            limit,
            warning,
            ..
        } = &self.context;
        let trace = &self.trace;
        if *fresh {
            tx.execute(
                "UPDATE operation SET target=? WHERE seq=?",
                params![id, seq],
            )
            .map_err(internal)?;
            tx.execute("UPDATE evidence SET target=? WHERE seq=?", params![id, seq])
                .map_err(internal)?;
        }
        promote_target(tx, seq, id).map_err(internal)?;
        if *fresh {
            tx.execute("INSERT OR IGNORE INTO counters VALUES(?,0,0,0,0)", [id])
                .map_err(internal)?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO awaiting SELECT seq, ?, ?
                      FROM operation o WHERE receipt=? AND NOT EXISTS
                      (SELECT 1 FROM attribution a WHERE a.seq=o.seq)",
            params![id, next, receipt],
        )
        .map_err(internal)?;
        if let Some(turn) = trace.turn.get() {
            tx.execute(
                "INSERT OR IGNORE INTO turn_binding SELECT seq,? FROM operation WHERE receipt=?",
                params![turn, receipt],
            )
            .map_err(internal)?;
        }
        remember_prefix(tx, seq, id).map_err(internal)?;
        align_segments(tx, root, id, Some(seq), previous_model.as_deref()).map_err(internal)?;
        tx.execute(
            "UPDATE route SET active=?, revision=revision+1, limit_tokens=?, warn=?
                      WHERE root=?",
            params![id, limit, warning, root],
        )
        .map_err(internal)?;
        Ok(())
    }

    fn release(&self, tx: &Transaction<'_>, seq: i64) -> Result<()> {
        let ReceiptContext { root, receipt, .. } = &self.context;
        if self.failed_restore {
            tx.execute(
                "INSERT OR REPLACE INTO route_hold(root,seq) VALUES(?,?)",
                params![root, seq],
            )
            .map_err(internal)?;
            tx.execute("UPDATE custody SET reason='rejected' WHERE seq=?", [seq])
                .map_err(internal)?;
        } else {
            tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                .map_err(internal)?;
        }
        tx.execute(
            "DELETE FROM awaiting WHERE seq=(SELECT seq
                      FROM operation WHERE receipt=?)",
            [&receipt],
        )
        .map_err(internal)?;
        tx.execute(
            "UPDATE operation SET estimate=0,reserved=0 WHERE receipt=?",
            [&receipt],
        )
        .map_err(internal)?;
        Ok(())
    }
}
