use super::{
    Connection, IndexedMessage, OptionalExtension, Result, TITLE_PREVIEW_CHARS, internal, params,
    tokenize, tokenize_into,
};

pub(super) fn message_range(conn: &Connection, id: &str) -> Result<Option<(i64, i64)>> {
    conn.query_row(
        "SELECT first_message, last_message FROM threads WHERE id=?1",
        [id],
        |row| {
            Ok(row
                .get::<_, Option<i64>>(0)?
                .zip(row.get::<_, Option<i64>>(1)?))
        },
    )
    .optional()
    .map(Option::flatten)
    .map_err(internal)
}

pub(super) fn delete_message_range(conn: &Connection, (first, last): (i64, i64)) -> Result<()> {
    conn.execute(
        "DELETE FROM messages WHERE rowid BETWEEN ?1 AND ?2",
        [first, last],
    )
    .map_err(internal)?;
    conn.execute(
        "DELETE FROM message_items WHERE row_id BETWEEN ?1 AND ?2",
        [first, last],
    )
    .map_err(internal)?;
    Ok(())
}

/// Deletes a thread's title and message rows; runs before its `threads` row goes.
pub(super) fn delete_thread_messages(conn: &Connection, id: &str) -> Result<()> {
    clear_live_messages(conn, id)?;
    if let Some(range) = message_range(conn, id)? {
        delete_message_range(conn, range)?;
    }
    conn.execute(
        "DELETE FROM search_titles WHERE rowid=(SELECT -rowid FROM threads WHERE id=?1)",
        [id],
    )
    .map_err(internal)?;
    conn.execute(
        "DELETE FROM messages WHERE rowid=(SELECT -rowid FROM threads WHERE id=?1)",
        [id],
    )
    .map_err(internal)?;
    Ok(())
}

pub(super) fn last_message_id(conn: &Connection) -> Result<i64> {
    conn.query_row(
        "SELECT max(0, coalesce((SELECT max(rowid) FROM messages),0),
                coalesce((SELECT max(row_id) FROM message_items),0))",
        [],
        |row| row.get(0),
    )
    .map_err(internal)
}

pub(super) fn replace_messages(
    conn: &Connection,
    id: &str,
    messages: &[IndexedMessage],
) -> Result<()> {
    clear_live_messages(conn, id)?;
    if let Some(range) = message_range(conn, id)? {
        delete_message_range(conn, range)?;
    }
    let last = last_message_id(conn)?;
    let mut insert_message = conn
        .prepare_cached("INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,?3)")
        .map_err(internal)?;
    let mut insert_item = conn
        .prepare_cached("INSERT INTO message_items(row_id,item) VALUES (?1,?2)")
        .map_err(internal)?;
    let mut text = String::new();
    let mut row_id = last;
    for message in messages {
        row_id += 1;
        tokenize_into(&message.text, &mut text);
        arco_agent_api::blocking::check()?;
        insert_message
            .execute(params![row_id, id, text])
            .map_err(internal)?;
        insert_item
            .execute(params![row_id, message.item_id])
            .map_err(internal)?;
    }
    let range = (row_id > last).then_some((last + 1, row_id));
    conn.execute(
        "UPDATE threads SET first_message=?2, last_message=?3 WHERE id=?1",
        params![id, range.map(|range| range.0), range.map(|range| range.1)],
    )
    .map_err(internal)?;
    Ok(())
}

pub(super) fn patch_messages(
    conn: &Connection,
    id: &str,
    delta: &crate::live_index::Delta,
) -> Result<()> {
    let durable = message_range(conn, id)?;
    if delta.replace {
        clear_live_messages(conn, id)?;
        if let Some(range) = durable {
            delete_message_range(conn, range)?;
        }
    } else if let Some((first, last)) = durable {
        // A partially loaded timeline must preserve the unread prefix.
        conn.execute(
            "INSERT INTO live_messages SELECT row_id,?1,item FROM message_items
             WHERE row_id BETWEEN ?2 AND ?3",
            params![id, first, last],
        )
        .map_err(internal)?;
    }
    if let Some(prompt) = &delta.prompt {
        conn.execute(
            "UPDATE threads SET prompt=CASE WHEN ?3 THEN coalesce(prompt,?2) ELSE ?2 END WHERE id=?1",
            params![id, prompt, delta.partial],
        ).map_err(internal)?;
    }
    if delta.seed || durable.is_some() {
        conn.execute(
            "UPDATE threads SET first_message=NULL,last_message=NULL,indexed=NULL WHERE id=?1",
            [id],
        )
        .map_err(internal)?;
    } else {
        conn.execute(
            "UPDATE threads SET indexed=NULL WHERE id=?1 AND indexed IS NOT NULL",
            [id],
        )
        .map_err(internal)?;
    }
    write_message_delta(conn, delta, id)
}

fn write_message_delta(
    conn: &Connection,
    delta: &crate::live_index::Delta,
    id: &str,
) -> Result<()> {
    let mut encoded = String::new();
    let mut row = last_message_id(conn)?;
    for message in &delta.messages {
        arco_agent_api::blocking::check()?;
        if !delta.replace {
            for sql in [
                "DELETE FROM messages WHERE rowid IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
                "DELETE FROM message_items WHERE row_id IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
                "DELETE FROM live_messages WHERE thread=?1 AND item=?2",
            ] {
                conn.prepare_cached(sql)
                    .map_err(internal)?
                    .execute(params![id, message.item_id])
                    .map_err(internal)?;
            }
        }
        if message.text.trim().is_empty() {
            continue;
        }
        tokenize_into(&message.text, &mut encoded);
        row += 1;
        conn.prepare_cached("INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![row, id, encoded])
            .map_err(internal)?;
        conn.prepare_cached("INSERT INTO message_items(row_id,item) VALUES (?1,?2)")
            .map_err(internal)?
            .execute(params![row, message.item_id])
            .map_err(internal)?;
        conn.prepare_cached("INSERT INTO live_messages VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![row, id, message.item_id])
            .map_err(internal)?;
    }
    Ok(())
}

pub(super) fn clear_live_messages(conn: &Connection, id: &str) -> Result<()> {
    for sql in [
        "DELETE FROM messages WHERE rowid IN (SELECT row_id FROM live_messages WHERE thread=?1)",
        "DELETE FROM message_items WHERE row_id IN (SELECT row_id FROM live_messages WHERE thread=?1)",
        "DELETE FROM live_messages WHERE thread=?1",
    ] {
        conn.prepare_cached(sql)
            .map_err(internal)?
            .execute([id])
            .map_err(internal)?;
    }
    Ok(())
}

pub(super) fn set_title(conn: &Connection, id: &str, title: &str) -> Result<()> {
    let row: i64 = conn
        .query_row("SELECT -rowid FROM threads WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .map_err(internal)?;
    let title = tokenize(title);
    let old: Option<String> = conn
        .query_row("SELECT title FROM messages WHERE rowid=?1", [row], |row| {
            row.get(0)
        })
        .optional()
        .map_err(internal)?;
    if old.as_ref() != Some(&title) {
        conn.execute(
            "INSERT OR REPLACE INTO search_titles(rowid,title) VALUES (?1,substr(?2,1,?3))",
            params![row, title, TITLE_PREVIEW_CHARS],
        )
        .map_err(internal)?;
        conn.execute(
            "INSERT OR REPLACE INTO messages(rowid,thread,title) VALUES (?1,?2,?3)",
            params![row, id, title],
        )
        .map_err(internal)?;
    }
    Ok(())
}
