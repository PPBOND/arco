use super::{
    CATALOG_STUB, CATALOG_SUMMARY, Connection, EFFECTIVE_ARCHIVED, Filter, Index, JOIN,
    OptionalExtension, ProjectActivity, Result, SUMMARY, StoredThreadOptions,
    StoredThreadOptionsValue, ThreadSummary, collect, get, get_summary, internal, json, params,
    row_summary,
};

#[cfg(feature = "acp")]
use super::{HashSet, cancellable_transaction};

/// A workflow step session has its run as parent, recorded in its Arco overlay
/// (`crate::workflows::parent_id` writes the same `workflow:` prefix).
const EFFECTIVE_PARENT: &str = "coalesce(l.parent, 'workflow:' || (o.value->>'$.workflow.run'))";
// The overlay is the compact JSON of `State::listed_threads`, which has only the fields that the
// queries of the index read. Keep the original query plan (no extra JSON extraction per row) on
// ordinary catalogues.
fn workflow_filter(overlays: &str) -> &'static str {
    if memchr::memmem::find(overlays.as_bytes(), br#""workflow":{"#).is_some() {
        " AND o.value->>'$.workflow.run' IS NULL"
    } else {
        ""
    }
}

impl Index {
    pub fn get(&self, id: &str) -> Result<Option<ThreadSummary>> {
        get(&self.0.lock().unwrap(), id)
    }

    /// Durable summary for a thread without an in-memory session.
    pub fn get_catalog(&self, id: &str) -> Result<Option<ThreadSummary>> {
        get_summary(&self.foreground(), id, CATALOG_SUMMARY)
    }

    pub fn lookup_catalog(&self, ids: &[String]) -> Result<Vec<ThreadSummary>> {
        let visible = self.visible_history();
        let conn = self.foreground();
        let mut stmt = conn
            .prepare_cached(&format!(
                "SELECT {CATALOG_SUMMARY} FROM {JOIN}
             WHERE t.id IN (SELECT value FROM json_each(?1)) AND {visible}
             ORDER BY t.updated DESC, t.id"
            ))
            .map_err(internal)?;
        collect(&mut stmt, [json(&ids)?], row_summary)
    }

    /// Follow the same links as the sidebar, including collapsed and archived
    /// branches. UNION visits a thread once even if roots overlap or links cycle.
    pub(crate) fn descendants(&self, roots: &[&str], overlays: &str) -> Result<Vec<ThreadSummary>> {
        let visible = self.visible_history();
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached(&format!(
                "WITH RECURSIVE roots(id) AS (SELECT value FROM json_each(?1)),
             family(id) AS (
                SELECT id FROM roots
                UNION
                SELECT t.id FROM family f JOIN links edge ON edge.parent=f.id
                 JOIN threads t ON t.id=edge.child
                 WHERE {visible} AND t.id NOT IN
                    (SELECT key FROM json_each(?2) WHERE value->>'deleted')
             )
             SELECT {SUMMARY} FROM {JOIN}
             WHERE t.id IN (SELECT id FROM family EXCEPT SELECT id FROM roots)"
            ))
            .map_err(internal)?;
        collect(&mut stmt, params![json(&roots)?, overlays], row_summary)
    }

    pub(crate) fn forget_cli_options(&self, agent: &str) -> Result<()> {
        // A profile's thread IDs are prefixed by its exact agent ID and a colon.
        self.0
            .lock()
            .unwrap()
            .execute(
                "DELETE FROM thread_options WHERE thread >= ?1 AND thread < ?2",
                params![format!("{agent}:"), format!("{agent};")],
            )
            .map_err(internal)?;
        Ok(())
    }

    /// The options a thread's live session last reported, shown while no agent runs for it.
    pub(crate) fn thread_options(&self, id: &str) -> Result<Option<StoredThreadOptions>> {
        let conn = self.foreground();
        let data: Option<String> = conn
            .query_row(
                "SELECT options FROM thread_options WHERE thread=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(internal)?;
        Ok(data.and_then(|data| {
            match serde_json::from_str::<StoredThreadOptionsValue>(&data).ok()? {
                StoredThreadOptionsValue::Versioned(options) => Some(options),
                StoredThreadOptionsValue::Unversioned(options) => Some(StoredThreadOptions {
                    version: None,
                    options,
                }),
            }
        }))
    }

    /// Records the options a thread's session reported. An empty list is kept: the agent said it
    /// has no options, which must not fall back to an older cached set.
    pub(crate) fn set_thread_options(
        &self,
        id: &str,
        version: Option<String>,
        options: &[arco_proto::ConfigOption],
    ) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO thread_options(thread,options) VALUES (?1,?2)
                 ON CONFLICT(thread) DO UPDATE SET options=excluded.options
                 WHERE options<>excluded.options",
                params![
                    id,
                    json(&StoredThreadOptions {
                        version,
                        options: options.to_vec()
                    })?
                ],
            )
            .map_err(internal)?;
        Ok(())
    }

    /// Same root scope as the unfiltered, non-archived desktop thread list.
    /// Count IDs only when the desktop explicitly requests coverage.
    pub(crate) fn root_coverage(
        &self,
        overlays: &str,
        members: &std::collections::HashSet<String>,
    ) -> Result<(u64, u64)> {
        let visible = self.visible_history();
        let conn = self.foreground();
        let workflow = workflow_filter(overlays);
        let mut query = conn
            .prepare_cached(&format!(
                "WITH overlay AS MATERIALIZED (SELECT key,value FROM json_each(?1))
             SELECT t.id FROM {JOIN} LEFT JOIN overlay o ON o.key=t.id
             WHERE l.parent IS NULL{workflow} AND t.internal=0 AND {visible}
               AND NOT ({CATALOG_STUB}) AND NOT ({EFFECTIVE_ARCHIVED})
               AND NOT coalesce(o.value->>'deleted',0)"
            ))
            .map_err(internal)?;
        let mut rows = query.query([overlays]).map_err(internal)?;
        let (mut managed, mut visible) = (0, 0);
        while let Some(row) = rows.next().map_err(internal)? {
            visible += 1;
            if members.contains(&row.get::<_, String>(0).map_err(internal)?) {
                managed += 1;
            }
        }
        Ok((managed, visible))
    }

    pub(super) fn projects_query(&self, overlays: &str) -> String {
        let workflow = workflow_filter(overlays);
        let visible = self.visible_history();
        format!(
            "WITH overlay AS MATERIALIZED (SELECT key, value FROM json_each(?1)),
                project_threads AS (
                SELECT t.cwd, t.updated, l.child IS NULL{workflow} AND t.internal=0
                    AND NOT ({EFFECTIVE_ARCHIVED}) AS root
                FROM threads t LEFT JOIN links l ON l.child=t.id
                LEFT JOIN overlay o ON o.key=t.id
                WHERE t.cwd IS NOT NULL AND {visible}
                  AND NOT coalesce(o.value->>'deleted', 0)
            )
            SELECT cwd, count(*), max(updated), count(*) FILTER (WHERE root),
                   max(updated) FILTER (WHERE root) FROM project_threads GROUP BY cwd",
        )
    }

    pub fn projects(&self, overlays: &str) -> Result<Vec<ProjectActivity>> {
        let query = self.projects_query(overlays);
        let conn = self.foreground();
        let mut stmt = conn.prepare_cached(&query).map_err(internal)?;
        collect(&mut stmt, [overlays], |row| {
            Ok(ProjectActivity {
                path: row.get(0)?,
                thread_count: row.get(1)?,
                last_activity_at: row.get(2)?,
                root_thread_count: row.get(3)?,
                last_root_activity_at: row.get(4)?,
            })
        })
    }

    /// Shortens the summaries that older versions stored with a whole message as the title and the
    /// preview. The agent's own listing writes a row again only once its session changes. Returns
    /// whether more of them may remain.
    pub fn shorten_summaries(&self) -> Result<bool> {
        const ROWS: usize = 64;
        self.batch(|tx| {
            let changed = tx
                .execute(
                    "UPDATE threads SET summary=json_set(summary,
                        '$.title', substr(summary->>'title',1,?1),
                        '$.preview', substr(summary->>'preview',1,?2))
                     WHERE rowid IN (SELECT rowid FROM threads WHERE octet_length(summary) > ?1
                        AND (length(summary->>'title') > ?1 OR length(summary->>'preview') > ?2)
                        LIMIT ?3)",
                    params![
                        arco_agent_api::SessionRecord::TITLE_CHARS,
                        arco_agent_api::SessionRecord::PREVIEW_CHARS,
                        ROWS
                    ],
                )
                .map_err(internal)?;
            Ok(changed == ROWS)
        })
    }

    /// Lists stored summaries from the foreground reader, so a page never waits for indexing.
    /// The reader cannot see this run's `attached` states; callers overlay live actors instead.
    pub fn list(
        &self,
        filter: &Filter<'_>,
        limit: usize,
        overlays: &str,
    ) -> Result<Vec<ThreadSummary>> {
        let conn = self.foreground();
        self.list_with(&conn, CATALOG_SUMMARY, filter, limit, overlays)
    }

    /// Like [`Self::list`], with the live, running and failure states recorded in this run's
    /// `attached` table. A bulk change such as archiving a project must skip sessions that are
    /// still working even when no actor is resident, so it reads them on the writer.
    pub fn list_attached(
        &self,
        filter: &Filter<'_>,
        limit: usize,
        overlays: &str,
    ) -> Result<Vec<ThreadSummary>> {
        let conn = self.0.lock().unwrap();
        self.list_with(&conn, SUMMARY, filter, limit, overlays)
    }

    fn list_with(
        &self,
        conn: &Connection,
        summary: &str,
        filter: &Filter<'_>,
        limit: usize,
        overlays: &str,
    ) -> Result<Vec<ThreadSummary>> {
        let visible = self.visible_history();
        let workflow = workflow_filter(overlays);
        let parent = if workflow.is_empty() {
            "l.parent"
        } else {
            EFFECTIVE_PARENT
        };
        let root = if workflow.is_empty() {
            "l.parent IS NULL"
        } else {
            "(l.parent IS NULL AND o.value->>'$.workflow.run' IS NULL)"
        };
        let mut stmt = conn.prepare_cached(&format!(
            "WITH f AS (SELECT ?1 AS v), overlay AS MATERIALIZED (SELECT key, value FROM json_each(?2))
             SELECT {summary} FROM {JOIN} CROSS JOIN f LEFT JOIN overlay o ON o.key=t.id
             WHERE (f.v->>'archived' OR NOT ({EFFECTIVE_ARCHIVED}))
               AND (f.v->>'cwd' IS NULL OR t.cwd=f.v->>'cwd')
               AND (f.v->>'agents' IS NULL OR t.agent IN (SELECT value FROM json_each(f.v,'$.agents')))
               AND (f.v->>'sources' IS NULL OR t.source IN (SELECT value FROM json_each(f.v,'$.sources')))
               AND (t.internal=0 OR f.v->>'include_internal' OR f.v->>'parent' IS NOT NULL
                    OR 'exec' IN (SELECT value FROM json_each(f.v,'$.sources')))
               AND {visible}
               AND NOT coalesce(o.value->>'deleted', 0)
               AND (NOT {CATALOG_STUB} OR f.v->>'include_internal')
               AND (CASE WHEN f.v->>'parent' IS NOT NULL THEN {parent}=f.v->>'parent'
                    ELSE f.v->>'children' OR {root} END)
               AND (f.v->>'cursor' IS NULL OR t.updated < f.v->>'$.cursor[0]'
                    OR (t.updated=f.v->>'$.cursor[0]' AND t.id>f.v->>'$.cursor[1]'))
             ORDER BY t.updated DESC, t.id LIMIT ?3"
        )).map_err(internal)?;
        collect(
            &mut stmt,
            params![json(filter)?, overlays, limit as i64],
            row_summary,
        )
    }

    #[cfg(feature = "acp")]
    pub fn sync_deepseek_archive(&self, archived: &HashSet<String>) -> Result<Vec<ThreadSummary>> {
        let mut conn = self.0.lock().unwrap();
        cancellable_transaction(&mut conn, |tx| {
            let rows = {
                let mut stmt = tx
                    .prepare_cached("SELECT id, archived FROM threads WHERE agent='deepseek'")
                    .map_err(internal)?;
                collect(&mut stmt, [], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                })?
            };
            let mut changed = Vec::new();
            for (id, was_archived) in rows {
                arco_agent_api::blocking::check()?;
                let is_archived = archived.contains(id.strip_prefix("deepseek:").unwrap_or(&id));
                if is_archived == was_archived {
                    continue;
                }
                tx.execute(
                "UPDATE threads SET archived=?2, summary=json_set(summary,'$.archived',json(?3)) WHERE id=?1",
                params![id, is_archived, if is_archived { "true" } else { "false" }],
            ).map_err(internal)?;
                if let Some(summary) = get(tx, &id)? {
                    changed.push(summary);
                }
            }
            Ok(changed)
        })
    }
}
