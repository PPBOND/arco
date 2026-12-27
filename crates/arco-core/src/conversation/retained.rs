use super::{
    Arc, BTreeMap, Connection, OptionalExtension, Result, Section, ThreadOpenResult, ThreadSummary,
    anchor, digest, extract, internal, params,
};

// Snapshot identity is independent of the current account's display label.
// Only a bounded redacted projection is shared between preview and admission.
pub(super) struct RetainedProjection {
    pub(super) scope: String,
    pub(super) body: Vec<u8>,
}
pub(super) fn source_scope(thread: &ThreadSummary, account: Option<&str>) -> Result<String> {
    digest((
        "retained-v2",
        &thread.id,
        &thread.cwd,
        &thread.agent_id,
        account,
    ))
}

pub(super) fn same_source(db: &Connection, id: &str, scope: &str) -> Result<bool> {
    db.prepare_cached("SELECT EXISTS(SELECT 1 FROM source_identity WHERE thread=? AND scope=?)")
        .map_err(internal)?
        .query_row(params![id, scope], |row| row.get(0))
        .map_err(internal)
}

/// `scoped_history` reads no more than this either.
const LONGEST_PROJECTION: usize = 1024 * 1024;

pub(super) fn prepare_history(
    snapshot: &ThreadOpenResult,
    account: Option<&str>,
) -> Result<Option<Arc<RetainedProjection>>> {
    if crate::history::is_codex(&snapshot.thread.agent_id) || snapshot.items.is_empty() {
        return Ok(None);
    }
    let (rows, mut notes) = extract(snapshot, 1024 * 1024, &Default::default())?;
    let mut left = 384 * 1024usize;
    let mut saved = Vec::new();
    for row in rows {
        let Some(room) =
            left.checked_sub(row.text.len() + row.source.len() + row.evidence.len() + 128)
        else {
            notes.push("Extraction window".into());
            break;
        };
        left = room;
        saved.push(row);
    }
    let scope = source_scope(&snapshot.thread, account)?;
    loop {
        notes.sort();
        notes.dedup();
        let rev = digest((&scope, snapshot.seq, &saved, &notes))?;
        let body = serde_json::to_vec(&(snapshot.seq, rev, &saved, &notes)).map_err(internal)?;
        if body.len() <= LONGEST_PROJECTION || saved.is_empty() {
            return Ok(Some(Arc::new(RetainedProjection { scope, body })));
        }
        // Escaped text can be several times as long. The oldest rows are the last.
        saved.truncate(saved.len() / 2);
        notes.push("Extraction window".into());
    }
}

pub(super) fn save_history(
    db: &Connection,
    id: &str,
    projection: &RetainedProjection,
) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO handoff_history(thread,scope,body) VALUES(?,?,?)",
        params![id, projection.scope, projection.body],
    )
    .map_err(internal)?;
    Ok(())
}

#[cfg(test)]
pub(super) fn capture_history(db: &Connection, snapshot: &ThreadOpenResult) -> Result<()> {
    if let Some(v) = prepare_history(snapshot, None)? {
        save_history(db, &snapshot.thread.id, &v)?;
    }
    Ok(())
}

pub(super) type RetainedHistory = (Vec<Section>, Vec<String>);
pub(super) fn scoped_history(
    db: &Connection,
    thread: &ThreadSummary,
    account: Option<&str>,
) -> Result<Option<RetainedHistory>> {
    let scope = source_scope(thread, account)?;
    let body: Option<Vec<u8>> = db
        .prepare_cached(
            "SELECT body FROM handoff_history WHERE thread=? AND scope=? AND length(body)<=1048576",
        )
        .map_err(internal)?
        .query_row(params![thread.id, scope], |row| row.get(0))
        .optional()
        .map_err(internal)?;
    let Some(body) = body else { return Ok(None) };
    let (seq, rev, rows, notes): (u64, String, Vec<Section>, Vec<String>) =
        serde_json::from_slice(&body).map_err(internal)?;
    if digest((&scope, seq, &rows, &notes))? != rev {
        return Ok(None);
    }
    Ok(Some((rows, notes)))
}

#[cfg(test)]
pub(super) fn retained_history(
    db: &Connection,
    thread: &ThreadSummary,
) -> Result<Option<RetainedHistory>> {
    scoped_history(db, thread, None)
}

pub(super) fn approved_anchors(
    snapshot: &ThreadOpenResult,
    sections: &[Section],
    text: &str,
) -> Result<Vec<String>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    // A repeated quote cannot prove which occurrence survived an edit.
    let rendered: Vec<_> = sections.iter().map(render_section).collect();
    let mut counts = BTreeMap::new();
    for line in &rendered {
        *counts.entry(line.as_str()).or_insert(0usize) += 1;
    }
    let mut quoted = BTreeMap::new();
    for line in text.split_inclusive('\n') {
        *quoted.entry(line).or_insert(0usize) += 1;
    }
    sections
        .iter()
        .zip(&rendered)
        .filter(|(_, line)| quoted.get(line.as_str()) == counts.get(line.as_str()))
        .map(|(s, _)| match &s.excerpt_key {
            Some(key) => Ok(key.clone()),
            None => anchor(snapshot, s),
        })
        .collect()
}

pub(super) fn render_section(s: &Section) -> String {
    let mut line = serde_json::to_string(&[&s.source, &s.kind, &s.text]).expect("string array");
    line.push('\n');
    line
}
#[cfg(test)]
pub(super) fn handoff(
    snapshot: &ThreadOpenResult,
    cursor: Option<u64>,
    budget: u64,
) -> (String, bool) {
    let (sections, omitted) = extract(snapshot, budget, &Default::default()).unwrap();
    (
        sections
            .iter()
            .filter(|s| cursor.is_none_or(|n| s.ordinal > n))
            .map(render_section)
            .collect(),
        !omitted.is_empty(),
    )
}
