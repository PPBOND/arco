use super::{
    Arc, ContentBlock, Core, ItemKind, OptionalExtension, Result, ThreadOpenResult,
    TransactionBehavior, digest, internal, observe_with_proof, params, read_body, reconcile_proof,
    verified_recovery,
};

impl Core {
    pub(crate) async fn native_confirmation(
        self: &Arc<Self>,
        s: ThreadOpenResult,
        end: String,
    ) -> Result<()> {
        let Some(terminal) = s.items.iter().find(|i| i.id == end) else {
            return Ok(());
        };
        let proof = s
            .items
            .iter()
            .rev()
            .filter(|i| {
                i.ordinal < terminal.ordinal && i.turn_id.is_some() && i.turn_id == terminal.turn_id
            })
            .find_map(|i| match &i.kind {
                ItemKind::UserMessage { content, .. } => digest(content)
                    .ok()
                    .map(|hash| (i.ordinal, hash, i.id.clone())),
                _ => None,
            });
        self.ledger(move |db| {
            let Some(item) = s
                .items
                .iter()
                .find(|i| i.id == end && matches!(i.kind, ItemKind::TurnEnd { .. }))
            else {
                return Ok(());
            };
            let key = item.turn_id.as_ref().unwrap_or(&item.id);
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let seq = Self::match_delivery(&proof, &tx, &s, key)?;
            let fresh_end = seq.is_none().then_some(item.ordinal);
            let seq = match seq {
                Some(seq) => seq,
                None => {
                    let pending = Self::pending_delivery(&tx, &s, item, key)?;
                    let Some(seq) = pending else { return Ok(()) };
                    let source = "unmeasured";
                    tx.execute(
                        "INSERT OR IGNORE INTO attribution(seq,thread,turn,source) VALUES(?,?,?,?)",
                        params![seq, s.thread.id, key, source],
                    )
                    .map_err(internal)?;
                    tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                        .map_err(internal)?;
                    seq
                }
            };
            Self::apply_proof(&tx, seq, &proof, key, &s)?;
            observe_with_proof(&tx, &s, fresh_end).map_err(internal)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    fn apply_proof(
        tx: &rusqlite::Transaction<'_>,
        seq: i64,
        proof: &Option<(u64, String, String)>,
        key: &String,
        s: &ThreadOpenResult,
    ) -> Result<()> {
        tx.execute(
            "UPDATE operation SET phase='confirmed', reserved=0
                    WHERE seq=? AND phase IN ('possible','confirmed')",
            [seq],
        )
        .map_err(internal)?;
        if let Some((ordinal, hash, id)) = proof {
            tx.execute(
                "UPDATE handoff_item SET ordinal=?2,item=?3,turn=?4 WHERE seq=?1 AND thread=?5
                    AND EXISTS(SELECT 1 FROM evidence WHERE seq=?1 AND body_hash=?6)",
                params![seq, ordinal, id, key, s.thread.id, hash],
            )
            .map_err(internal)?;
        }
        tx.execute(
            "DELETE FROM evidence WHERE seq=?
                    AND EXISTS(SELECT 1 FROM operation
                    WHERE seq=? AND phase IN ('confirmed', 'settled'))",
            params![seq, seq],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT OR IGNORE INTO delivered
                    SELECT o.target, o.source, p.anchor
                    FROM pending_anchor p JOIN operation o USING(seq)
                    WHERE p.seq=?",
            [seq],
        )
        .map_err(internal)?;
        tx.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])
            .map_err(internal)?;
        Ok(())
    }

    fn pending_delivery(
        tx: &rusqlite::Transaction<'_>,
        s: &ThreadOpenResult,
        item: &arco_proto::Item,
        key: &String,
    ) -> Result<Option<i64>> {
        let pending = tx
                        .query_row(
                            "SELECT a.seq FROM awaiting a JOIN operation o USING(seq) LEFT JOIN turn_binding b USING(seq)
                     WHERE a.thread=?1 AND o.phase IN ('possible','confirmed')
                     AND ((b.turn IS NULL AND a.first<=?2) OR b.turn=?3
                        OR b.turn=(SELECT prompt FROM turn_alias WHERE thread=?1 AND turn=?3))
                     ORDER BY b.turn IS NOT NULL DESC,a.first DESC,a.seq DESC LIMIT 1",
                 params![s.thread.id,item.ordinal,key],
                            |row| row.get::<_, i64>(0),
                        )
                        .optional()
                        .map_err(internal)?;
        Ok(pending)
    }

    fn match_delivery(
        proof: &Option<(u64, String, String)>,
        tx: &rusqlite::Transaction<'_>,
        s: &ThreadOpenResult,
        key: &String,
    ) -> Result<Option<i64>> {
        if let Some((ordinal, hash, _)) = proof {
            reconcile_proof(tx, &s.thread.id, key, *ordinal, hash).map_err(internal)?;
        }
        let seq = tx
            .query_row(
                "SELECT seq FROM attribution WHERE thread=? AND turn=?",
                params![s.thread.id, key],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(internal)?;
        Ok(seq)
    }

    pub(crate) async fn invalidate_coverage(self: &Arc<Self>, thread: String) -> Result<()> {
        if !self.membership_ready(&thread).await {
            return Ok(());
        }
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            tx.execute(
                "INSERT INTO history_version SELECT root,1 FROM member WHERE thread=?
                ON CONFLICT(root) DO UPDATE SET value=value+1",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute("DELETE FROM handoff_item WHERE thread=?", [&thread])
                .map_err(internal)?;
            tx.execute("DELETE FROM handoff_history WHERE thread=?", [&thread])
                .map_err(internal)?;
            tx.execute(
                "DELETE FROM pending_anchor WHERE seq IN (SELECT seq
                    FROM operation WHERE source=?1 OR target=?1)",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute(
                "DELETE FROM delivered WHERE source=?1 OR destination=?1",
                [&thread],
            )
            .map_err(internal)?;
            tx.execute(
                "UPDATE route SET revision=revision+1
                    WHERE root=(SELECT root FROM member
                    WHERE thread=?)",
                [thread],
            )
            .map_err(internal)?;
            tx.commit().map_err(internal)
        })
        .await
    }

    pub(crate) async fn recovery_payload(
        self: &Arc<Self>,
        seq: i64,
        blocks: Vec<ContentBlock>,
    ) -> Result<serde_json::Value> {
        if seq == 0 || blocks.is_empty() {
            return Ok(serde_json::json!({"content":blocks}));
        }
        self.ledger(move|db|{
            let proof=db.query_row("SELECT handoff_bytes,handoff_hash FROM operation WHERE seq=? AND handoff_hash IS NOT NULL",
                [seq],|row|Ok((row.get::<_,usize>(0)?,row.get::<_,String>(1)?))).optional().map_err(internal)?;
            verified_recovery(blocks,proof)
        }).await
    }

    pub(crate) async fn recover_entry(
        self: &Arc<Self>,
        thread: String,
        seq: i64,
        discard: bool,
    ) -> Result<Vec<ContentBlock>> {
        self.check_thread_visible(&thread)?;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let body: Vec<u8> = if seq == 0 {
                tx.query_row(
                    "SELECT body FROM reservation WHERE thread=? AND reason='recovery'",
                    [&thread],
                    |row| row.get(0),
                )
                .map_err(internal)?
            } else {
                tx.query_row(
                    "SELECT body FROM custody JOIN operation USING(seq)
                      WHERE seq=?1 AND (source=?2 OR target=?2)
                      AND phase IN ('held', 'rejected','superseded')
                      AND (reason IN ('recovery','returned','rejected') OR seq IN
                (SELECT seq FROM hold_reason WHERE reason='recovery'))",
                    params![seq, thread],
                    |row| row.get(0),
                )
                .map_err(internal)?
            };
            let blocks = if discard {
                if seq == 0 {
                    tx.execute("DELETE FROM reservation WHERE thread=?", [thread])
                        .map_err(internal)?;
                } else {
                    tx.execute(
                        "UPDATE operation SET phase='cancelled', estimate=0, reserved=0
                      WHERE seq=? AND phase!='superseded'",
                        [seq],
                    )
                    .map_err(internal)?;
                    tx.execute("DELETE FROM awaiting WHERE seq=?", [seq])
                        .map_err(internal)?;
                    tx.execute("DELETE FROM custody WHERE seq=?", [seq])
                        .map_err(internal)?;
                }
                Vec::new()
            } else {
                serde_json::from_slice(&read_body(&tx, body)?).map_err(internal)?
            };
            tx.commit().map_err(internal)?;
            Ok(blocks)
        })
        .await
    }
}
