use std::{
    collections::VecDeque,
    hash::{BuildHasher, RandomState},
    sync::Mutex,
};

use super::{
    Connection, HashMap, HashSet, IndexedMessage, OptionalExtension, Result, TITLE_PREVIEW_CHARS,
    internal, params, tokenize, tokenize_into,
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

/// The message rows `update_messages` last wrote for a few threads, as a digest of each item's
/// text. A transcript that keeps growing is then compared by hashing its items, without reading
/// and tokenizing every stored body inside the write transaction.
///
/// An entry describes the rows only while the thread's `indexed` mark and row IDs are the ones it
/// recorded. Every other writer of a thread's rows changes that mark (a live patch clears it, a
/// rollout tail or another projection sets its own), and every rewritten row gets a new ID. A
/// transaction that rolls back restores the previous mark, so its entry no longer matches.
#[derive(Default)]
pub(crate) struct MessageDigests {
    hasher: RandomState,
    recent: Mutex<VecDeque<(String, Digests)>>,
}

struct Digests {
    mark: String,
    /// Row ID and text digest by item.
    items: HashMap<String, (i64, u64)>,
}

/// Enough for the sessions being written at once; a long session has a few thousand items, and a
/// larger one is compared by its bodies instead of holding megabytes here.
const DIGEST_THREADS: usize = 8;
const DIGEST_ITEMS: usize = 64 * 1024;

impl MessageDigests {
    fn digest(&self, message: &IndexedMessage) -> u64 {
        self.hasher.hash_one((&message.item_id, &message.text))
    }

    /// Removes the entry of `id`, which the write about to start makes stale.
    fn take(&self, id: &str) -> Option<Digests> {
        let mut recent = self.recent.lock().unwrap();
        let position = recent.iter().position(|(thread, _)| thread == id)?;
        recent.remove(position).map(|(_, digests)| digests)
    }

    fn keep(&self, id: &str, mark: &str, rows: Vec<(String, i64)>, digests: HashMap<&str, u64>) {
        if rows.len() > DIGEST_ITEMS {
            return;
        }
        let mut items = HashMap::with_capacity(rows.len());
        for (item, row) in rows {
            let Some(&digest) = digests.get(item.as_str()) else {
                return;
            };
            items.insert(item, (row, digest));
        }
        let mut recent = self.recent.lock().unwrap();
        recent.retain(|(thread, _)| thread != id);
        recent.push_front((
            id.to_owned(),
            Digests {
                mark: mark.to_owned(),
                items,
            },
        ));
        let mut total = 0;
        let keep = recent
            .iter()
            .take(DIGEST_THREADS)
            .take_while(|(_, digests)| {
                total += digests.items.len();
                total <= DIGEST_ITEMS
            })
            .count();
        recent.truncate(keep);
    }
}

/// What a projection changes in the stored rows of a thread.
struct MessageDiff<'a> {
    changed: Vec<&'a IndexedMessage>,
    removed: Vec<String>,
    stored: usize,
}

/// Writes a complete projection by changing only the rows of items whose text changed, appeared
/// or went away. A transcript that grew by a few lines then updates a few search rows instead of
/// deleting and inserting every message. A projection where more than half of the rows change is
/// replaced whole, which also packs its rows into one range again.
///
/// `previous` is the thread's `indexed` mark before this write and `mark` the one written with
/// it; with both, the rows can be compared through `digests`.
pub(super) fn update_messages(
    conn: &Connection,
    id: &str,
    messages: &[IndexedMessage],
    (previous, mark): (Option<&str>, Option<&str>),
    digests: &MessageDigests,
) -> Result<()> {
    let cached = digests
        .take(id)
        .filter(|cached| previous == Some(cached.mark.as_str()));
    let mut fresh: HashMap<&str, u64> = HashMap::with_capacity(messages.len());
    for message in messages {
        arco_agent_api::blocking::check()?;
        if fresh
            .insert(&message.item_id, digests.digest(message))
            .is_some()
        {
            // An item indexed twice has no single row to compare.
            return replace_messages(conn, id, messages);
        }
    }
    let diff = match cached {
        Some(cached) => match compare_digests(conn, id, messages, &fresh, cached)? {
            Some(diff) => Some(diff),
            None => compare_bodies(conn, id, messages)?,
        },
        None => compare_bodies(conn, id, messages)?,
    };
    match diff {
        Some(diff) => apply_diff(conn, id, messages, diff)?,
        None => replace_messages(conn, id, messages)?,
    }
    if let Some(mark) = mark {
        digests.keep(id, mark, stored_items(conn, id)?, fresh);
    }
    Ok(())
}

/// Compares through the digests the last write recorded, or `None` when the stored rows are no
/// longer the ones it wrote.
fn compare_digests<'a>(
    conn: &Connection,
    id: &str,
    messages: &'a [IndexedMessage],
    fresh: &HashMap<&str, u64>,
    cached: Digests,
) -> Result<Option<MessageDiff<'a>>> {
    let stored = stored_items(conn, id)?;
    if stored.len() != cached.items.len()
        || stored
            .iter()
            .any(|(item, row)| cached.items.get(item).is_none_or(|(kept, _)| kept != row))
    {
        return Ok(None);
    }
    let changed = messages
        .iter()
        .filter(|message| {
            let item = message.item_id.as_str();
            cached.items.get(item).map(|(_, digest)| digest) != fresh.get(item)
        })
        .collect();
    let removed = cached
        .items
        .into_keys()
        .filter(|item| !fresh.contains_key(item.as_str()))
        .collect();
    Ok(Some(MessageDiff {
        changed,
        removed,
        stored: stored.len(),
    }))
}

/// Compares each stored body with the tokenized text, or `None` when an item has two rows.
fn compare_bodies<'a>(
    conn: &Connection,
    id: &str,
    messages: &'a [IndexedMessage],
) -> Result<Option<MessageDiff<'a>>> {
    let stored = stored_messages(conn, id)?;
    let mut old: HashMap<&str, &str> = HashMap::with_capacity(stored.len());
    for (item, body) in &stored {
        if old.insert(item, body).is_some() {
            return Ok(None);
        }
    }
    let mut text = String::new();
    let mut changed = Vec::new();
    for message in messages {
        arco_agent_api::blocking::check()?;
        tokenize_into(&message.text, &mut text);
        if old.get(message.item_id.as_str()) != Some(&text.as_str()) {
            changed.push(message);
        }
    }
    let fresh: HashSet<&str> = messages
        .iter()
        .map(|message| message.item_id.as_str())
        .collect();
    let removed = stored
        .iter()
        .map(|(item, _)| item)
        .filter(|item| !fresh.contains(item.as_str()))
        .cloned()
        .collect();
    Ok(Some(MessageDiff {
        changed,
        removed,
        stored: stored.len(),
    }))
}

fn apply_diff(
    conn: &Connection,
    id: &str,
    messages: &[IndexedMessage],
    MessageDiff {
        changed,
        removed,
        stored,
    }: MessageDiff<'_>,
) -> Result<()> {
    if stored == 0 {
        return replace_messages(conn, id, messages);
    }
    if changed.is_empty() && removed.is_empty() {
        return Ok(());
    }
    if 2 * (changed.len() + removed.len()) > stored.max(messages.len()) {
        return replace_messages(conn, id, messages);
    }
    let range = message_range(conn, id)?;
    if !changed.is_empty()
        && let Some((first, last)) = range
    {
        // New rows land after every existing one, outside the thread's range, so all its rows
        // belong to it through `live_messages` from now on.
        conn.execute(
            "INSERT OR IGNORE INTO live_messages SELECT row_id,?1,item FROM message_items
             WHERE row_id BETWEEN ?2 AND ?3",
            params![id, first, last],
        )
        .map_err(internal)?;
        conn.execute(
            "UPDATE threads SET first_message=NULL,last_message=NULL WHERE id=?1",
            [id],
        )
        .map_err(internal)?;
    }
    let gone = changed
        .iter()
        .map(|message| message.item_id.as_str())
        .chain(removed.iter().map(String::as_str));
    for item in gone {
        arco_agent_api::blocking::check()?;
        delete_live_item(conn, id, item)?;
        if changed.is_empty()
            && let Some((first, last)) = range
        {
            delete_range_item(conn, (first, last), item)?;
        }
    }
    if changed.is_empty() {
        // A range that kept a deleted last row could cover the next thread's new rows.
        conn.execute(
            "UPDATE threads SET
                first_message=(SELECT min(row_id) FROM message_items
                               WHERE row_id BETWEEN first_message AND last_message),
                last_message=(SELECT max(row_id) FROM message_items
                              WHERE row_id BETWEEN first_message AND last_message)
             WHERE id=?1 AND first_message IS NOT NULL",
            [id],
        )
        .map_err(internal)?;
        return Ok(());
    }
    let mut row = last_message_id(conn)?;
    let mut body = String::new();
    for message in changed {
        arco_agent_api::blocking::check()?;
        row += 1;
        tokenize_into(&message.text, &mut body);
        conn.prepare_cached("INSERT INTO messages(rowid,thread,body) VALUES (?1,?2,?3)")
            .map_err(internal)?
            .execute(params![row, id, body])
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

/// Each stored body row of a thread with its item: the rows of its range by row ID, then its
/// live rows through their thread index. Two queries, since an OR of both would scan every row.
fn stored_messages(conn: &Connection, id: &str) -> Result<Vec<(String, String)>> {
    let mut rows = Vec::new();
    let body = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        ))
    };
    if let Some((first, last)) = message_range(conn, id)? {
        let mut statement = conn
            .prepare_cached(
                "SELECT i.item, m.body FROM message_items i JOIN messages m ON m.rowid=i.row_id
                 WHERE i.row_id BETWEEN ?1 AND ?2",
            )
            .map_err(internal)?;
        for row in statement.query_map([first, last], body).map_err(internal)? {
            rows.push(row.map_err(internal)?);
        }
    }
    let mut statement = conn
        .prepare_cached(
            "SELECT l.item, m.body FROM live_messages l JOIN messages m ON m.rowid=l.row_id
             WHERE l.thread=?1",
        )
        .map_err(internal)?;
    for row in statement.query_map([id], body).map_err(internal)? {
        rows.push(row.map_err(internal)?);
    }
    Ok(rows)
}

/// Each stored row of a thread as its item and row ID, read the same two ways as
/// [`stored_messages`] without touching the bodies.
fn stored_items(conn: &Connection, id: &str) -> Result<Vec<(String, i64)>> {
    let mut rows = Vec::new();
    let item = |row: &rusqlite::Row<'_>| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?));
    if let Some((first, last)) = message_range(conn, id)? {
        let mut statement = conn
            .prepare_cached("SELECT item, row_id FROM message_items WHERE row_id BETWEEN ?1 AND ?2")
            .map_err(internal)?;
        for row in statement.query_map([first, last], item).map_err(internal)? {
            rows.push(row.map_err(internal)?);
        }
    }
    let mut statement = conn
        .prepare_cached("SELECT item, row_id FROM live_messages WHERE thread=?1")
        .map_err(internal)?;
    for row in statement.query_map([id], item).map_err(internal)? {
        rows.push(row.map_err(internal)?);
    }
    Ok(rows)
}

fn delete_range_item(conn: &Connection, (first, last): (i64, i64), item: &str) -> Result<()> {
    for sql in [
        "DELETE FROM messages WHERE rowid IN
            (SELECT row_id FROM message_items WHERE row_id BETWEEN ?1 AND ?2 AND item=?3)",
        "DELETE FROM message_items WHERE row_id BETWEEN ?1 AND ?2 AND item=?3",
    ] {
        conn.prepare_cached(sql)
            .map_err(internal)?
            .execute(params![first, last, item])
            .map_err(internal)?;
    }
    Ok(())
}

fn delete_live_item(conn: &Connection, id: &str, item: &str) -> Result<()> {
    for sql in [
        "DELETE FROM messages WHERE rowid IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
        "DELETE FROM message_items WHERE row_id IN (SELECT row_id FROM live_messages WHERE thread=?1 AND item=?2)",
        "DELETE FROM live_messages WHERE thread=?1 AND item=?2",
    ] {
        conn.prepare_cached(sql)
            .map_err(internal)?
            .execute(params![id, item])
            .map_err(internal)?;
    }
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
            delete_live_item(conn, id, &message.item_id)?;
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
