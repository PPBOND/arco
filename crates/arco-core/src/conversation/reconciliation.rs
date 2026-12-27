use super::{
    AgentError, Connection, ErrorCode, OptionalExtension, Result, ThreadOpenResult, ThreadStatus,
    busy, internal, params, promote_target, remember_prefix,
};

pub(super) fn apply_reply(
    db: &Connection,
    seq: i64,
    reply: Option<arco_agent_api::SubmissionReply>,
) -> rusqlite::Result<()> {
    use arco_agent_api::SubmissionReply::*;
    match reply {
        Some(Rejected) => {
            let changed = db.execute(
                "UPDATE operation SET phase='rejected',estimate=0,reserved=0
                    WHERE seq=? AND phase IN ('possible', 'confirmed', 'settled', 'unknown')",
                [seq],
            )?;
            if changed > 0 {
                db.execute(
                    "INSERT OR REPLACE INTO route_hold SELECT root,seq FROM operation
                   WHERE seq=? AND source!=target AND NOT EXISTS
                   (SELECT 1 FROM operation n WHERE n.root=operation.root
                    AND n.seq>operation.seq AND n.source!=n.target
                    AND n.phase IN ('confirmed','settled','possible'))",
                    [seq],
                )?;
                db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
                db.execute("UPDATE custody SET reason='rejected' WHERE seq=?", [seq])?;
                db.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])?;
            }
        }
        Some(Unknown) => {
            db.execute(
                "UPDATE operation SET phase='unknown'
                    WHERE seq=? AND phase='possible'",
                [seq],
            )?;
        }
        Some(Received) => {
            reconcile_received(db, seq)?;
            db.execute(
                "UPDATE operation SET phase='confirmed',
                    reserved=CASE WHEN phase='unknown' THEN 0 ELSE reserved END
                    WHERE seq=? AND phase IN ('possible', 'unknown')",
                [seq],
            )?;
            record_rejection(db, seq)?;
            db.execute("DELETE FROM pending_anchor WHERE seq=?", [seq])?;
            db.execute("DELETE FROM custody WHERE seq=?", [seq])?;
        }
        None => {
            db.execute(
                "DELETE FROM custody WHERE seq=?
                    AND reason='pending' AND EXISTS(SELECT 1
                    FROM operation WHERE seq=? AND phase NOT IN ( 'queued', 'held', 'unknown',
                    'dispatching'))",
                params![seq, seq],
            )?;
        }
    }
    Ok(())
}

fn record_rejection(db: &Connection, seq: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO delivered
                    SELECT o.target,o.source,p.anchor
                    FROM pending_anchor p JOIN operation o USING(seq)
                    WHERE p.seq=? AND o.target IS NOT NULL
                    AND o.phase IN ('confirmed','settled')",
        [seq],
    )?;
    Ok(())
}

/// Change segment boundaries in the same transaction as the routing decision.
/// A repeated decision must not append the same open segment twice.
pub(super) fn align_segments(
    db: &Connection,
    root: &str,
    active: &str,
    operation: Option<i64>,
    source_model: Option<&str>,
) -> rusqlite::Result<()> {
    let open: Option<(String, u64, Option<String>)> = db
        .query_row(
            "SELECT thread,first,model FROM segment WHERE root=? AND last IS NULL",
            [root],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let evidence = segment_evidence(operation, db, root)?;
    let forward = evidence
        .as_ref()
        .filter(|e| e.target.as_deref() == Some(active));
    let next_model = forward.map(|e| e.model.as_str());
    if let Some((id, _, model)) = &open
        && id == active
        && (next_model.is_none() || model.as_deref() == next_model)
    {
        return Ok(());
    }
    if let Some((old, from, _)) = open {
        let boundary = forward
            .filter(|e| e.source == old)
            .and_then(|e| e.source_end)
            .unwrap_or(from)
            .max(from);
        db.execute(
            "UPDATE segment SET last=? WHERE root=? AND last IS NULL",
            params![boundary, root],
        )?;
    } else if let Some(SegmentEvidence {
        source,
        source_end: Some(end),
        ..
    }) = forward
        && (source != active || *end > 0)
    {
        db.execute(
            "INSERT INTO segment(root,thread,first,last,model,created) VALUES(?,?,0,?,?,?)",
            params![root, source, end, source_model, crate::now()],
        )?;
    }
    let resume = previous_segment(db, root, active)?;
    let first = forward.and_then(|e| e.target_start).unwrap_or(resume.0);
    let model = next_model.or(resume.1.as_deref());
    db.execute(
        "INSERT INTO segment(root,thread,first,model,created) VALUES(?,?,?,?,?)",
        params![root, active, first, model, crate::now()],
    )?;
    Ok(())
}

fn previous_segment(
    db: &Connection,
    root: &str,
    active: &str,
) -> rusqlite::Result<(u64, Option<String>)> {
    db.query_row(
        "SELECT last,model FROM segment WHERE root=? AND thread=? AND last IS NOT NULL ORDER BY seq DESC LIMIT 1",
        params![root,active],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional().map(Option::unwrap_or_default)
}

struct SegmentEvidence {
    source: String,
    target: Option<String>,
    model: String,
    source_end: Option<u64>,
    target_start: Option<u64>,
}

fn segment_evidence(
    operation: Option<i64>,
    db: &Connection,
    root: &str,
) -> rusqlite::Result<Option<SegmentEvidence>> {
    let Some(seq) = operation else {
        return Ok(None);
    };
    db.query_row(
        "SELECT o.source,o.target,o.model,e.source_end,e.first FROM operation o
            LEFT JOIN evidence e USING(seq) WHERE seq=?1 AND o.root=?2",
        params![seq, root],
        |row| {
            Ok(SegmentEvidence {
                source: row.get(0)?,
                target: row.get(1)?,
                model: row.get(2)?,
                source_end: row.get(3)?,
                target_start: row.get(4)?,
            })
        },
    )
    .optional()
}

pub(super) fn align_resolved(db: &Connection, seq: i64) -> rusqlite::Result<()> {
    let (root, active, target): (String, String, Option<String>) = db.query_row(
        "SELECT r.root,r.active,o.target FROM operation o JOIN route r USING(root) WHERE o.seq=?",
        [seq],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if target.as_deref() == Some(&active) {
        promote_target(db, seq, &active)?;
        remember_prefix(db, seq, &active)?;
    }
    align_segments(db, &root, &active, Some(seq), None)
}

pub(super) fn reconcile_received(db: &Connection, seq: i64) -> rusqlite::Result<()> {
    let changed = db.execute(
        "UPDATE route SET active=(SELECT target FROM operation WHERE seq=?1),
        revision=revision+1 WHERE root=(SELECT root FROM operation WHERE seq=?1) AND EXISTS(
        SELECT 1 FROM operation o JOIN evidence e USING(seq)
        JOIN member m ON m.thread=o.target AND m.root=o.root
        WHERE o.seq=?1 AND o.phase='unknown' AND o.root=route.root
        AND route.active=o.source AND route.revision=e.original_revision
        AND e.checked=0 AND NOT EXISTS(SELECT 1 FROM operation newer
            WHERE newer.root=o.root AND newer.seq>o.seq))",
        [seq],
    )?;
    if changed == 1 {
        align_resolved(db, seq)?;
    }
    Ok(())
}

pub(super) fn require_route_choice(db: &Connection, root: &str) -> Result<()> {
    if db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM route_hold WHERE root=?)",
            [root],
            |r| r.get::<_, bool>(0),
        )
        .map_err(internal)?
    {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Rejected delivery. Open Usage on the desktop to choose a member.",
        ));
    }
    Ok(())
}

pub(super) fn reconcile_proof(
    db: &Connection,
    thread: &str,
    turn: &str,
    ordinal: u64,
    hash: &str,
) -> rusqlite::Result<()> {
    let proof = db
        .query_row(
            "SELECT o.seq,o.root,o.source,e.original_revision,e.checked
                FROM evidence e JOIN operation o USING(seq)
                WHERE e.target=?1 AND e.first<=?2
                AND e.body_hash=?3 AND o.phase IN ('unknown','superseded')
                AND NOT EXISTS (SELECT 1 FROM operation later
                WHERE later.target=?1 AND later.seq>o.seq)
                ORDER BY o.seq DESC LIMIT 1",
            params![thread, ordinal, hash],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((seq, root, source, revision, checked)) = proof else {
        return Ok(());
    };
    if db.execute(
        "INSERT OR IGNORE INTO attribution(seq, thread, turn, source) VALUES(?, ?, ?,
            'lateNativeProof')",
        params![seq, thread, turn],
    )? == 0
    {
        return Ok(());
    }
    db.execute(
        "UPDATE operation SET phase='confirmed',reserved=0 WHERE seq=?",
        [seq],
    )?;
    db.execute("DELETE FROM awaiting WHERE seq=?", [seq])?;
    db.execute("DELETE FROM custody WHERE seq=?", [seq])?;
    if !checked {
        let changed = db.execute(
            "UPDATE route SET active=?, revision=revision+1
                WHERE root=? AND active=? AND revision=?",
            params![thread, root, source, revision],
        )?;
        if changed == 1 {
            align_resolved(db, seq)?;
        }
    }
    Ok(())
}

pub(super) fn select_survivor(db: &Connection, thread: &str, expected: &str) -> Result<()> {
    let changed = db
        .execute(
            "UPDATE route SET active=?1, revision=revision+1
                      WHERE active=?2 AND root=(SELECT root
                      FROM member WHERE thread=?1) AND NOT EXISTS(SELECT 1
                      FROM operation o WHERE o.root=route.root
                      AND phase IN ('dispatching', 'unknown'))",
            params![thread, expected],
        )
        .map_err(internal)?;
    if changed != 1 {
        return Err(busy());
    }

    let root: String = db
        .query_row("SELECT root FROM member WHERE thread=?", [thread], |r| {
            r.get(0)
        })
        .map_err(internal)?;
    align_segments(db, &root, thread, None, None).map_err(internal)?;
    Ok(())
}

pub(crate) fn proven_rejection(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::BadRequest
            | ErrorCode::Busy
            | ErrorCode::NotResumable
            | ErrorCode::AgentUnavailable
    )
}

pub(super) fn ensure_idle(s: &ThreadOpenResult) -> Result<()> {
    check_idle(&s.thread, !s.queue.is_empty())
}

pub(super) fn idle_summary(owner: &crate::sessions::Thread) -> Result<arco_proto::ThreadSummary> {
    let header = owner.header();
    check_idle(&header.thread, header.queued)?;
    Ok(header.thread)
}

fn check_idle(thread: &arco_proto::ThreadSummary, queued: bool) -> Result<()> {
    if !thread.resumable
        || queued
        || matches!(
            thread.status,
            ThreadStatus::Running | ThreadStatus::AwaitingInput
        )
    {
        return Err(busy());
    }
    Ok(())
}
