//! Where each item of a conversation stands, with the number that it has when all of them are read.
//! The ledger counts that way, and so does a client that pages back in a conversation that is not
//! open. With an outline a page reads its own items only. What they hold is never kept.

use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::*;
use arco_proto::rpc::ThreadFindResult;

/// Conversations that someone goes back in at one time, and what their outlines take together.
const FOLLOWED: usize = 8;
const BYTES: usize = 16 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(600);

/// The outlines used last, newest first.
#[derive(Default)]
pub(super) struct Outlines(Mutex<VecDeque<Kept>>);

struct Kept {
    root: PathBuf,
    spans: Vec<Span>,
    /// The state of the files and of the store that the outline shows.
    state: (String, String),
    /// When the state of the store was looked at. It is the same for as long as this is.
    moment: Option<Arc<()>>,
    used: Instant,
    outline: Arc<Outline>,
}

enum Outline {
    Store {
        /// The lines of all that Codex has prepared and of the rest, in order.
        lines: Vec<i64>,
        /// The first line of every item and the one with its last form, by their places in `lines`.
        items: Vec<(u32, u32)>,
        /// The end of the last turn, if only the file tells of it.
        end: Option<Box<ItemDraft>>,
    },
    /// Codex has prepared nothing, and the files tell all.
    Files(Vec<Made>),
}

impl Kept {
    /// Whether nobody wrote to the store since its state was looked at.
    fn is_of(&self, moment: Option<&Arc<()>>) -> bool {
        let kept = self.moment.as_ref();
        kept.zip(moment).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl Outlines {
    /// Lets go of what nobody has asked for in a while.
    pub fn expire(&self) {
        let mut all = self.0.lock().unwrap();
        all.retain(|kept| kept.used.elapsed() < IDLE);
    }

    fn take(&self, root: &Path, spans: &[Span]) -> Option<Kept> {
        let mut all = self.0.lock().unwrap();
        let same = |(a, b): (&Span, &Span)| a.is(b) && a.path == b.path;
        let at = all.iter().position(|kept| {
            kept.root == root
                && kept.spans.len() == spans.len()
                && kept.spans.iter().zip(spans).all(same)
        })?;
        all.remove(at)
    }

    fn keep(&self, kept: Kept) {
        let mut all = self.0.lock().unwrap();
        all.push_front(kept);
        let mut bytes = 0;
        let fitting = all.iter().take(FOLLOWED).take_while(|kept| {
            bytes += kept.outline.bytes();
            bytes <= BYTES
        });
        let fitting = fitting.count();
        all.truncate(fitting);
    }
}

/// The newest `limit` items before the number `before`.
#[derive(Clone, Copy)]
pub(crate) struct PageAt {
    pub before: u64,
    pub limit: usize,
    pub defer: bool,
    /// Whether the conversation is open. One of which Codex has prepared nothing opens as a whole.
    pub open: bool,
}

impl ProjectionCache {
    /// Reads a page with the numbers that its items have in a whole read. Nothing comes back if
    /// only that one tells. A `plain` conversation is no child of another.
    pub(in crate::history) fn numbered_page(
        &self,
        root: &Path,
        (id, plain): (&str, bool),
        files: &[PathBuf],
        store: &StoreCache,
        at: PageAt,
    ) -> Result<Option<ThreadItemsResult>> {
        // The ledger knows no children, and messages reach them in another way. An open one is
        // paged by its lines.
        if !plain && is_child(root, id, files, store)? {
            let place = (at.before, at.limit);
            return match at.open {
                true => self.page(root, (id, plain), files, store, place, at.defer),
                false => Ok(None),
            };
        }
        self.with_conversation(root, (id, plain), files, store, |conn, conversation| {
            conversation.page(conn, at)
        })
    }

    /// Searches an open conversation, whose pages `numbered_page` reads.
    pub(in crate::history) fn find_numbered(
        &self,
        root: &Path,
        (id, plain): (&str, bool),
        files: &[PathBuf],
        store: &StoreCache,
        query: &str,
    ) -> Result<Option<ThreadFindResult>> {
        let Some(mut found) = self.find(root, id, files, store, query)? else {
            return Ok(None);
        };
        if found.matches.is_empty() || !plain && is_child(root, id, files, store)? {
            return Ok(Some(found));
        }
        self.with_conversation(root, (id, plain), files, store, |conn, conversation| {
            let Some(outline) = conversation.outline(conn, true)? else {
                return Ok(None);
            };
            found.matches.retain_mut(|one| {
                let number = outline.number(one.ordinal);
                one.ordinal = number.unwrap_or_default();
                number.is_some()
            });
            Ok(Some(found))
        })
    }

    /// The number for a place that the ledger noted at the time `noted`, if it is that of a line.
    /// Pages of an open conversation went by lines once, and nothing in the ledger says so.
    pub(in crate::history) fn number_of_line(
        &self,
        root: &Path,
        (id, plain): (&str, bool),
        files: &[PathBuf],
        store: &StoreCache,
        (place, noted): (u64, i64),
    ) -> Result<Option<u64>> {
        if !plain && is_child(root, id, files, store)? {
            return Ok(None);
        }
        self.with_conversation(root, (id, plain), files, store, |conn, conversation| {
            conversation.number_of_line(conn, place, noted)
        })
    }

    fn with_conversation<T>(
        &self,
        root: &Path,
        (id, plain): (&str, bool),
        files: &[PathBuf],
        store: &StoreCache,
        run: impl FnOnce(Option<&Connection>, Conversation<'_>) -> Result<T>,
    ) -> Result<T> {
        let run = |conn: Option<&Connection>, moment: Option<Arc<()>>| {
            let whole = conn.filter(|_| plain);
            let whole = whole.and_then(|conn| store.lineage.whole(conn, id, files));
            let spans = whole.map_or_else(|| store.lineage.spans(root, id, files), Ok)?;
            let conversation = Conversation {
                root,
                id,
                spans: &spans,
                store,
                moment,
            };
            run(conn, conversation)
        };
        let Some(reader) = self.lease(root)? else {
            return run(None, None);
        };
        let result = reader.read(|conn| run(Some(conn), reader.moment()))?;
        self.give_back(reader);
        Ok(result)
    }
}

fn is_child(root: &Path, id: &str, files: &[PathBuf], store: &StoreCache) -> Result<bool> {
    let spans = store.lineage.spans(root, id, files)?;
    Ok(spans.iter().any(|span| span.of_child))
}

struct Conversation<'a> {
    root: &'a Path,
    id: &'a str,
    spans: &'a [Span],
    store: &'a StoreCache,
    /// Names the version of the store that the lease found, if there is one to rely on.
    moment: Option<Arc<()>>,
}

impl Conversation<'_> {
    fn page(&self, conn: Option<&Connection>, at: PageAt) -> Result<Option<ThreadItemsResult>> {
        // Codex can write between the look at an outline and that at the items.
        for _ in 0..2 {
            let Some(outline) = self.outline(conn, at.open)? else {
                return Ok(None);
            };
            let end = usize::try_from(at.before.saturating_sub(1)).unwrap_or(usize::MAX);
            let end = end.min(outline.len());
            let start = end.saturating_sub(at.limit);
            if let Some(items) = self.items(conn, &outline, start..end, at.defer)? {
                let numbers = start as u64 + 1..;
                let items = numbers.zip(items).map(|(ordinal, draft)| Item {
                    id: draft.id,
                    ordinal,
                    ts: draft.ts,
                    turn_id: draft.turn_id,
                    kind: draft.kind,
                });
                return Ok(Some(ThreadItemsResult {
                    seq: None,
                    items: items.collect(),
                    has_more: start > 0,
                }));
            }
            drop(self.store.outlines.take(self.root, self.spans));
        }
        Ok(None)
    }

    fn number_of_line(
        &self,
        conn: Option<&Connection>,
        place: u64,
        noted: i64,
    ) -> Result<Option<u64>> {
        let Some(outline) = self.outline(conn, true)? else {
            return Ok(None);
        };
        // It stands behind an item, whichever way that is counted.
        let Some(by_line) = place.checked_sub(1).and_then(|last| outline.number(last)) else {
            return Ok(None);
        };
        if by_line + 1 >= place.min(outline.len() as u64 + 1) {
            return Ok(None);
        }
        // Of what follows that line nothing was there yet if the place is one of a line, and at
        // least this item was if it is a number.
        let next = by_line as usize;
        let next = self.items(conn, &outline, next..next + 1, true)?;
        let next = next.and_then(|items| items.first()?.ts);
        Ok(next.filter(|ts| *ts > noted).map(|_| by_line + 1))
    }

    fn outline(&self, conn: Option<&Connection>, open: bool) -> Result<Option<Arc<Outline>>> {
        let files = files_state(self.spans);
        let kept = self.store.outlines.take(self.root, self.spans);
        let kept = kept.filter(|kept| Some(&kept.state.0) == files.as_ref());
        // Looking at the store counts all items and turns, which each page of a long conversation
        // would do again. The version is older than the look, so what is written in between shows
        // the next time.
        let prepared = match &kept {
            Some(kept) if kept.is_of(self.moment.as_ref()) => Some(kept.state.1.clone()),
            _ if files.is_none() => None,
            _ => prepared_state(conn, self.spans),
        };
        let state = files.zip(prepared);
        let kept = kept.filter(|kept| Some(&kept.state) == state.as_ref());
        let outline = match (kept, conn) {
            (Some(kept), _) => kept.outline,
            (None, conn) => {
                let prepared = conn.map(|conn| self.read_store(conn)).transpose()?;
                match prepared.flatten() {
                    Some(outline) => Arc::new(outline),
                    None if open => return Ok(None),
                    None => Arc::new(Outline::Files(find_items(self.spans, self.id)?)),
                }
            }
        };
        if let Some(state) = state {
            self.store.outlines.keep(Kept {
                root: self.root.to_owned(),
                spans: self.spans.to_vec(),
                state,
                moment: self.moment.clone(),
                used: Instant::now(),
                outline: outline.clone(),
            });
        }
        // Without a single item the core asks the agent.
        let tells = outline.len() > 0 && !(open && matches!(*outline, Outline::Files(_)));
        Ok(tells.then_some(outline))
    }

    /// Finds what `StoreCache::read_spans` reads and the core numbers.
    fn read_store(&self, conn: &Connection) -> Result<Option<Outline>> {
        let _moment = conn.unchecked_transaction().map_err(internal)?;
        if !tells_all(conn, self.spans)? {
            return Ok(None);
        }
        let mut lines = Vec::new();
        let mut items: Vec<(u32, u32)> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut any = false;
        let mut last_turn = None;
        for (at, span) in self.spans.iter().enumerate() {
            let mut part = prepared_items(conn, self.root, span)?;
            let rest = self.store.lineage.rest(conn, span)?;
            let more = rest.items.iter();
            part.extend(more.map(|item| (item.line, item.id.clone(), item.turn.clone())));
            any |= !part.is_empty();
            let range = (span.first, span.end);
            let ends = turn_ends(conn, span, range, &self.spans[at + 1..])?;
            part.extend(
                ends.into_iter()
                    .map(|(line, end)| (line, end.id, end.turn_id)),
            );
            part.sort_by_key(|(line, ..)| *line);
            for (line, id, turn) in part {
                let place = u32::try_from(lines.len()).map_err(internal)?;
                lines.push(line);
                last_turn = turn;
                // The later one of two items with the same name takes the place of the other.
                match places.get(&id) {
                    Some(item) => items[*item].1 = place,
                    None => {
                        places.insert(id, items.len());
                        items.push((place, place));
                    }
                }
            }
        }
        if !any && !self.spans.iter().all(|span| span.whole_items) {
            return Ok(None);
        }
        Ok(Some(Outline::Store {
            end: self.unprepared_end(last_turn.as_deref(), &places),
            lines,
            items,
        }))
    }

    /// The end of the last turn, which a whole read takes from the file where the store lacks it.
    fn unprepared_end(
        &self,
        turn: Option<&str>,
        known: &HashMap<String, usize>,
    ) -> Option<Box<ItemDraft>> {
        let turn = turn?;
        let end = ItemDraft::turn_end(turn, StopReason::EndTurn, None, None, None);
        if known.contains_key(&end.id) {
            return None;
        }
        let mut told = self.store.log(self.spans).ok()?.transcript(Some(turn));
        told.items.pop().map(Box::new)
    }

    /// Nothing comes back if the items do not stand where the outline says.
    fn items(
        &self,
        conn: Option<&Connection>,
        outline: &Outline,
        range: Range<usize>,
        defer: bool,
    ) -> Result<Option<Vec<ItemDraft>>> {
        let (lines, items, end) = match outline {
            Outline::Files(made) => {
                return read_made(self.spans, self.id, &made[range], defer).map(Some);
            }
            Outline::Store { lines, items, end } => (lines, items, end),
        };
        let Some(conn) = conn else {
            return Ok(None);
        };
        let wanted = &items[range.start.min(items.len())..range.end.min(items.len())];
        let read = |lines: &[i64]| -> Result<Option<Vec<ItemDraft>>> {
            let Some(last) = lines.last() else {
                return Ok(Some(Vec::new()));
            };
            let place = (u64::try_from(last + 2).map_err(internal)?, lines.len());
            let lineage = &self.store.lineage;
            let (page, _) = read_page(conn, Some(self.root), lineage, self.spans, place, defer)?;
            let same = page.items.len() == lines.len()
                && page
                    .items
                    .iter()
                    .zip(lines)
                    .all(|(item, line)| item.ordinal as i64 == line + 1);
            let drafts = page.items.into_iter().map(|item| ItemDraft {
                id: item.id,
                ts: item.ts,
                turn_id: item.turn_id,
                kind: item.kind,
            });
            Ok(same.then(|| drafts.collect()))
        };
        let place = |at: u32| at as usize;
        let first = wanted.first().map_or(0, |item| place(item.0));
        let last = wanted.last().map_or(0, |item| place(item.0) + 1);
        let Some(found) = read(&lines[first..last])? else {
            return Ok(None);
        };
        let mut found: Vec<_> = found.into_iter().map(Some).collect();
        let mut drafts = Vec::with_capacity(range.len());
        for (at, latest) in wanted {
            let draft = if at == latest {
                found[place(*at) - first].take()
            } else {
                let latest = place(*latest);
                read(&lines[latest..=latest])?.and_then(|mut one| one.pop())
            };
            let Some(draft) = draft else {
                return Ok(None);
            };
            drafts.push(draft);
        }
        if range.end > items.len() {
            drafts.extend(end.as_deref().cloned());
        }
        Ok(Some(drafts))
    }
}

impl Outline {
    fn len(&self) -> usize {
        match self {
            Self::Store { items, end, .. } => items.len() + usize::from(end.is_some()),
            Self::Files(made) => made.len(),
        }
    }

    /// The number of the item whose last form stands on a line. `line` counts from one.
    fn number(&self, line: u64) -> Option<u64> {
        let Self::Store { lines, items, .. } = self else {
            return None;
        };
        let line = i64::try_from(line).ok()?.checked_sub(1)?;
        let place = u32::try_from(lines.binary_search(&line).ok()?).ok()?;
        let at = items.partition_point(|item| item.0 < place);
        let at = match items.get(at) {
            Some(item) if *item == (place, place) => at,
            _ => items.iter().position(|item| item.1 == place)?,
        };
        Some(at as u64 + 1)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Store { lines, items, .. } => size_of_val(&lines[..]) + size_of_val(&items[..]),
            Self::Files(made) => made.iter().map(Made::bytes).sum(),
        }
    }
}

/// What changes with every change of the files that an outline would show.
fn files_state(spans: &[Span]) -> Option<String> {
    let files = spans.iter().filter_map(|span| span.path.as_deref());
    files.map(file_state).collect()
}

#[cfg(test)]
thread_local! {
    /// The steps that SQLite took to look at the state of a store.
    pub(super) static STEPS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// The same for the store, of which this reads all rows of the conversation. An older one does not
/// say.
fn prepared_state(conn: Option<&Connection>, spans: &[Span]) -> Option<String> {
    let mut state = String::new();
    let Some(conn) = conn else {
        return Some(state);
    };
    for span in spans {
        // An older Codex reads on in a file without a new revision.
        let mut stmt = conn
            .prepare_cached(
                "SELECT (SELECT format('/%s:%s:%s:%s', items_revision,
                            items_revision_byte_offset, next_rollout_byte_offset,
                            next_rollout_ordinal)
                         FROM thread_history_projection_state WHERE thread_id=?1),
                    (SELECT format('/%d', count(*)) FROM thread_items WHERE thread_id=?1),
                    (SELECT format('/%d:%d:%d', count(rollout_end_ordinal),
                            total(rollout_end_ordinal), total(length(status)))
                         FROM thread_turns WHERE thread_id=?1)",
            )
            .ok()?;
        let prepared = stmt.query_row([&span.file], |row| {
            Ok([row.get(0)?, row.get(1)?, row.get(2)?])
        });
        #[cfg(test)]
        STEPS.set(STEPS.get() + stmt.reset_status(rusqlite::StatementStatus::VmStep));
        let prepared: [Option<String>; 3] = prepared.ok()?;
        // Keeps what is told of one file apart from the next.
        state.push('|');
        state.extend(prepared.into_iter().flatten());
    }
    Some(state)
}

/// The items that Codex has prepared of a file and a page shows, with their lines and turns.
fn prepared_items(
    conn: &Connection,
    root: &Path,
    span: &Span,
) -> Result<Vec<(i64, String, Option<String>)>> {
    // The length stands at the start of a row, and what is behind a long text takes long to reach.
    let mut stmt = conn
        .prepare_cached(
            "SELECT CASE WHEN octet_length(item_json)<=4096 THEN item_json END, turn_id, NULL, NULL,
                rollout_ordinal, NULL, rowid
             FROM thread_items
             WHERE thread_id=?1 AND rollout_ordinal>=?2 AND rollout_ordinal<?3
               AND typeof(item_json)='text'
             ORDER BY rollout_ordinal",
        )
        .map_err(internal)?;
    let range = rusqlite::params![span.file, span.first, span.end];
    let mut rows = stmt.query(range).map_err(internal)?;
    let mut starts = Starts::new(conn, Some(root), span);
    let mut items = Vec::new();
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        if let Some(id) = starts.shown_id(row)? {
            let line = row.get(4).map_err(internal)?;
            items.push((line, id, row.get(1).map_err(internal)?));
        }
    }
    Ok(items)
}
