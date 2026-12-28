//! A leased projection snapshot. Never hold the mutex across SQLite or a search.
//! Only reduced pages and searchable text are kept, never a complete terminal log.
use super::*;
use crate::transcript::{message_text, search::MessageSearch};
use arco_proto::rpc::{ThreadFindMatch, ThreadFindResult};
use std::sync::Arc;
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

const IDLE: Duration = Duration::from_secs(5);
const PAGE_BYTES: usize = 2 * 1024 * 1024;
const SEARCH_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct ProjectionCache(Mutex<Option<Reader>>);

#[derive(PartialEq)]
enum Version {
    // Compared only on the very same open WAL connection.
    Wal(i64),
    // Immutable readers must be reopened. Include SQLite's file change counter
    // and version-valid-for number even on filesystems with coarse timestamps.
    Closed(SystemTime, SystemTime, u64, [u8; 100]),
}

fn sidecar(path: &Path, suffix: &str) -> bool {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    Path::new(&name).try_exists().unwrap_or(true)
}

fn version(path: &Path, wal: Option<&Connection>) -> Option<Version> {
    if let Some(conn) = wal {
        if !sidecar(path, "-wal") {
            return None;
        }
        return conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .ok()
            .map(Version::Wal);
    }
    let mut file = File::open(path).ok()?;
    let info = file.metadata().ok()?;
    let mut header = [0; 100];
    file.read_exact(&mut header).ok()?;
    if header[24..28] != header[92..96] || sidecar(path, "-wal") || sidecar(path, "-journal") {
        return None;
    }
    Some(Version::Closed(
        info.created().ok()?,
        info.modified().ok()?,
        info.len(),
        header,
    ))
}

pub(super) struct Reader {
    path: PathBuf,
    used: Instant,
    wal: Option<Connection>,
    version: Option<Version>,
    /// Stands for the version, and is another one as soon as that changes.
    moment: Arc<()>,
    pages: VecDeque<Page>,
    search: Option<SearchCache>,
}

struct Page {
    spans: Vec<Span>,
    before: u64,
    limit: usize,
    result: ThreadItemsResult,
    bytes: usize,
}

impl ProjectionCache {
    pub(crate) fn expire(&self) {
        let expired = {
            let mut slot = self.0.lock().unwrap();
            slot.take_if(|r| r.used.elapsed() >= IDLE)
        };
        drop(expired);
    }

    pub(super) fn lease(&self, root: &Path) -> Result<Option<Reader>> {
        arco_agent_api::blocking::check()?;
        let Some(path) = databases(root)?.history else {
            return Ok(None);
        };
        let kept = self.0.lock().unwrap().take();
        let mut reader = kept
            .filter(|r| r.path == path && r.used.elapsed() < IDLE)
            .unwrap_or_else(|| Reader {
                path,
                used: Instant::now(),
                wal: None,
                version: None,
                moment: Arc::default(),
                pages: VecDeque::new(),
                search: None,
            });
        if reader.wal.is_some() && !sidecar(&reader.path, "-wal") {
            reader.wal = None;
            // The next connection counts anew, and could come to the same number.
            reader.version = None;
        }
        if reader.wal.is_none() && sidecar(&reader.path, "-wal") {
            let conn = open_readonly(&reader.path).map_err(internal)?;
            if conn
                .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
                .is_ok_and(|v| v.eq_ignore_ascii_case("wal"))
                && sidecar(&reader.path, "-wal")
            {
                reader.wal = Some(conn);
            }
        }
        let current = version(&reader.path, reader.wal.as_ref());
        if current.is_none() || reader.version != current {
            reader.pages.clear();
            reader.search = None;
            reader.moment = Arc::default();
        }
        reader.version = current;
        Ok(Some(reader))
    }

    pub(super) fn give_back(&self, mut reader: Reader) {
        // The next lease validates the pre-read version, including commits
        // made during this read. Never update the version on return.
        if reader.version.is_some() {
            reader.used = Instant::now();
            let old = self.0.lock().unwrap().replace(reader);
            drop(old);
        }
    }

    /// The public task of a single confirmed spawn in this account. A wait can name the same child.
    pub(in crate::history) fn stored_spawn(
        &self,
        root: &Path,
        parent: &str,
        child: &str,
    ) -> Result<Option<(String, Option<i64>, String)>> {
        let Some(reader) = self.lease(root)? else {
            return Ok(None);
        };
        let result = reader.read(|conn| {
            if !has_typed_items(conn)? {
                return Ok(None);
            }
            let mut query = conn
                .prepare_cached(
                    "SELECT item_json, coalesce(started_at_ms,created_at_ms) FROM thread_items
                     WHERE thread_id=?1 AND item_type='collabAgentToolCall'
                       AND instr(item_json, ?2)>0",
                )
                .map_err(internal)?;
            let mut rows = query.query([parent, child]).map_err(internal)?;
            let mut found = None;
            while let Some(row) = rows.next().map_err(internal)? {
                let raw: String = row.get(0).map_err(internal)?;
                let Ok(mut call) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                if call["type"] != "collabAgentToolCall"
                    || call["tool"] != "spawnAgent"
                    || call["status"] != "completed"
                    || !matches!(call["receiverThreadIds"].as_array().map(Vec::as_slice),
                        Some([id]) if id == child)
                {
                    continue;
                }
                let (Some(id), Some(prompt)) =
                    (take_text(&mut call, "id"), take_text(&mut call, "prompt"))
                else {
                    return Ok(None);
                };
                if found.is_some() {
                    return Ok(None);
                }
                found = Some((id, row.get(1).map_err(internal)?, prompt));
            }
            Ok(found)
        });
        self.give_back(reader);
        result
    }

    /// Reads a page of a conversation from the items that Codex has prepared of its files. A
    /// `plain` one is no child of another.
    pub(in crate::history) fn page(
        &self,
        root: &Path,
        (id, plain): (&str, bool),
        files: &[PathBuf],
        store: &StoreCache,
        place: (u64, usize),
        defer: bool,
    ) -> Result<Option<ThreadItemsResult>> {
        let spans = |conn: &Connection| {
            match plain {
                true => store.lineage.whole(conn, id, files),
                false => None,
            }
            .map_or_else(|| store.lineage.spans(root, id, files), Ok)
        };
        let read = |conn: &Connection, spans: &[Span]| {
            read_page(conn, Some(root), &store.lineage, spans, place, defer)
        };
        let (before, limit) = place;
        if !defer
            && self
                .0
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|r| r.wal.is_none())
        {
            let Some(path) = databases(root)?.history else {
                return Ok(None);
            };
            let conn = open_readonly(&path).map_err(internal)?;
            let spans = spans(&conn)?;
            let (mut page, _) = read(&conn, &spans)?;
            add_mail(store, &spans, before, &mut page)?;
            return Ok(Some(page));
        }
        let Some(mut reader) = self.lease(root)? else {
            return Ok(None);
        };
        let (spans, hit, page) = reader.read(|conn| {
            let spans = spans(conn)?;
            let hit = reader
                .pages
                .iter()
                .position(|p| defer && p.spans == spans && p.limit == limit && p.before == before);
            let page = if hit.is_none() {
                Some(read(conn, &spans)?)
            } else {
                None
            };
            Ok((spans, hit, page))
        })?;
        let mut page = if let Some(at) = hit {
            let hit = reader.pages.remove(at).unwrap();
            let page = hit.result.clone();
            reader.pages.push_front(hit);
            page
        } else {
            let (page, prepared) = page.unwrap();
            // Items from a file change without the store that the kept pages depend on.
            if defer && reader.version.is_some() && !page.items.is_empty() && prepared {
                Self::cache_page(&page, &mut reader, spans.clone(), before, limit);
            }
            page
        };
        self.give_back(reader);
        add_mail(store, &spans, before, &mut page)?;
        Ok(Some(page))
    }

    fn cache_page(
        page: &arco_proto::rpc::ThreadItemsResult,
        reader: &mut crate::history::native::codex::cache::Reader,
        spans: Vec<Span>,
        before: u64,
        limit: usize,
    ) {
        let bytes = page.items.capacity() * size_of::<Item>()
            + page
                .items
                .iter()
                .map(crate::transcript::budget::item_heap)
                .sum::<usize>();
        if bytes <= PAGE_BYTES {
            let mut total = bytes + reader.pages.iter().map(|p| p.bytes).sum::<usize>();
            while total > PAGE_BYTES || reader.pages.len() >= 8 {
                total -= reader.pages.pop_back().unwrap().bytes;
            }
            reader.pages.push_front(Page {
                spans,
                before,
                limit,
                result: page.clone(),
                bytes,
            });
        }
    }
}

impl Reader {
    /// The same `Arc` as long as nobody wrote to the store between two leases. Nothing if that is
    /// not known.
    pub(super) fn moment(&self) -> Option<Arc<()>> {
        self.version.as_ref().map(|_| self.moment.clone())
    }

    pub(super) fn read<T>(&self, run: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        match &self.wal {
            Some(conn) => run(conn),
            None => run(&open_readonly(&self.path).map_err(internal)?),
        }
    }
}

// Store raw records on the first scan. Only repeated searches justify
// normalizing the whole thread. The worker owns no database or session lock.
struct SearchCache {
    spans: Vec<Span>,
    data: Arc<arc_swap::ArcSwap<SearchText>>,
    scheduled: bool,
}
impl SearchCache {
    fn prepare(&mut self) {
        static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        if self.scheduled {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Ok(slot) = SLOT.try_acquire() else { return };
        self.scheduled = true;
        let target = Arc::downgrade(&self.data);
        runtime.spawn_blocking(move || {
            let _permit = slot;
            let Some(raw) = target.upgrade().map(|s| s.load_full()) else {
                return;
            };
            if let Some(folded) = raw.normalize(|| target.strong_count() == 0)
                && let Some(cache) = target.upgrade()
            {
                cache.store(Arc::new(folded));
            }
        });
    }
}

// Each record is either raw JSON (empty ID) or the original ID followed by
// lowercased, decoded text. Byte ranges keep adjacent messages independent.
#[derive(Default)]
struct SearchText {
    rows: Vec<(u64, u32, u32)>,
    bytes: String,
}
impl SearchText {
    fn push(&mut self, ordinal: u64, id: &str, text: &str) -> bool {
        if self.bytes.len()
            + id.len()
            + text.len()
            + (self.rows.len() + 1) * size_of::<(u64, u32, u32)>()
            > SEARCH_BYTES
        {
            return false;
        }
        self.bytes.push_str(id);
        let mid = self.bytes.len() as u32;
        self.bytes.push_str(text);
        self.rows.push((ordinal, mid, self.bytes.len() as u32));
        true
    }
    fn entries(&self) -> impl Iterator<Item = (u64, &str, &str)> {
        let mut start = 0;
        self.rows.iter().map(move |&(ordinal, mid, end)| {
            let (mid, end) = (mid as usize, end as usize);
            let v = (ordinal, &self.bytes[start..mid], &self.bytes[mid..end]);
            start = end;
            v
        })
    }
    fn compact(&mut self) {
        self.bytes.shrink_to_fit();
        self.rows.shrink_to_fit();
    }
    fn normalize(&self, cancelled: impl Fn() -> bool) -> Option<Self> {
        let mut out = Self::default();
        for (ordinal, _, raw) in self.entries() {
            if cancelled() {
                return None;
            }
            if message(raw, |id, text| out.push(ordinal, id, &text.to_lowercase())) == Some(false) {
                return None;
            }
        }
        out.compact();
        Some(out)
    }
    fn find(&self, query: &mut MessageSearch) -> Result<Vec<ThreadFindMatch>> {
        let mut hits = Vec::new();
        for (ordinal, id, body) in self.entries() {
            arco_agent_api::blocking::check()?;
            let hit = if id.is_empty() {
                match_json(query, ordinal, body)
            } else {
                query.find_folded(id, ordinal, body)
            };
            if let Some(hit) = hit {
                hits.push(hit);
            }
        }
        Ok(hits)
    }
}

fn message<T>(raw: &str, visit: impl FnOnce(&str, &str) -> T) -> Option<T> {
    match serde_json::from_str::<SearchHeader<'_>>(raw) {
        Ok(header) if header.kind == "agentMessage" && !header.id.trim().is_empty() => {
            Some(visit(&header.id, &header.text))
        }
        Ok(header) if header.kind != "userMessage" => None,
        _ => {
            let item = projected_item(serde_json::from_str(raw).ok()?, None, None, false)?;
            Some(visit(&item.id, &message_text(&item.kind)?))
        }
    }
}
fn match_json(search: &mut MessageSearch, ordinal: u64, raw: &str) -> Option<ThreadFindMatch> {
    if !search.may_match_json(raw) {
        return None;
    }
    message(raw, |id, text| search.find(id, ordinal, text)).flatten()
}

impl ProjectionCache {
    pub(in crate::history) fn find(
        &self,
        root: &Path,
        id: &str,
        files: &[PathBuf],
        store: &StoreCache,
        query: &str,
    ) -> Result<Option<ThreadFindResult>> {
        let spans = store.lineage.spans(root, id, files)?;
        let Some(mut reader) = self.lease(root)? else {
            return Ok(None);
        };
        let mut matches = Vec::new();
        if let Some(mut search) = MessageSearch::new(query) {
            if let Some(cache) = reader.search.as_mut().filter(|t| t.spans == spans) {
                matches = cache.data.load().find(&mut search)?;
                cache.prepare();
            } else {
                let mut building = reader.version.as_ref().map(|_| SearchText::default());
                reader.read(|conn| {
                    let _moment = conn.unchecked_transaction().map_err(internal)?;
                    for span in &spans {
                        scan(conn, span, &mut search, &mut matches, &mut building)?;
                        let rest = store.lineage.rest(conn, span)?;
                        if !rest.items.is_empty() {
                            building = None;
                        }
                        let messages = rest.items.iter().filter(|item| item.message);
                        for (line, item) in rest.items(messages)? {
                            let line = u64::try_from(line).map_err(internal)? + 1;
                            let text = message_text(&item.kind);
                            let text = text.filter(|text| !text.is_empty());
                            matches
                                .extend(text.and_then(|text| search.find(&item.id, line, &text)));
                        }
                    }
                    Ok(())
                })?;
                reader.search = building.map(|mut data| {
                    data.compact();
                    SearchCache {
                        spans,
                        scheduled: false,
                        data: Arc::new(arc_swap::ArcSwap::from_pointee(data)),
                    }
                });
            }
        }
        self.give_back(reader);
        Ok(Some(ThreadFindResult { matches }))
    }
}

fn scan(
    conn: &Connection,
    span: &Span,
    search: &mut MessageSearch,
    matches: &mut Vec<ThreadFindMatch>,
    building: &mut Option<SearchText>,
) -> Result<()> {
    let typed = has_typed_items(conn)?;
    let mut stmt = conn
        .prepare(if typed {
            "SELECT item_json, rollout_ordinal,item_type FROM thread_items
             WHERE thread_id=?1 AND rollout_ordinal >= ?2 AND rollout_ordinal < ?3
                   AND item_type IN ('agentMessage', 'userMessage', '')
             ORDER BY rollout_ordinal"
        } else {
            "SELECT item_json, rollout_ordinal FROM thread_items
             WHERE thread_id=?1 AND rollout_ordinal >= ?2 AND rollout_ordinal < ?3
             ORDER BY rollout_ordinal"
        })
        .map_err(internal)?;
    let range = rusqlite::params![span.file, span.first, span.end];
    let mut rows = stmt.query(range).map_err(internal)?;
    while let Some(row) = rows.next().map_err(internal)? {
        arco_agent_api::blocking::check()?;
        let raw = row
            .get_ref(0)
            .and_then(|value| Ok(value.as_str()?))
            .map_err(internal)?;

        let ordinal = u64::try_from(row.get::<_, i64>(1).map_err(internal)?).map_err(internal)? + 1;
        if let Some(hit) = match_json(search, ordinal, raw) {
            matches.push(hit);
        }
        if let Some(cache) = building {
            // Do not cache non-message records from untyped databases.
            if (!typed
                || row
                    .get_ref(2)
                    .map_err(internal)?
                    .as_str()
                    .map_err(internal)?
                    .is_empty())
                && message(raw, |_, _| ()).is_none()
            {
                continue;
            }
            if !cache.push(ordinal, "", raw) {
                *building = None;
            }
        }
    }
    Ok(())
}

/// Conversations of one file, of which only the store is there.
#[cfg(test)]
impl ProjectionCache {
    pub(super) fn whole_page(
        &self,
        root: &Path,
        id: &str,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> Result<Option<ThreadItemsResult>> {
        let store = StoreCache::default();
        self.page(root, (id, false), &[], &store, (before, limit), defer)
    }

    pub(super) fn find_whole(
        &self,
        root: &Path,
        id: &str,
        query: &str,
    ) -> Result<Option<ThreadFindResult>> {
        self.find(root, id, &[], &StoreCache::default(), query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn db(root: &Path, wal: bool, text: &str) -> Connection {
        let conn = Connection::open(root.join("thread_history_1.sqlite")).unwrap();
        if wal {
            conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        }
        conn.execute_batch("CREATE TABLE thread_items(thread_id TEXT,rollout_ordinal INTEGER,item_json TEXT,turn_id TEXT,started_at_ms INTEGER,created_at_ms INTEGER,completed_at_ms INTEGER, PRIMARY KEY(thread_id,rollout_ordinal))").unwrap();
        conn.execute(
            "INSERT INTO thread_items VALUES ('t',0,?1,NULL,NULL,NULL,NULL)",
            [message(text)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO thread_items VALUES ('t',1,?1,NULL,NULL,NULL,NULL)",
            [
                json!({"id":"tool","type":"commandExecution","aggregatedOutput":"x".repeat(10000)})
                    .to_string(),
            ],
        )
        .unwrap();
        conn
    }
    fn message(text: &str) -> String {
        json!({"id":"a","type":"agentMessage","text":text}).to_string()
    }
    #[test]
    fn normalized_search_preserves_case_folding_positions_and_boundaries() {
        let mut raw = SearchText::default();
        for (ordinal, value) in [
            (
                7,
                json!({"type":"agentMessage","id":"first","text":"Key KEY 会话"}),
            ),
            (
                12,
                json!({"type":"userMessage","id":"second","content":[{"text":"ÄÖ"},{"text":"İtem"}]}),
            ),
            (
                19,
                json!({"type":"agentMessage","id":"last","text":"ÄÖ quote \""}),
            ),
        ] {
            assert!(raw.push(ordinal, "", &value.to_string()));
        }
        assert!(raw.normalize(|| true).is_none());
        let folded = raw.normalize(|| false).unwrap();
        for query in [
            "key", "会话", "äö", "i", "äö\ni", "会话ä", "quote \"", "missing",
        ] {
            let mut search = MessageSearch::new(query).unwrap();
            assert_eq!(
                raw.find(&mut search).unwrap(),
                folded.find(&mut search).unwrap(),
                "{query}"
            );
        }
    }

    #[test]
    fn cached_pages_and_find_observe_commits_and_profile_boundaries() {
        for wal in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let other = tempfile::tempdir().unwrap();
            let conn = db(root.path(), wal, "first");
            let _other = db(other.path(), wal, "other");
            let cache = ProjectionCache::default();
            let check = |path: &Path, text: &str| {
                let page = cache
                    .whole_page(path, "t", u64::MAX, 2, true)
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(&page.items[0].kind,ItemKind::AgentMessage{text:body,..} if body==text)
                );
                let ItemKind::ToolCall(call) = &page.items[1].kind else {
                    panic!()
                };
                assert!(
                    matches!(&call.content[0],ToolContent::Terminal{output,output_deferred:Some(true),..} if output.is_empty())
                );
                let found = cache.find_whole(path, "t", text).unwrap().unwrap();
                assert_eq!(found.matches.len(), 1);
                assert_eq!(found.matches[0].item_id, "a");
            };
            check(root.path(), "first");
            check(root.path(), "first");
            let full = cache
                .whole_page(root.path(), "t", u64::MAX, 2, false)
                .unwrap()
                .unwrap();
            assert!(
                matches!(&full.items[1].kind,ItemKind::ToolCall(t) if matches!(&t.content[0],ToolContent::Terminal{output,output_deferred:None,..} if output.len()==10000))
            );
            conn.execute(
                "UPDATE thread_items SET item_json=?1 WHERE rollout_ordinal=0",
                [message("again")],
            )
            .unwrap();
            check(root.path(), "again");
            assert!(
                cache
                    .find_whole(root.path(), "t", "first")
                    .unwrap()
                    .unwrap()
                    .matches
                    .is_empty()
            );
            check(other.path(), "other");
            check(root.path(), "again");
            let older = cache
                .whole_page(root.path(), "t", 2, 1, true)
                .unwrap()
                .unwrap();
            assert_eq!(older.items[0].ordinal, 1);
            assert!(!older.has_more);
            if let Some(reader) = cache.0.lock().unwrap().as_mut() {
                reader.used -= IDLE;
            }
            cache.expire();
            assert!(cache.0.lock().unwrap().is_none());
        }
    }
    #[test]
    fn a_search_larger_than_the_budget_never_reuses_a_prefix() {
        let root = tempfile::tempdir().unwrap();
        let conn = db(root.path(), false, "start");
        conn.execute(
            "INSERT INTO thread_items VALUES ('t',2,?1,NULL,NULL,NULL,NULL)",
            [message(&"x".repeat(SEARCH_BYTES))],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO thread_items VALUES ('t',3,?1,NULL,NULL,NULL,NULL)",
            [message("finish")],
        )
        .unwrap();
        let cache = ProjectionCache::default();
        for _ in 0..2 {
            assert_eq!(
                cache
                    .find_whole(root.path(), "t", "finish")
                    .unwrap()
                    .unwrap()
                    .matches[0]
                    .ordinal,
                4
            );
            assert!(
                cache
                    .0
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|r| r.search.is_none())
            );
        }
    }
}
