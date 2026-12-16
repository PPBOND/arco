use super::{
    Connection, HashMap, OptionalExtension, Result, Row, Transaction, TransactionBehavior,
    internal, merge_adjacent_marks, params,
};

pub(super) fn search_snippets(
    conn: &Connection,
    expression: &str,
    ids: &[i64],
    titles: bool,
) -> Result<HashMap<i64, String>> {
    let snippets = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(snippets);
    }
    query_snippets(titles, ids, expression, conn, snippets)
}

fn query_snippets(
    titles: bool,
    ids: &[i64],
    expression: &str,
    conn: &Connection,
    mut snippets: HashMap<i64, String>,
) -> Result<HashMap<i64, String>> {
    arco_agent_api::blocking::check()?;
    let table = if titles { "search_titles" } else { "messages" };
    // Unary + is intentional. A plain rowid IN causes SQLite to restart
    // the prefix vocabulary scan once per result. For exact tokens and
    // very small pages, direct seeks avoid walking a long posting list.
    let batch = ids.len() > 2 && expression.contains("\"*");
    let filter = if batch {
        "+rowid IN (SELECT value FROM json_each(?2))"
    } else {
        "rowid=?2"
    };
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT rowid,snippet({table},-1,char(2),char(3),' … ',24)
         FROM {table} WHERE {table} MATCH ?1 AND {filter}"
        ))
        .map_err(internal)?;
    let mut add = |row: &Row<'_>| -> rusqlite::Result<()> {
        let snippet: String = row.get(1)?;
        snippets.insert(
            row.get(0)?,
            merge_adjacent_marks(&snippet.replace('\u{1}', ""))
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\u{2}', "<mark>")
                .replace('\u{3}', "</mark>"),
        );
        Ok(())
    };
    if batch {
        let mut rows = stmt
            .query(params![
                expression,
                serde_json::to_string(ids).map_err(internal)?
            ])
            .map_err(internal)?;
        while let Some(row) = rows.next().map_err(internal)? {
            add(row).map_err(internal)?;
        }
    } else {
        for id in ids {
            stmt.query_row(params![expression, id], &mut add)
                .map_err(internal)?;
        }
    }
    if snippets.len() != ids.len() {
        return Err(internal("Incomplete search excerpts"));
    }
    Ok(snippets)
}

pub(super) fn stored_history_usage(
    conn: &Connection,
    id: &str,
) -> Result<Option<arco_proto::ThreadUsage>> {
    conn.query_row(
        "SELECT usage FROM thread_usage WHERE thread=?1",
        [id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(internal)?
    .map(|value| serde_json::from_str(&value).map_err(internal))
    .transpose()
}

pub(super) fn cancellable_transaction<T>(
    conn: &mut Connection,
    work: impl FnOnce(&Transaction<'_>) -> Result<T>,
) -> Result<T> {
    arco_agent_api::blocking::check()?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    let result = work(&tx).and_then(|value| {
        arco_agent_api::blocking::check()?;
        tx.execute_batch("COMMIT").map_err(internal)?;
        Ok(value)
    });
    if tx.is_autocommit() {
        drop(tx);
    } else {
        // Cancellation must not interrupt the rollback that releases this connection.
        arco_agent_api::blocking::Cancellation::default()
            .scope(|| tx.rollback())
            .map_err(internal)?;
    }
    result
}
