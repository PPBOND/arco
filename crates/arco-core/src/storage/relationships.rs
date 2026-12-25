use super::{
    Call, Connection, HashSet, OptionalExtension, Relinks, Result, ThreadSummary, Transaction,
    collect, decode, internal, json, links, params, parent,
};

/// The `calls` and `call_sessions` rows one parent's projection stores, in a stable order.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct CallRows {
    pub(super) calls: Vec<(String, Option<String>, String)>,
    pub(super) sessions: Vec<(String, String)>,
}

pub(super) fn call_rows(
    calls: &[Call],
    old: &[(String, Option<String>, String)],
) -> Result<CallRows> {
    let mut rows = CallRows {
        calls: Vec::new(),
        sessions: Vec::new(),
    };
    for call in calls {
        arco_agent_api::blocking::check()?;
        // A replay without timestamps, or one after the processes exited, can recover the
        // original observation only for the same provider call, command and workspace.
        let mut restored;
        let previous_row = || {
            let target = call.targets.first().map_or("", String::as_str);
            let key = format!("{target}:{}", call.id);
            old.binary_search_by(|row| row.0.cmp(&key))
        };
        let call = if (call.start.is_none() || (call.launch && call.processes.is_empty()))
            && let Ok(at) = previous_row()
            && let Ok(previous) = serde_json::from_str::<Call>(&old[at].2)
        {
            restored = call.clone();
            restored.restore_launch(previous);
            &restored
        } else {
            call
        };
        let evidence = json(call)?;
        let targets = call.targets.iter().map(|target| Some(target.as_str()));
        for target in call
            .targets
            .is_empty()
            .then_some(None)
            .into_iter()
            .chain(targets)
        {
            let prefix = target.unwrap_or_default();
            let key = format!("{prefix}:{}", call.id);
            rows.sessions.extend(
                call.ids
                    .iter()
                    .filter_map(|child| match child.split_once(':') {
                        Some((agent, _)) => (agent == prefix).then(|| (child.clone(), key.clone())),
                        None => Some((format!("{prefix}:{child}"), key.clone())),
                    }),
            );
            rows.calls
                .push((key, target.map(str::to_owned), evidence.clone()));
        }
    }
    rows.calls.sort();
    rows.sessions.sort();
    rows.sessions.dedup();
    Ok(rows)
}

pub(super) fn stored_call_rows(conn: &Connection, parent: &str) -> Result<CallRows> {
    let mut calls = conn
        .prepare_cached("SELECT call, target, evidence FROM calls WHERE parent=?1")
        .map_err(internal)?;
    let mut calls = collect(&mut calls, [parent], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    let mut sessions = conn
        .prepare_cached("SELECT child, call FROM call_sessions WHERE parent=?1")
        .map_err(internal)?;
    let mut sessions = collect(&mut sessions, [parent], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    calls.sort();
    sessions.sort();
    Ok(CallRows { calls, sessions })
}

// Visit the old and new evidence of one call. An ambiguous link can become
// unique when a call disappears, so looking up already linked children alone
// would leave missing links. The predicates mirror links::score.
pub(super) const CALL_DEPENDENTS: &str = "
    SELECT t.id FROM json_each(?2,'$.ids') entry CROSS JOIN threads t
        WHERE ':' || lower(substr(t.id,instr(t.id,':')+1)) = ':' || lower(entry.value)
           OR t.id=entry.value
    UNION SELECT id FROM threads WHERE hint=?1
    UNION SELECT id FROM threads WHERE agent=?3 AND source IN ('exec','unknown')
        AND summary->>'createdAt' >= coalesce((?2->>'start') - 999, -9223372036854775808)
        AND (mark GLOB 'seconds:*' OR coalesce(summary->>'createdAt' >= ?2->>'start', 1))
    UNION SELECT id FROM threads WHERE agent=?3 AND source IN ('exec','unknown')
        AND summary->>'createdAt' IS NULL
    UNION SELECT id FROM threads WHERE ?3 IS NULL AND ?2->>'launch'
        AND source IN ('exec','unknown')
        AND summary->>'createdAt' BETWEEN (?2->>'start') - 999 AND (?2->>'start') + ?4
        AND (mark GLOB 'seconds:*' OR summary->>'createdAt' >= ?2->>'start')
    UNION SELECT t.id FROM json_each(?2,'$.processes') p CROSS JOIN threads t
        WHERE ?3 IS NULL AND t.agent=p.value->>0 AND t.source='cli'
        AND t.summary->>'createdAt' BETWEEN ?2->>'start' AND (?2->>'start') + ?4";

// Both projections are sorted. Consume equal rows together without copying their evidence.
fn difference<T: Ord>(old: Vec<T>, new: Vec<T>) -> (Vec<T>, Vec<T>) {
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    let (mut old, mut new) = (old.into_iter().peekable(), new.into_iter().peekable());
    while let (Some(a), Some(b)) = (old.peek(), new.peek()) {
        match a.cmp(b) {
            std::cmp::Ordering::Less => removed.push(old.next().unwrap()),
            std::cmp::Ordering::Greater => added.push(new.next().unwrap()),
            std::cmp::Ordering::Equal => {
                old.next();
                new.next();
            }
        }
    }
    removed.extend(old);
    added.extend(new);
    (removed, added)
}

#[cfg(test)]
thread_local! {
    pub(super) static FULL_CALLS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn reconcile_calls(
    conn: &Connection,
    id: &str,
    calls: &[Call],
    relinks: &mut Relinks,
) -> Result<()> {
    let old = stored_call_rows(conn, id)?;
    let new = call_rows(calls, &old.calls)?;
    // An unchanged history leaves every link as it was. A file that a call fed to a child is read
    // again when that child is linked, because doing it for every parent slows a rebuild down.
    if old == new {
        return Ok(());
    }
    #[cfg(test)]
    if FULL_CALLS.get() {
        relinks.pending.extend(dependents(conn, id)?);
        conn.execute("DELETE FROM calls WHERE parent=?1", [id])
            .map_err(internal)?;
        conn.execute("DELETE FROM call_sessions WHERE parent=?1", [id])
            .map_err(internal)?;
        insert_rows(conn, id, new)?;
        relinks.pending.extend(dependents(conn, id)?);
        relinks.written.get_mut(id).unwrap().2 = true;
        return Ok(());
    }
    let (removed, added) = difference(old.calls, new.calls);
    let (lost, gained) = difference(old.sessions, new.sessions);
    // A bulk replacement is cheaper with one range query per side. Include orphan
    // session rows from earlier versions even if their evidence didn't change.
    let broad = removed.len() + added.len() > 16
        || lost
            .iter()
            .any(|(_, key)| !removed.iter().any(|row| &row.0 == key))
        || gained
            .iter()
            .any(|(_, key)| !added.iter().any(|row| &row.0 == key));
    if broad {
        relinks.pending.extend(dependents(conn, id)?);
    } else {
        affected_calls(conn, id, removed.iter().chain(&added), relinks)?;
    }
    for (child, key) in lost {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("DELETE FROM call_sessions WHERE child=?1 AND parent=?2 AND call=?3")
            .map_err(internal)?
            .execute(params![child, id, key])
            .map_err(internal)?;
    }
    for (key, ..) in removed {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("DELETE FROM calls WHERE parent=?1 AND call=?2")
            .map_err(internal)?
            .execute(params![id, key])
            .map_err(internal)?;
    }
    insert_rows(
        conn,
        id,
        CallRows {
            calls: added,
            sessions: gained,
        },
    )?;
    if broad {
        relinks.pending.extend(dependents(conn, id)?);
        relinks.written.get_mut(id).unwrap().2 = true;
    }
    Ok(())
}

fn affected_calls<'a>(
    conn: &Connection,
    id: &str,
    rows: impl Iterator<Item = &'a (String, Option<String>, String)>,
    relinks: &mut Relinks,
) -> Result<()> {
    let mut children = conn.prepare_cached(CALL_DEPENDENTS).map_err(internal)?;
    for (_, target, evidence) in rows {
        arco_agent_api::blocking::check()?;
        relinks.pending.extend(collect(
            &mut children,
            params![id, evidence, target, links::LAUNCH_WINDOW],
            |row| row.get::<_, String>(0),
        )?);
    }
    Ok(())
}

pub(super) fn patch_calls(
    conn: &Connection,
    id: &str,
    delta: &crate::live_index::Delta,
    relinks: &mut Relinks,
) -> Result<()> {
    if delta.replace {
        return reconcile_calls(conn, id, &delta.calls, relinks);
    }
    let old = {
        let mut lookup = conn
            .prepare_cached(
                "SELECT call,target,evidence FROM calls WHERE parent=?1 AND evidence->>'id'=?2",
            )
            .map_err(internal)?;
        let mut rows = Vec::new();
        for call in &delta.call_ids {
            rows.extend(collect(&mut lookup, params![id, call], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?);
        }
        rows.sort();
        rows
    };
    let new = call_rows(&delta.calls, &old)?;
    if old == new.calls {
        return Ok(());
    }
    affected_calls(conn, id, old.iter().chain(&new.calls), relinks)?;
    patch_call_rows(old, conn, id, new)
}

fn patch_call_rows(
    old: Vec<(String, Option<String>, String)>,
    conn: &Connection,
    id: &str,
    new: crate::storage::relationships::CallRows,
) -> Result<()> {
    for (key, ..) in old {
        arco_agent_api::blocking::check()?;
        for sql in [
            "DELETE FROM call_sessions WHERE parent=?1 AND call=?2",
            "DELETE FROM calls WHERE parent=?1 AND call=?2",
        ] {
            conn.prepare_cached(sql)
                .map_err(internal)?
                .execute(params![id, key])
                .map_err(internal)?;
        }
    }
    insert_rows(conn, id, new)
}

fn insert_rows(conn: &Connection, id: &str, new: CallRows) -> Result<()> {
    for (key, target, evidence) in new.calls {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("INSERT INTO calls VALUES (?1,?2,?3,?4)")
            .map_err(internal)?
            .execute(params![id, key, target, evidence])
            .map_err(internal)?;
    }
    for (child, key) in new.sessions {
        arco_agent_api::blocking::check()?;
        conn.prepare_cached("INSERT INTO call_sessions VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![child, id, key])
            .map_err(internal)?;
    }
    Ok(())
}

/// Threads whose link may change when the calls of thread `?1` change. A call never links a
/// child created before the call started, so a target's children start at its earliest call
/// (a call without a start counts as 0). The launch window is walked from the parent's calls,
/// so each call is one `threads_created` range lookup. Calls that kept processes also reach the
/// interactive sessions of those agents.
pub(super) const DEPENDENTS: &str = "SELECT child FROM links WHERE parent=?1 UNION
    SELECT id FROM threads WHERE hint=?1 UNION
    SELECT child FROM call_sessions WHERE parent=?1 UNION
    SELECT t.id FROM threads t JOIN call_sessions s
      ON s.child=':' || lower(substr(t.id,instr(t.id,':')+1))
      WHERE s.parent=?1 AND s.child LIKE ':%' UNION
    SELECT t.id FROM (SELECT target, min(coalesce(evidence->>'start', 0)) AS start
        FROM calls WHERE parent=?1 AND target IS NOT NULL GROUP BY target) c
      JOIN threads t ON t.agent=c.target WHERE t.source IN ('exec','unknown')
      AND coalesce(t.summary->>'createdAt' >= c.start - iif(t.mark GLOB 'seconds:*',999,0), 1) UNION
    SELECT t.id FROM calls c CROSS JOIN threads t
      WHERE c.parent=?1 AND c.target IS NULL AND c.evidence->>'launch'
      AND t.source IN ('exec','unknown')
      AND t.summary->>'createdAt' BETWEEN (c.evidence->>'start') - 999
      AND c.evidence->>'start' + ?2
      AND (t.mark GLOB 'seconds:*' OR t.summary->>'createdAt' >= c.evidence->>'start') UNION
    SELECT t.id FROM calls c CROSS JOIN json_each(c.evidence,'$.processes') p CROSS JOIN threads t
      WHERE c.parent=?1 AND c.target IS NULL AND t.agent=p.value->>0 AND t.source='cli'
      AND t.summary->>'createdAt' BETWEEN c.evidence->>'start' AND c.evidence->>'start' + ?2";

/// Calls that may have launched thread `?1`: aimed at its agent (`?2`), at its hinted parent
/// (`?3`), naming its untyped id (`?4`), or starting at most `?6` ms before it was created
/// (`?5`). One indexed lookup per kind; a single OR made SQLite visit every untargeted call and
/// parse its evidence for each relinked child.
pub(super) const LINK_CANDIDATES: &str = "SELECT DISTINCT c.parent,c.evidence FROM (
      SELECT rowid FROM calls WHERE target=?2
      UNION SELECT rowid FROM calls WHERE target IS NOT NULL AND parent=?3
      UNION SELECT c.rowid FROM call_sessions s
        JOIN calls c ON c.parent=s.parent AND c.call=s.call
        WHERE s.child=?4 AND c.target IS NULL
      UNION SELECT rowid FROM calls WHERE target IS NULL AND evidence->>'launch'
        AND evidence->>'start' BETWEEN ?5 - ?6 AND ?5 + 999
    ) m JOIN calls c ON c.rowid=m.rowid JOIN threads p ON p.id=c.parent
    WHERE c.parent<>?1";

pub(super) fn dependents(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(DEPENDENTS).map_err(internal)?;
    collect(&mut stmt, params![id, links::LAUNCH_WINDOW], |row| {
        row.get(0)
    })
}

pub(super) fn relink(
    tx: &Transaction<'_>,
    id: &str,
    changed: &mut HashSet<String>,
    workspace_reads: bool,
) -> rusqlite::Result<()> {
    let Some(candidate) = read_candidate(tx, id)? else {
        return Ok(());
    };
    let old = parent(tx, id)?;
    let matching = find_parent(tx, id, &candidate, workspace_reads, old.as_ref())?;
    let matching = match matching {
        Some(link) if creates_cycle(tx, id, &link.thread_id)? => None,
        other => other,
    };
    if old != matching {
        changed.insert(id.into());
        changed.extend(old.map(|link| link.thread_id));
        if let Some(link) = matching {
            let data = serde_json::to_string(&link)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            tx.execute(
                "INSERT OR REPLACE INTO links VALUES (?1,?2,?3)",
                params![id, link.thread_id, data],
            )?;
            changed.insert(link.thread_id);
        } else {
            tx.execute("DELETE FROM links WHERE child=?1", [id])?;
        }
    }
    Ok(())
}

fn read_candidate(tx: &Transaction<'_>, id: &str) -> rusqlite::Result<Option<Candidate>> {
    tx.query_row(
        "SELECT t.summary,h.id,t.prompt,t.internal,coalesce(t.mark GLOB 'seconds:*',0) FROM threads t
             LEFT JOIN threads h ON h.id=t.hint AND h.id<>t.id WHERE t.id=?1",
        [id],
        |row| {
            let mut summary = decode::<ThreadSummary>(row, 0)?;
            summary.internal = row.get(3)?;
            Ok(Candidate {
                summary,
                hint: row.get(1)?,
                prompt: row.get(2)?,
                seconds: row.get(4)?,
            })
        },
    )
    .optional()
}

struct Candidate {
    seconds: bool,
    summary: ThreadSummary,
    hint: Option<String>,
    prompt: Option<String>,
}

fn find_parent(
    tx: &Transaction<'_>,
    id: &str,
    candidate: &Candidate,
    workspace_reads: bool,
    previous: Option<&super::ThreadParent>,
) -> rusqlite::Result<Option<super::ThreadParent>> {
    let summary = &candidate.summary;
    let hint = candidate.hint.as_deref();
    let prompt = candidate.prompt.as_deref();
    if let Some(parent) = summary.parent.as_ref().filter(|p| p.delegated) {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
            [&parent.thread_id],
            |row| row.get(0),
        )?;
        return Ok(exists.then(|| parent.clone()));
    }
    let untyped = format!(":{}", summary.native_id.to_ascii_lowercase());
    let known_exact: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM call_sessions WHERE child IN (?1,?2))",
        params![id, untyped],
        |row| row.get(0),
    )?;
    let matching = if known_exact
        || hint.is_some()
        || links::eligible(summary)
        || links::may_be_scripted(summary)
    {
        let mut stmt = tx.prepare_cached(LINK_CANDIDATES)?;
        let calls = stmt.query_map(
            params![
                id,
                summary.agent_id,
                hint,
                untyped,
                summary.created_at,
                links::LAUNCH_WINDOW
            ],
            |row| Ok((row.get::<_, String>(0)?, decode::<Call>(row, 1)?)),
        )?;
        let mut best = links::Matcher::new(summary, hint, prompt);
        for call in calls {
            let (parent, mut call) = call?;
            // A seconds-only creation is an interval. Intersect its first
            // second with the launch, without weakening exact timestamps.
            if candidate.seconds
                && let (Some(created), Some(start)) = (summary.created_at, call.start)
                && start > created
                && start.saturating_sub(created) < 1000
            {
                call.start = Some(created);
            }
            // Failed post-processing must not orphan the task. Never infer
            // a new relationship from a script first seen as failed.
            if call.retained_only
                && !previous.is_some_and(|link| {
                    link.thread_id == parent && link.call_id.as_ref() == Some(&call.id)
                })
            {
                continue;
            }
            best.consider_with_workspace_reads(parent, &call, workspace_reads);
        }
        best.finish()
    } else {
        None
    };
    Ok(matching)
}

fn creates_cycle(tx: &Transaction<'_>, id: &str, parent_id: &str) -> rusqlite::Result<bool> {
    let mut ancestor = Some(parent_id.to_owned());
    let mut visited = HashSet::from([id.to_owned()]);
    while let Some(next) = ancestor {
        if visited.contains(&next) {
            return Ok(true);
        }
        ancestor = parent(tx, &next)?.map(|link| link.thread_id);
        visited.insert(next);
    }
    Ok(false)
}
