use super::{
    ARCHIVED_WEIGHT, CATALOG_STUB, CATALOG_SUMMARY, CachedHit, EFFECTIVE_ARCHIVED, Index,
    RECENCY_MS, Result, SUMMARY, SearchHit, SearchScope, ThreadSummary, internal, match_expression,
    params, row_summary, search_snippets, tokenize,
};

use rusqlite::Connection;

struct SearchRequest<'a> {
    query: &'a str,
    expression: &'a str,
    overlays: &'a str,
    limit: usize,
    scope: SearchScope<'a>,
    /// The index's list predicate when the search started.
    history: &'a str,
}

struct Ranking {
    hits: Vec<SearchHit>,
    ids: Vec<i64>,
    filtered: bool,
}

impl Index {
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        overlays: &str,
        scope: SearchScope<'_>,
        mut visible: impl FnMut(&ThreadSummary) -> bool,
    ) -> Result<Vec<SearchHit>> {
        let Some(expression) = match_expression(query) else {
            return Ok(Vec::new());
        };
        let reader = self
            .2
            .as_ref()
            .and_then(|readers| readers.search.connection());
        arco_agent_api::blocking::check()?;
        let guard = reader.unwrap_or(&self.0).lock().unwrap();
        arco_agent_api::blocking::check()?;
        // Ranking and excerpts must see the same WAL snapshot, even after the
        // ranking cursor reaches SQLITE_DONE and a writer reuses a row id.
        let conn = guard.unchecked_transaction().map_err(internal)?;
        let history = self.visible_history();
        let cache = self.search_cache(&conn, reader.is_some(), query, overlays, limit);
        // Rank once for scrolling. Only hydrate the requested prefix.
        let ranked = if scope.interactive && !scope.titles_only && cache.is_some() {
            limit.max(100)
        } else {
            limit
        };
        let request = SearchRequest {
            query,
            expression: &expression,
            overlays,
            limit,
            scope,
            history: &history,
        };
        if let Some((store, version)) = cache
            && let Some(page) =
                request.cached_page(&conn, &mut store.lock().unwrap(), version, &mut visible)?
        {
            return Ok(page);
        }
        let Ranking {
            mut hits,
            ids,
            filtered,
        } = request.rank(&conn, reader.is_some(), ranked, visible)?;
        // A filtered result is incomplete for clients with wider visibility.
        if !filtered && let Some((store, _)) = cache {
            store
                .lock()
                .unwrap()
                .remember(query, ranked, scope, &hits, &ids);
        }
        hits.truncate(limit);
        Ok(hits)
    }

    fn search_cache(
        &self,
        conn: &Connection,
        dedicated: bool,
        query: &str,
        overlays: &str,
        limit: usize,
    ) -> Option<(&std::sync::Mutex<super::SearchCache>, i64)> {
        // data_version is meaningful only on the same dedicated reader. Never
        // cache on the fallback writer (its own commits do not bump that value).
        if dedicated && overlays.len() <= 256 * 1024 && query.len() <= 1024 && limit <= 100 {
            self.2.as_ref().and_then(|r| {
                conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
                    .ok()
                    .map(|v| (&r.results, v))
            })
        } else {
            None
        }
    }
}
impl SearchRequest<'_> {
    fn cached_page(
        &self,
        conn: &Connection,
        results: &mut super::SearchCache,
        version: i64,
        mut visible: impl FnMut(&ThreadSummary) -> bool,
    ) -> Result<Option<Vec<SearchHit>>> {
        let Self {
            query,
            expression,
            overlays,
            limit,
            scope,
            history,
        } = *self;
        if let Some(hits) = results.lookup(version, overlays, history, query, limit, scope) {
            let count = limit.min(hits.len());
            let page = &mut hits[..count];
            if page.iter().all(|h| visible(&h.thread)) {
                let pending: Vec<_> = page
                    .iter()
                    .filter(|h| h.snippet.is_empty())
                    .map(|h| h.row_id)
                    .collect();
                if !pending.is_empty() {
                    let mut snippets =
                        search_snippets(conn, expression, &pending, scope.titles_only)?;
                    for hit in page.iter_mut().filter(|h| h.snippet.is_empty()) {
                        hit.snippet = snippets
                            .remove(&hit.row_id)
                            .ok_or_else(|| internal("Missing cached excerpt"))?;
                    }
                }
                return Ok(Some(page.iter().map(CachedHit::to_hit).collect()));
            }
        }
        Ok(None)
    }

    fn rank(
        &self,
        conn: &Connection,
        dedicated: bool,
        ranked: usize,
        visible: impl FnMut(&ThreadSummary) -> bool,
    ) -> Result<Ranking> {
        let Self {
            query,
            expression,
            overlays,
            limit,
            scope,
            history,
        } = *self;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64);
        let mut stmt = conn
            .prepare_cached(&Self::ranking_sql(dedicated, scope.titles_only, history))
            .map_err(internal)?;
        let rows = stmt
            .query(params![
                expression,
                overlays,
                scope.agent,
                scope.parent,
                now,
                scope.include_internal,
                tokenize(query.trim().trim_matches('"')).to_ascii_lowercase(),
                // Keep pulling until K visible rows when visibility is decided in Rust.
                if scope.post_filter { -1 } else { ranked as i64 }
            ])
            .map_err(internal)?;
        let mut ranking = Self::read_ranking(rows, ranked, visible)?;
        let page = &ranking.ids[..limit.min(ranking.ids.len())];
        let mut snippets = search_snippets(conn, expression, page, scope.titles_only)?;
        for (hit, id) in ranking.hits.iter_mut().zip(page) {
            hit.snippet = snippets
                .remove(id)
                .ok_or_else(|| internal("Missing search excerpt"))?;
        }
        Ok(ranking)
    }

    fn read_ranking(
        mut rows: rusqlite::Rows<'_>,
        ranked: usize,
        mut visible: impl FnMut(&ThreadSummary) -> bool,
    ) -> Result<Ranking> {
        let mut hits = Vec::new();
        let mut ids = Vec::new();
        let mut filtered = false;
        while hits.len() < ranked {
            let Some(row) = rows.next().map_err(internal)? else {
                break;
            };
            let thread = row_summary(row).map_err(internal)?;
            if visible(&thread) {
                ids.push(row.get(4).map_err(internal)?);
                hits.push(SearchHit {
                    thread,
                    item_id: row.get(5).map_err(internal)?,
                    snippet: String::new(),
                });
            } else {
                filtered = true;
            }
        }
        Ok(Ranking {
            hits,
            ids,
            filtered,
        })
    }

    fn candidates(titles_only: bool) -> &'static str {
        // A title is unique and has a negative rowid. One grouping pass keeps
        // its score and the best body hit. SQLite takes the bare row_id from
        // the sole min() aggregate. Use that same body for the snippet and jump.
        // Only inspect title text after reduction, never once per matching message.
        // Reading messages.thread would load the entire FTS content row for
        // every match, including multi-megabyte bodies. Resolve ownership from
        // the live map or the disjoint, indexed durable ranges instead.
        if titles_only {
            "best AS (
                SELECT -rowid AS owner, rowid AS row_id, NULL AS body_score, rowid AS title_id,
                       bm25(search_titles, 3.0) AS title_score
                FROM search_titles WHERE search_titles MATCH ?1
             )"
        } else {
            "hits AS MATERIALIZED (
                SELECT CASE WHEN messages.rowid<0 THEN -messages.rowid
                    ELSE coalesce((SELECT t.rowid FROM live_messages m JOIN threads t ON t.id=m.thread WHERE m.row_id=messages.rowid),
                        (SELECT rowid FROM threads WHERE last_message>=messages.rowid AND first_message<=messages.rowid
                         ORDER BY last_message LIMIT 1)) END AS owner,
                    messages.rowid AS row_id, bm25(messages, 0.0, 3.0, 1.0) AS score
                FROM messages WHERE messages MATCH ?1
             ), best AS (
                SELECT owner, row_id, min(score) FILTER (WHERE row_id>0) AS body_score,
                       sum(row_id) FILTER (WHERE row_id<0) AS title_id,
                       sum(score) FILTER (WHERE row_id<0) AS title_score
                FROM hits GROUP BY owner
             )"
        }
    }

    fn ranking_sql(dedicated: bool, titles_only: bool, history: &str) -> String {
        let candidates = Self::candidates(titles_only);
        let summary = if dedicated {
            // Core overlays the live status after the WAL read completes.
            CATALOG_SUMMARY
        } else {
            SUMMARY
        };
        format!(
            "WITH overlay AS MATERIALIZED (SELECT key, value FROM json_each(?2)), {candidates}
             SELECT {summary}, coalesce(targets.row_id,best.title_id), targets.item
             FROM best JOIN threads t ON t.rowid=best.owner
             LEFT JOIN message_items targets ON targets.row_id=best.row_id
             LEFT JOIN messages title_hit ON title_hit.rowid=best.title_id
             LEFT JOIN links l ON l.child=t.id
             LEFT JOIN overlay o ON o.key=t.id
             WHERE (?3 IS NULL OR t.agent=?3) AND (?4 IS NULL OR l.parent=?4)
             AND (?6 OR ((t.internal=0 OR ?4 IS NOT NULL) AND NOT {CATALOG_STUB}))
             AND {history}
             AND NOT coalesce(o.value->>'deleted', 0)
             ORDER BY CASE
                WHEN best.title_id IS NULL THEN 5
                WHEN trim(title_hit.title)=?7 COLLATE NOCASE THEN 0
                WHEN instr(lower(trim(title_hit.title)),?7)=1 THEN
                  CASE WHEN substr(trim(title_hit.title),length(?7)+1,1) GLOB '[A-Za-z0-9]' THEN 3 ELSE 1 END
                WHEN instr(lower(title_hit.title),?7)>1
                  AND substr(title_hit.title,instr(lower(title_hit.title),?7)-1,1) NOT GLOB '[A-Za-z0-9]'
                  AND substr(title_hit.title,instr(lower(title_hit.title),?7)+length(?7),1) NOT GLOB '[A-Za-z0-9]' THEN 2
                ELSE 4 END,
                coalesce(best.title_score,best.body_score) * (1.0 + {RECENCY_MS}.0 / ({RECENCY_MS}.0 + max(0, ?5 - t.updated)))
                 * (CASE WHEN {EFFECTIVE_ARCHIVED} THEN {ARCHIVED_WEIGHT} ELSE 1.0 END),
                 t.updated DESC, t.id LIMIT ?8"
        )
    }
}
