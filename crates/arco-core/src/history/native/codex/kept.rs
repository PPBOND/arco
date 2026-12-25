//! What the index read last of the conversations that Codex is writing. Codex keeps every one as a
//! table of items and stamps each with the line of the rollout that changed it last. The JSON of
//! an item with an older stamp is not read again. That is most of the table, above all where a
//! conversation has pictures.

use std::{collections::VecDeque, sync::Mutex};

use rusqlite::{params, types::Value as Column};

use super::*;
use crate::{
    history::batch_size::{ITEM_BYTES, item_bytes},
    links::shell_reference,
};

/// Files of the conversations in progress at one time, and what their items take together.
const FOLLOWED: usize = 16;
const BYTES: usize = 32 * 1024 * 1024;

/// The conversations read last, newest first.
#[derive(Default)]
pub(super) struct KeptItems(Mutex<VecDeque<Kept>>);

struct Kept {
    store: PathBuf,
    span: Span,
    version: Version,
    rows: Vec<KeptRow>,
    bytes: usize,
}

struct KeptRow {
    /// All that the item was made of, with the length of its JSON for the text.
    facts: Vec<Column>,
    item: Option<ItemDraft>,
}

/// Which state of the file the items show.
struct Version {
    /// Another one for every change of an item.
    revision: String,
    offset: i64,
    /// The first line that the items do not show yet.
    next: i64,
    /// The line that changed an item last.
    latest: i64,
}

impl KeptItems {
    /// Reads the items of a file for the index, each with its line. All that is read of a
    /// conversation has to come from one moment.
    pub fn read(&self, conn: &Connection, store: &Path, span: &Span) -> Result<Vec<Placed>> {
        let Some(version) = Version::read(conn, &span.file) else {
            return read_span(conn, store.parent(), span, Payload::Index);
        };
        let known = self.take(store, span);
        let mut kept = Kept {
            store: store.to_owned(),
            span: span.clone(),
            version,
            rows: Vec::new(),
            bytes: 0,
        };
        // A first scan visits every conversation once. Only one that comes again is followed.
        let Some(known) = known else {
            self.keep(kept);
            return read_span(conn, store.parent(), span, Payload::Index);
        };
        let rows = if kept.version.continues(&known.version) {
            known.rows
        } else {
            Vec::new()
        };
        kept.rows = match read_rows(conn, span, known.version.next, rows)? {
            Some(rows) => rows,
            None => read_rows(conn, span, 0, Vec::new())?.unwrap_or_default(),
        };
        kept.bytes = kept.rows.iter().map(KeptRow::bytes).sum();
        let items = kept.rows.iter();
        let items = items.filter_map(|row| Some((row.ordinal(), row.item.clone()?)));
        let items = items.collect();
        self.keep(kept);
        Ok(items)
    }

    fn take(&self, store: &Path, span: &Span) -> Option<Kept> {
        let mut all = self.0.lock().unwrap();
        let at = all
            .iter()
            .position(|kept| kept.span.is(span) && kept.store == store)?;
        all.remove(at)
    }

    fn keep(&self, kept: Kept) {
        let mut all = self.0.lock().unwrap();
        all.push_front(kept);
        let mut bytes = 0;
        let fitting = all.iter().take(FOLLOWED).take_while(|kept| {
            bytes += kept.bytes;
            bytes <= BYTES
        });
        let fitting = fitting.count();
        all.truncate(fitting);
    }
}

/// Reads the rows, and of those that no line from `next` on has changed only the facts. Nothing
/// comes back if one of these is not where it was among the `known` ones.
fn read_rows(
    conn: &Connection,
    span: &Span,
    next: i64,
    known: Vec<KeptRow>,
) -> Result<Option<Vec<KeptRow>>> {
    let mut statement = select_items(conn, Payload::ChangedSince)?;
    let last = known.last().map_or(-1, KeptRow::ordinal);
    let range = params![span.file, span.first, span.end, next, last];
    let mut rows = statement.query(range).map_err(internal)?;
    let mut known = known.into_iter();
    let mut read = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let before = known.next();
        let left_out = row.get_ref(0).map_err(internal)? == rusqlite::types::ValueRef::Null;
        read.push(if left_out {
            let Some(same) = before.filter(|before| before.is(row)) else {
                return Ok(None);
            };
            same
        } else {
            KeptRow::read(row)?
        });
    }
    Ok(Some(read))
}

impl KeptRow {
    fn read(row: &Row<'_>) -> Result<Self> {
        let facts = 1..row.as_ref().column_count();
        let facts = facts.map(|at| row.get(at)).collect::<rusqlite::Result<_>>();
        Ok(Self {
            facts: facts.map_err(internal)?,
            item: projection_item(row, false)?.map(brief),
        })
    }

    fn is(&self, row: &Row<'_>) -> bool {
        let mut facts = self.facts.iter().zip(1..);
        facts.all(|(fact, at)| row.get_ref(at).is_ok_and(|now| now == fact.into()))
    }

    fn ordinal(&self) -> i64 {
        match self.facts[3] {
            Column::Integer(ordinal) => ordinal,
            _ => -1,
        }
    }

    fn bytes(&self) -> usize {
        let facts = self.facts.iter().map(|fact| match fact {
            Column::Text(text) => text.len(),
            _ => 0,
        });
        ITEM_BYTES + facts.sum::<usize>() + self.item.as_ref().map_or(0, item_bytes)
    }
}

impl Version {
    /// An older Codex reads on in a rollout without a new revision, and does not stamp its items.
    fn read(conn: &Connection, file: &str) -> Option<Self> {
        conn.query_row(
            "SELECT items_revision, next_rollout_byte_offset, next_rollout_ordinal,
                    (SELECT max(updated_at_ordinal) FROM thread_items WHERE thread_id=?1)
             FROM thread_history_projection_state
             WHERE thread_id=?1 AND length(items_revision)=32
               AND items_revision_byte_offset=next_rollout_byte_offset
               AND (SELECT count(*) FROM pragma_table_info('thread_items')
                    WHERE name IN ('item_id','item_type','updated_at_ordinal'))=3",
            [file],
            |row| {
                Ok(Self {
                    revision: row.get(0)?,
                    offset: row.get(1)?,
                    next: row.get(2)?,
                    latest: row.get(3)?,
                })
            },
        )
        .ok()
    }

    /// Whether every item that changed since `before` has a stamp that says so.
    fn continues(&self, before: &Self) -> bool {
        self.offset >= before.offset
            && self.next >= before.next
            && self.latest < self.next
            && (self.revision == before.revision
                || self.offset > before.offset && self.latest >= before.next)
    }
}

/// What the index reads of an item: the text of a message, and the commands and agents that can
/// have started other sessions.
pub(super) fn brief(mut item: ItemDraft) -> ItemDraft {
    match &mut item.kind {
        ItemKind::UserMessage { content, .. } => {
            for block in content {
                if let ContentBlock::Image { data, .. } = block {
                    *data = None;
                }
            }
        }
        ItemKind::Reasoning { text, .. } => *text = String::new(),
        ItemKind::ToolCall(tool) => {
            let starts_sessions = matches!(tool.kind, ToolKind::Execute | ToolKind::Agent);
            if !starts_sessions && shell_reference(tool).is_none() {
                (tool.input, tool.output) = (None, None);
                (tool.content, tool.locations) = (Vec::new(), Vec::new());
            }
            tool.content
                .retain(|part| !matches!(part, ToolContent::Image { .. }));
        }
        _ => {}
    }
    item
}
