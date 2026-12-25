use super::{
    Connection, ContentBlock, ItemKind, Result, ThreadOpenResult, digest, internal, params,
};

// ACP may collapse adjacent text blocks in both a live echo and replay.
// A known text digest alone is not provenance. Match the native position and
// any correlated item and turn before hashing the candidate's first block.
#[derive(serde::Serialize, Clone)]
pub(super) struct PrefixProof {
    pub(super) ordinal: u64,
    pub(super) item: Option<String>,
    pub(super) turn: Option<String>,
    pub(super) bytes: usize,
    pub(super) hash: String,
}

pub(super) fn remember_prefix(db: &Connection, seq: i64, id: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO handoff_item(seq,thread,ordinal,turn)
        SELECT e.seq,?2,max(1,e.first),b.turn FROM evidence e JOIN operation o USING(seq)
        LEFT JOIN turn_binding b USING(seq)
        WHERE e.seq=?1 AND e.target=?2 AND o.handoff_hash IS NOT NULL AND o.handoff_bytes>0
        AND o.phase NOT IN ('rejected','cancelled')",
        params![seq, id],
    )?;
    Ok(())
}

pub(super) fn prior_prefixes(db: &Connection, id: &str) -> Result<Vec<PrefixProof>> {
    let mut q = db
        .prepare_cached(
            "SELECT h.ordinal,h.item,h.turn,o.handoff_bytes,o.handoff_hash
        FROM handoff_item h JOIN operation o USING(seq)
        WHERE h.thread=? AND o.phase NOT IN ('cancelled','rejected')
        ORDER BY h.ordinal DESC LIMIT 512",
        )
        .map_err(internal)?;
    let mut prefixes = q
        .query_map([id], |row| {
            Ok(PrefixProof {
                ordinal: row.get(0)?,
                item: row.get(1)?,
                turn: row.get(2)?,
                bytes: row.get(3)?,
                hash: row.get(4)?,
            })
        })
        .map_err(internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(internal)?;
    prefixes.reverse();
    Ok(prefixes)
}

pub(super) fn verified_prefix(
    text: &str,
    prefixes: &[PrefixProof],
    ordinal: u64,
    item: &str,
    turn: Option<&str>,
) -> Result<Option<usize>> {
    let start = prefixes.partition_point(|p| p.ordinal < ordinal);
    for p in prefixes[start..]
        .iter()
        .take_while(|p| p.ordinal == ordinal)
    {
        if p.item.as_deref().is_some_and(|i| i != item)
            || p.turn.as_deref().is_some_and(|t| Some(t) != turn)
        {
            continue;
        }
        if let Some(prefix) = text.get(..p.bytes)
            && digest(prefix)? == p.hash
        {
            return Ok(Some(p.bytes));
        }
    }
    Ok(None)
}

pub(super) fn strip_prior_handoffs(
    prefixes: &[PrefixProof],
    s: &mut ThreadOpenResult,
) -> Result<()> {
    if prefixes.is_empty() {
        return Ok(());
    }
    for item in &mut s.items {
        let ItemKind::UserMessage { content, .. } = &mut item.kind else {
            continue;
        };
        let Some(ContentBlock::Text { text }) = content.first_mut() else {
            continue;
        };
        if let Some(bytes) = verified_prefix(
            text,
            prefixes,
            item.ordinal,
            &item.id,
            item.turn_id.as_deref(),
        )? {
            text.drain(..bytes);
            if text.is_empty() {
                content.remove(0);
            }
        }
    }
    Ok(())
}
