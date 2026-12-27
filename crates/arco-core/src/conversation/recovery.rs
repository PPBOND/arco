use super::{
    Arc, ContentBlock, Core, ErrorCode, Result, TransactionBehavior, align_resolved, busy,
    ensure_idle, internal, params, read_body, select_survivor,
};

impl Core {
    pub(crate) async fn choose_route(
        self: &Arc<Self>,
        thread: String,
        expected: String,
    ) -> Result<()> {
        let (snapshot, owner) = self.open_with_output(&thread, Some(1), true).await?;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        ensure_idle(&snapshot)?;
        if expected == thread {
            return Err(busy());
        }
        if !self.thread_deleted(&expected) {
            match self.open_with_output(&expected, Some(1), true).await {
                Ok((s, _)) if !s.thread.resumable => {}
                Err(e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::NotResumable) => {}
                _ => return Err(busy()),
            }
        }
        let _op = owner.operations.lock().await;
        super::reconciliation::idle_summary(&owner)?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            select_survivor(&tx, &thread, &expected)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn acknowledge_unknown(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        chosen: String,
        prepare_resend: bool,
    ) -> Result<Vec<ContentBlock>> {
        let owner = self.open_with_output(&thread, Some(1), true).await?.1;
        let _gate = owner.route_gate.try_write().map_err(|_| busy())?;
        let (_, actor) = self.open_with_output(&chosen, Some(1), true).await?;
        let _other = if chosen != thread {
            Some(actor.route_gate.try_write().map_err(|_| busy())?)
        } else {
            None
        };
        let _op = owner.operations.lock().await;
        let _selected_op = if chosen != thread {
            Some(actor.operations.try_lock().map_err(|_| busy())?)
        } else {
            None
        };
        super::reconciliation::idle_summary(&actor)?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            Self::resolve_route(&tx, seq, &thread, &chosen)?;
            let draft = Self::recover_draft(&tx, seq, prepare_resend)?;
            tx.execute("UPDATE evidence SET checked=1 WHERE seq=?", [seq])
                .map_err(internal)?;
            tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                .map_err(internal)?;
            tx.commit().map_err(internal)?;
            Ok(draft)
        })
        .await
    }

    fn resolve_route(
        tx: &rusqlite::Transaction<'_>,
        seq: i64,
        thread: &str,
        chosen: &str,
    ) -> Result<()> {
        let count = tx
            .execute(
                "UPDATE operation SET phase='superseded',reserved=0
                      WHERE seq=?1 AND (source=?2 OR target=?2)
                      AND (phase='unknown' OR seq IN (SELECT seq FROM route_hold))
                      AND (?3=source OR ?3=target)
                      AND root=(SELECT root FROM member
                      WHERE thread=?3)",
                params![seq, thread, chosen],
            )
            .map_err(internal)?;
        if count != 1 {
            return Err(busy());
        }
        let changed = tx
            .execute(
                "UPDATE route SET active=?1,revision=revision+1
                      WHERE root=(SELECT root FROM operation
                      WHERE seq=?2) AND active IN (SELECT source
                      FROM operation WHERE seq=?2 UNION
                      SELECT target FROM operation WHERE seq=?2)",
                params![chosen, seq],
            )
            .map_err(internal)?;
        if changed != 1 {
            return Err(busy());
        }
        align_resolved(tx, seq).map_err(internal)?;
        Ok(())
    }

    fn recover_draft(
        tx: &rusqlite::Transaction<'_>,
        seq: i64,
        prepare_resend: bool,
    ) -> Result<Vec<ContentBlock>> {
        let rejected = tx
            .execute("DELETE FROM route_hold WHERE seq=?", [seq])
            .map_err(internal)?
            != 0;
        if rejected {
            tx.execute("UPDATE operation SET phase='rejected' WHERE seq=?", [seq])
                .map_err(internal)?;
        } else if !prepare_resend {
            tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                .map_err(internal)?;
        }
        let draft = if prepare_resend {
            let bytes: Vec<u8> = tx
                .query_row("SELECT body FROM custody WHERE seq=?", [seq], |r| r.get(0))
                .map_err(internal)?;
            tx.execute("UPDATE custody SET reason='returned' WHERE seq=?", [seq])
                .map_err(internal)?;
            serde_json::from_slice(&read_body(tx, bytes)?).map_err(internal)?
        } else {
            Vec::new()
        };
        Ok(draft)
    }
}
