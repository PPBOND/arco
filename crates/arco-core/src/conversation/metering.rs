use super::{Connection, ItemKind, OptionalExtension, ThreadOpenResult, params};
type Counters = [Option<u64>; 4];
pub(super) fn observe(db: &Connection, s: &ThreadOpenResult) -> rusqlite::Result<()> {
    observe_with_proof(db, s, None)
}

pub(super) fn observe_with_proof(
    db: &Connection,
    s: &ThreadOpenResult,
    new_end: Option<u64>,
) -> rusqlite::Result<()> {
    let last_end = s
        .items
        .iter()
        .rev()
        .find(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
        .map(|i| i.ordinal);
    let mut newly_attributed = new_end.is_some() && new_end == last_end;
    // A preview can revisit hundreds of turns with no receipt left to match.
    if last_end.is_none()
        || !db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM awaiting WHERE thread=?)")?
            .query_row([&s.thread.id], |r| r.get::<_, bool>(0))?
    {
        return observe_counts(db, s, newly_attributed);
    }
    // Consume every terminal boundary before looking at optional counters. A
    // missing counter must not let the next response settle the previous turn.
    for item in &s.items {
        if !matches!(item.kind, ItemKind::TurnEnd { .. }) {
            continue;
        }
        let key = item.turn_id.as_ref().unwrap_or(&item.id);
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM attribution WHERE thread=? AND turn=?)",
            params![s.thread.id, key],
            |r| r.get::<_, bool>(0),
        )? {
            continue;
        }
        let seq = db
            .query_row(
                "SELECT a.seq FROM awaiting a JOIN operation o USING(seq) LEFT JOIN turn_binding b USING(seq)
                     WHERE a.thread=?1 AND o.phase IN ('possible','confirmed')
                     AND ((b.turn IS NULL AND a.first<=?2) OR b.turn=?3
                        OR b.turn=(SELECT prompt FROM turn_alias WHERE thread=?1 AND turn=?3))
                     ORDER BY b.turn IS NOT NULL DESC,a.first DESC,a.seq DESC LIMIT 1",
                 params![s.thread.id,item.ordinal,key],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(seq) = seq {
            db.execute(
                "INSERT OR IGNORE INTO attribution(seq, thread, turn, source) VALUES(?, ?, ?,
                    'unmeasured')",
                params![seq, s.thread.id, key],
            )?;
            newly_attributed |= last_end == Some(item.ordinal);
            db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
            db.execute("UPDATE operation SET reserved=0 WHERE seq=?", [seq])?;
        }
    }
    observe_counts(db, s, newly_attributed)
}

pub(super) fn apply_provider_split(
    db: &Connection,
    seq: i64,
    id: &str,
    key: &str,
) -> rusqlite::Result<()> {
    let (root, agent, selected): (String, String, String) = db.query_row(
        "SELECT root,agent,model FROM operation WHERE seq=?",
        [seq],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if db.execute("INSERT OR IGNORE INTO attributed_delta VALUES(?)", [seq])? == 0 {
        return Ok(());
    }
    let mut q = db.prepare(
        "SELECT model,input,cached,output,reasoning FROM provider_delta WHERE thread=? AND turn=?",
    )?;
    let mut rows = q.query(params![id, key])?;
    while let Some(row) = rows.next()? {
        let model: String = row.get(0)?;
        let input: u64 = row.get(1)?;
        let cached: Option<u64> = row.get(2)?;
        let output: u64 = row.get(3)?;
        let reasoning: Option<u64> = row.get(4)?;
        db.execute("INSERT INTO model_total VALUES(?,?,?,?,?,?,?)
            ON CONFLICT(root,agent,model) DO UPDATE SET input=coalesce(input,0)+excluded.input,
            output=coalesce(output,0)+excluded.output,
            cached=CASE WHEN excluded.cached IS NULL THEN cached ELSE coalesce(cached,0)+excluded.cached END,
            reasoning=CASE WHEN excluded.reasoning IS NULL THEN reasoning ELSE coalesce(reasoning,0)+excluded.reasoning END",
            params![root,agent,model,input,cached,output,reasoning])?;
        if model != selected {
            let cost = input.saturating_add(output);
            db.execute(
                "UPDATE model_policy SET baseline=baseline+CASE WHEN model=?1 THEN ?2 ELSE -?2 END
                WHERE agent=?3 AND model IN (?1,?4) AND cut>=?5",
                params![model, cost, agent, selected, seq],
            )?;
            db.execute(
                "UPDATE model_budget SET exposure=exposure-? WHERE agent=? AND model=?",
                params![cost, agent, selected],
            )?;
            db.execute(
                "INSERT INTO model_budget(agent,model,exposure) VALUES(?,?,?)
                ON CONFLICT(agent,model) DO UPDATE SET exposure=exposure+excluded.exposure",
                params![agent, model, cost],
            )?;
        }
    }
    Ok(())
}

pub(super) fn observe_counts(
    db: &Connection,
    s: &ThreadOpenResult,
    newly_attributed: bool,
) -> rusqlite::Result<()> {
    let id = &s.thread.id;
    let codex = crate::history::is_codex(&s.thread.agent_id);
    let mut ends = s
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::TurnEnd { .. }));
    if codex {
        // Cumulative counters belong only to the newest completed turn.
        let last = ends.next_back();
        let delta = observe_cumulative(db, s, newly_attributed, last.is_some())?;
        if let (Some(item), Some(values)) = (last, delta) {
            let key = item.turn_id.as_ref().unwrap_or(&item.id);
            attribute_turn(db, id, key, values, "nativeCumulativeDelta", true)?;
        }
        return Ok(());
    }
    for item in ends {
        let ItemKind::TurnEnd { usage, .. } = &item.kind else {
            continue;
        };
        let key = item.turn_id.as_ref().unwrap_or(&item.id);
        let breakdown = if crate::history::is_claude(&s.thread.agent_id) {
            provider_counts(db, id, key)?
        } else {
            None
        };
        let (values, source) = if let Some(parts) = breakdown.filter(|parts| {
            usage
                .as_ref()
                .is_none_or(|u| parts[0] >= u.input && parts[2] >= u.output)
        }) {
            (parts, "providerModelDelta")
        } else if let Some(u) = usage {
            (
                [u.input, u.cached_input, u.output, u.reasoning],
                if crate::history::is_claude(&s.thread.agent_id) {
                    "partialMainLoop"
                } else {
                    "nativeTurn"
                },
            )
        } else {
            continue;
        };
        if values.iter().all(Option::is_none) {
            continue;
        }
        attribute_turn(db, id, key, values, source, codex)?;
    }
    Ok(())
}

fn provider_counts(db: &Connection, id: &str, key: &str) -> rusqlite::Result<Option<Counters>> {
    db.query_row(
        "SELECT sum(input),sum(cached),sum(output),sum(reasoning) FROM provider_delta
                WHERE thread=? AND turn=? HAVING count(*)>0",
        params![id, key],
        |r| Ok([r.get::<_, Option<u64>>(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
    )
    .optional()
}

fn previous_counters(db: &Connection, id: &str) -> rusqlite::Result<Option<Counters>> {
    db.query_row(
        "SELECT input,cached,output,reasoning FROM counters WHERE thread=?",
        [id],
        |row| {
            Ok([
                row.get::<_, Option<u64>>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
            ])
        },
    )
    .optional()
}

fn observe_cumulative(
    db: &Connection,
    s: &ThreadOpenResult,
    newly_attributed: bool,
    has_end: bool,
) -> rusqlite::Result<Option<Counters>> {
    let id = &s.thread.id;
    let mut cumulative = None;
    let Some(total) = &s.usage.total else {
        return Ok(None);
    };
    let mut now = [
        total.input,
        total.cached_input,
        total.output,
        total.reasoning,
    ];
    let old = previous_counters(db, id)?;
    let mut reset = false;
    if let Some(old) = old {
        if !has_end {
            return Ok(None);
        }
        let (delta, restarted) = counter_delta(&mut now, old);
        reset = restarted;
        if !reset
            && (delta.iter().any(|v| v.is_some_and(|n| n > 0))
                || (newly_attributed && delta[0].is_some() && delta[2].is_some()))
        {
            cumulative = Some(delta);
        }
        if now == old {
            return Ok(cumulative);
        }
    }
    if reset && !newly_attributed && already_attributed(db, s) {
        return Ok(None);
    }
    db.execute(
        "INSERT OR REPLACE INTO counters VALUES(?,?,?,?,?)",
        params![id, now[0], now[1], now[2], now[3]],
    )?;
    if reset {
        db.execute(
            "INSERT INTO stream(thread, reset) VALUES(?, 1)
                    ON CONFLICT(thread) DO UPDATE SET reset=reset+1",
            [id],
        )?;
    }
    Ok(cumulative)
}

fn counter_delta(now: &mut Counters, old: Counters) -> (Counters, bool) {
    let mut reset = false;
    let mut delta = [None; 4];
    for ((slot, n), prev) in delta.iter_mut().zip(now).zip(old) {
        if let (Some(current), Some(previous)) = (*n, prev) {
            reset |= current < previous;
            *slot = current.checked_sub(previous);
        }
        if n.is_none() {
            *n = prev;
        }
    }
    (delta, reset)
}

fn already_attributed(db: &Connection, s: &ThreadOpenResult) -> bool {
    let id = &s.thread.id;
    s.items
        .iter()
        .rev()
        .find(|i| matches!(i.kind, ItemKind::TurnEnd { .. }))
        .is_some_and(|item| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM attribution WHERE thread=? AND turn=?)",
                params![id, item.turn_id.as_ref().unwrap_or(&item.id)],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(true)
        })
}

fn attribute_turn(
    db: &Connection,
    id: &str,
    key: &str,
    values: Counters,
    source: &str,
    codex: bool,
) -> rusqlite::Result<()> {
    let existing = db
        .prepare_cached(
            "SELECT a.seq, d.seq IS NOT NULL,
                    a.source=?3 AND o.phase IS 'settled' AND a.cost IS (m.input+m.output),
                    m.input, m.cached, m.output, m.reasoning
             FROM attribution a LEFT JOIN attributed_delta d USING(seq)
             LEFT JOIN operation o USING(seq) LEFT JOIN meter m USING(thread,turn)
             WHERE a.thread=?1 AND a.turn=?2",
        )?
        .query_row(params![id, key, source], |r| {
            let prior: Counters = [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?];
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, bool>(2)?,
                prior,
            ))
        })
        .optional()?;
    let Some((seq, split, settled, prior)) = existing else {
        db.execute(
            "INSERT INTO gaps(thread,turn,input,output) SELECT ?1,?2,?3,?4
                WHERE EXISTS(SELECT 1 FROM member WHERE thread=?1) ON CONFLICT(thread,turn)
                DO UPDATE SET input=coalesce(excluded.input,input),output=coalesce(excluded.output,output)
                WHERE (excluded.input IS NOT NULL AND input IS NOT excluded.input)
                   OR (excluded.output IS NOT NULL AND output IS NOT excluded.output)",
            params![id, key, values[0], values[2]],
        )?;
        return Ok(());
    };
    // A later receipt can resolve a previously unattributed turn.
    db.prepare_cached("DELETE FROM gaps WHERE thread=? AND turn=?")?
        .execute(params![id, key])?;
    if split || (!codex && settled && values == prior) {
        return Ok(());
    }
    let detailed = source == "providerModelDelta";
    db.execute(
        "UPDATE attribution SET source=? WHERE seq=?",
        params![source, seq],
    )?;
    let mut measured = values;
    if !detailed {
        // A missing field leaves its contribution in model_total. Keep its baseline too.
        for (value, previous) in measured.iter_mut().zip(prior) {
            if let Some(n) = previous {
                if codex {
                    *value = Some(n.saturating_add(value.unwrap_or_default()));
                } else {
                    value.get_or_insert(n);
                }
            }
        }
    }
    // Only a complete turn report can settle an estimate. Codex reports cumulative deltas.
    let billable = if codex { measured } else { values };
    let cost = billable[0]
        .zip(billable[2])
        .map(|(i, o)| i.saturating_add(o));
    update_totals(db, id, key, seq, detailed, measured, prior)?;
    record_measurement(db, id, key, seq, measured, cost)
}

fn update_totals(
    db: &Connection,
    id: &str,
    key: &str,
    seq: i64,
    detailed: bool,
    measured: Counters,
    prior: Counters,
) -> rusqlite::Result<()> {
    if detailed {
        // A late breakdown replaces any previously recorded main-loop-only counters.
        db.execute("UPDATE model_total SET input=model_total.input-coalesce(m.input,0),cached=model_total.cached-coalesce(m.cached,0),
                output=model_total.output-coalesce(m.output,0),reasoning=model_total.reasoning-coalesce(m.reasoning,0)
                FROM (SELECT o.root AS r,o.agent AS a,o.model AS k,t.input,t.cached,t.output,t.reasoning
                FROM operation o JOIN meter t ON t.thread=? AND t.turn=? WHERE o.seq=?) m
                WHERE root=m.r AND agent=m.a AND model=m.k", params![id,key,seq])?;
        apply_provider_split(db, seq, id, key)?;
    } else {
        db.execute(
            "INSERT INTO model_total(root, agent, model, input, cached, output,
                reasoning) SELECT o.root, o.agent, o.model, ?1, ?2, ?3, ?4
                FROM operation o WHERE o.seq=?5
                ON CONFLICT(root,agent,model) DO UPDATE
                SET input=CASE WHEN ?1 IS NULL THEN input ELSE coalesce(input,0)+?1-coalesce(?6,0) END,
                    cached=CASE WHEN ?2 IS NULL THEN cached ELSE coalesce(cached,0)+?2-coalesce(?7,0) END,
                    output=CASE WHEN ?3 IS NULL THEN output ELSE coalesce(output,0)+?3-coalesce(?8,0) END,
                    reasoning=CASE WHEN ?4 IS NULL THEN reasoning ELSE coalesce(reasoning,0)+?4-coalesce(?9,0) END",
            params![
                measured[0],
                measured[1],
                measured[2],
                measured[3],
                seq,
                prior[0],
                prior[1],
                prior[2],
                prior[3]
            ],
        )?;
    }
    Ok(())
}

fn record_measurement(
    db: &Connection,
    id: &str,
    key: &str,
    seq: i64,
    measured: Counters,
    cost: Option<u64>,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO meter(thread, turn, model, input, cached, output,
                reasoning) SELECT ?,?,model,?,?,?,?
                FROM operation WHERE seq=?",
        params![
            id,
            key,
            measured[0],
            measured[1],
            measured[2],
            measured[3],
            seq
        ],
    )?;
    if let Some(cost) = cost {
        db.execute(
            "UPDATE attribution SET cost=? WHERE seq=?",
            params![cost, seq],
        )?;
        db.execute(
            "UPDATE operation SET estimate=?,reserved=0,phase='settled' WHERE seq=?",
            params![cost, seq],
        )?;
    }
    Ok(())
}
