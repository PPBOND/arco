use super::{
    Amounts, BTreeMap, Connection, ContentBlock, ModelPolicy, OptionalExtension, Result, Route,
    Segment, TurnUsage, Usage, busy, digest, internal, params,
};

/// If a native start succeeded but its final transaction could not commit,
/// reconcile only the local receipt. Never repeat a provider call here.
pub(super) fn verified_recovery(
    mut blocks: Vec<ContentBlock>,
    proof: Option<(usize, String)>,
) -> Result<serde_json::Value> {
    let Some((bytes, expected)) = proof else {
        return Ok(serde_json::json!({"content":blocks}));
    };
    let Some(ContentBlock::Text { text }) = blocks.first_mut() else {
        return Err(busy());
    };
    let prefix = text.get(..bytes).ok_or_else(busy)?;
    if digest(prefix)? != expected
        || !arco_proto::conversation::split_handoff(prefix).is_some_and(|(_, rest)| rest.is_empty())
    {
        return Err(busy());
    }
    let context = prefix.to_owned();
    text.drain(..bytes);
    if text.is_empty() {
        blocks.remove(0);
    }
    Ok(serde_json::json!({"content":blocks,"context":context}))
}

pub(super) fn repair_dispatch(db: &Connection, id: &str, receipt: &str) -> Result<()> {
    let tx = db.unchecked_transaction().map_err(internal)?;
    let (seq, root, agent, phase, target): (i64, String, String, String, Option<String>) = tx
        .query_row(
            "SELECT seq,root,agent,phase,target FROM operation WHERE receipt=?",
            [receipt],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(internal)?;
    if target.as_deref().is_some_and(|target| target != id) {
        return Err(busy());
    }
    if matches!(phase.as_str(), "dispatching" | "unknown") {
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
        tx.execute(
            "UPDATE operation SET target=?,phase='unknown' WHERE seq=?",
            params![id, seq],
        )
        .map_err(internal)?;
        tx.execute("UPDATE evidence SET target=? WHERE seq=?", params![id, seq])
            .map_err(internal)?;
        tx.execute("UPDATE custody SET reason='unknown' WHERE seq=?", [seq])
            .map_err(internal)?;
    } else if target.as_deref() != Some(id) {
        return Err(busy());
    }
    tx.commit().map_err(internal)
}

pub(super) fn repair_pending(home: &crate::home::Home, db: &Connection) {
    if home.read_state(|s| s.pending_bindings.is_empty()) {
        return;
    }
    for (id, receipt) in home.read_state(|s| s.pending_bindings.clone()) {
        if repair_dispatch(db, &id, &receipt).is_ok() {
            let _ = home.change_state(|s| {
                if s.pending_bindings.get(&id) == Some(&receipt) {
                    s.pending_bindings.remove(&id);
                }
            });
        }
    }
}

pub(super) fn retry_record<T>(
    db: &mut Connection,
    mut record: impl FnMut(&mut Connection) -> Result<T>,
) -> Result<T> {
    match record(db) {
        Ok(value) => Ok(value),
        Err(_) => record(db),
    }
}

pub(super) fn latch_dispatch_warning(db: &Connection, seq: i64) -> Result<bool> {
    let model_warned = db
        .execute(
            "UPDATE model_policy SET warned=1 WHERE warned=0 AND warn>0
                AND EXISTS(SELECT 1 FROM operation o JOIN model_budget b USING(agent,model)
                WHERE o.seq=? AND o.agent=model_policy.agent AND o.model=model_policy.model
                AND b.exposure-model_policy.baseline>=model_policy.warn)",
            [seq],
        )
        .map_err(internal)?
        == 1;
    db.execute(
        "INSERT INTO period(root,warned)
                    SELECT r.root, 1 FROM route r JOIN operation o
                    ON o.root=r.root LEFT JOIN period p
                    ON p.root=r.root WHERE o.seq=? AND r.warn>0
                    AND r.exposure-coalesce(p.baseline, 0)>=r.warn
                    ON CONFLICT(root) DO UPDATE SET warned=1
                    WHERE warned=0",
        [seq],
    )
    .map(|n| model_warned || n == 1)
    .map_err(internal)
}

pub(super) fn latch_warnings(db: &Connection, root: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE model_policy SET warned=1 WHERE warned=0 AND warn>0 AND EXISTS(
        SELECT 1 FROM model_budget b WHERE b.agent=model_policy.agent AND b.model=model_policy.model
        AND b.exposure-model_policy.baseline>=model_policy.warn)",
        [],
    )?;
    db.execute(
        "INSERT INTO period(root,warned) SELECT root,1 FROM route WHERE root=?1 AND warn>0
        AND exposure-coalesce((SELECT baseline FROM period WHERE root=?1),0)>=warn
        ON CONFLICT(root) DO UPDATE SET warned=1 WHERE warned=0",
        [root],
    )?;
    Ok(())
}

pub(super) fn read_usage(
    db: &Connection,
    r: Route,
    thread: &str,
    stopped: bool,
) -> rusqlite::Result<Usage> {
    let turns = recent_turn_usage(db, &r.root)?;
    let segments = recent_segments(db, &r.root)?;
    let (unknown, unknown_target) = unknown_target(db, &r.root, thread)?;
    let (estimated, reserved) = provisional_cost(db, &r.root)?;
    let (models, measured) = measured_usage(db, &r.root)?;
    let (model_warn, warn_now) = warning_status(db, &r)?;
    let recovery = recovery_candidates(db, thread)?;
    let policies = model_policies(db)?;
    let (gaps, input, output) = unallocated_usage(db, &r.root)?;
    let (partial, side_estimated, context_unknown) = usage_diagnostics(db, &r.root)?;
    let (carried, closable) = carried_exposure(db, &r.root)?;
    Ok(Usage {
        managed: false,
        managed_roots: 0,
        visible_roots: 0,
        policies,
        closable,
        gaps,
        unallocated: Amounts {
            input,
            output,
            ..Default::default()
        },
        partial,
        side_estimated,
        context_unknown,
        carried,
        recovery,
        reservation_active: false,
        conversation_id: r.root,
        active: r.active,
        exposure: r.spent,
        limit: r.limit,
        warning: r.warn,
        unknown,
        unknown_target,
        segments,
        turns,
        measured,
        models,
        estimated,
        reserved,
        stopped,
        warn_now: warn_now || model_warn,
    })
}

fn recent_turn_usage(db: &Connection, root: &str) -> rusqlite::Result<Vec<TurnUsage>> {
    let mut q = db.prepare_cached(
        "WITH recent AS MATERIALIZED (SELECT seq FROM operation WHERE root=? ORDER BY seq DESC LIMIT 512)
        SELECT m.thread,m.turn,m.model,m.input,m.cached,m.output,m.reasoning,a.source
        FROM recent JOIN attribution a USING(seq) JOIN meter m USING(thread,turn)
        ORDER BY a.seq DESC LIMIT 128",
    )?;
    let turns = q
        .query_map([root], |row| {
            Ok(TurnUsage {
                thread_id: row.get(0)?,
                turn: row.get(1)?,
                model: row.get(2)?,
                source: row.get(7)?,
                amounts: Amounts {
                    input: row.get(3)?,
                    cached: row.get(4)?,
                    output: row.get(5)?,
                    reasoning: row.get(6)?,
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(turns)
}

fn recent_segments(db: &Connection, root: &str) -> rusqlite::Result<Vec<Segment>> {
    let mut q = db.prepare_cached(
        "SELECT seq, thread, first, last, model, created
            FROM segment WHERE root=? ORDER BY seq DESC LIMIT 64",
    )?;
    let segments = q
        .query_map([root], |row| {
            Ok(Segment {
                seq: row.get(0)?,
                thread_id: row.get(1)?,
                first: row.get(2)?,
                last: row.get(3)?,
                model: row.get(4)?,
                created: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(segments)
}

fn unknown_target(
    db: &Connection,
    root: &str,
    thread: &str,
) -> rusqlite::Result<(Option<i64>, Option<String>)> {
    let unresolved = db
        .query_row(
            "SELECT seq, CASE WHEN target=?2 THEN source ELSE target END
                FROM operation WHERE seq IN (SELECT seq FROM operation WHERE root=?1 AND phase='unknown'
                UNION ALL SELECT seq FROM route_hold WHERE root=?1) AND (source=?2 OR target=?2)",
            params![root, thread],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let (unknown, unknown_target) = unresolved
        .map(|(seq, target)| (Some(seq), target))
        .unwrap_or_default();
    Ok((unknown, unknown_target))
}

fn provisional_cost(db: &Connection, root: &str) -> rusqlite::Result<(u64, u64)> {
    let (estimated, reserved) = db
        .query_row(
            "SELECT estimated,reserved FROM provisional WHERE root=?",
            [root],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    Ok((estimated, reserved))
}

fn measured_usage(
    db: &Connection,
    root: &str,
) -> rusqlite::Result<(BTreeMap<String, Amounts>, Amounts)> {
    let mut q = db.prepare_cached(
        "SELECT agent, model, input, cached, output, reasoning
            FROM model_total WHERE root=?",
    )?;
    let models: BTreeMap<String, Amounts> = q
        .query_map([root], |row| {
            Ok((
                format!(
                    "{} / {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?
                ),
                Amounts {
                    input: row.get(2)?,
                    cached: row.get(3)?,
                    output: row.get(4)?,
                    reasoning: row.get(5)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut measured = Amounts::default();
    for v in models.values() {
        for (sum, value) in [
            (&mut measured.input, v.input),
            (&mut measured.cached, v.cached),
            (&mut measured.output, v.output),
            (&mut measured.reasoning, v.reasoning),
        ] {
            if let Some(n) = value {
                *sum = Some(sum.unwrap_or_default().saturating_add(n));
            }
        }
    }
    Ok((models, measured))
}

fn warning_status(db: &Connection, r: &Route) -> rusqlite::Result<(bool, bool)> {
    let model_warn = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_policy p JOIN model_budget b USING(agent,model)
        WHERE p.warned=0 AND p.warn>0 AND b.exposure-p.baseline>=p.warn)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let warn_now = r.warn.is_some_and(|n| n > 0 && r.spent >= n)
        && db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM period WHERE root=? AND warned=1)",
            [&r.root],
            |r| r.get::<_, bool>(0),
        )?;
    Ok((model_warn, warn_now))
}

fn recovery_candidates(db: &Connection, thread: &str) -> rusqlite::Result<Vec<i64>> {
    let mut held = db.prepare_cached(
        "SELECT seq FROM custody JOIN operation USING(seq)
            WHERE (source=?1 OR target=?1) AND phase IN ('held', 'rejected','superseded')
            AND (reason IN ('recovery','returned','rejected') OR seq IN
                (SELECT seq FROM hold_reason WHERE reason='recovery')) UNION ALL
            SELECT 0 FROM reservation WHERE thread=?1
            AND reason='recovery' ORDER BY seq LIMIT 32",
    )?;
    let recovery = held
        .query_map([thread], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(recovery)
}

fn model_policies(db: &Connection) -> rusqlite::Result<Vec<ModelPolicy>> {
    let mut stmt=db.prepare_cached("SELECT b.agent,b.model,b.limit_tokens,p.warn,
        max(0,b.exposure-coalesce(p.baseline,0)) FROM model_budget b
        LEFT JOIN model_policy p USING(agent,model) WHERE b.exposure>0 OR b.limit_tokens>0 OR p.warn>0
        ORDER BY b.agent,b.model LIMIT 256")?;
    let policies = stmt
        .query_map([], |row| {
            Ok(ModelPolicy {
                agent: row.get(0)?,
                model: row.get(1)?,
                limit: row.get(2)?,
                warning: row.get(3)?,
                spent: row.get(4)?,
                reset: false,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(policies)
}

fn unallocated_usage(
    db: &Connection,
    root: &str,
) -> rusqlite::Result<(u64, Option<u64>, Option<u64>)> {
    let (gaps, input, output) = db.query_row(
        "SELECT count(*),sum(input),sum(output)
        FROM gaps JOIN member USING(thread) WHERE root=?",
        [root],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok((gaps, input, output))
}

fn usage_diagnostics(db: &Connection, root: &str) -> rusqlite::Result<(u64, u64, bool)> {
    let (partial, side_estimated, context_unknown) = db
        .query_row(
            "SELECT partial,side,unknown>0 FROM diagnostic WHERE root=?",
            [root],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .unwrap_or_default();
    Ok((partial, side_estimated, context_unknown))
}

fn carried_exposure(db: &Connection, root: &str) -> rusqlite::Result<(u64, Option<(i64, u64)>)> {
    let carried=db.query_row("SELECT coalesce(sum(estimate+reserved),0) FROM operation WHERE root=?1 AND reserved>0 AND seq<=(SELECT seq FROM cutoff WHERE root=?1)",[root],|r|r.get(0))?;
    let closable=db.query_row("SELECT seq,estimate FROM operation WHERE root=?1 AND phase IN ('possible','confirmed','superseded') AND reserved=0 AND estimate>0
        AND NOT EXISTS(SELECT 1 FROM attribution a WHERE a.seq=operation.seq AND a.cost IS NOT NULL)
        AND NOT EXISTS(SELECT 1 FROM awaiting a WHERE a.seq=operation.seq)
        ORDER BY seq DESC LIMIT 1",[root],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    Ok((carried, closable))
}
