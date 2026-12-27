//! The files of a conversation. When the user goes back in it, Codex leaves the file as it is and
//! writes on in a new one, whose first line names the file before and the place where that one ends
//! now. A fork can begin in a file of another conversation the same way. Codex numbers the lines
//! on through all of them, and keeps the items of each file under an id of its own.

use std::{
    collections::VecDeque,
    io::BufRead,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::*;

/// The part of a file that belongs to a conversation.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::history) struct Span {
    /// The id of the file. That of the conversation's first one is the conversation's.
    pub file: String,
    pub path: Option<PathBuf>,
    /// The first line that counts, and the first one that does not any more.
    pub first: i64,
    pub end: i64,
    /// Whether a child wrote it. Messages can have reached that one through its mailbox.
    pub of_child: bool,
    /// Whether the file holds whole items, as Codex writes them since it keeps a store of them.
    pub whole_items: bool,
    /// How long the newest file was. The others stay as they are.
    pub length: Option<u64>,
}

impl Span {
    pub fn whole(file: &str, path: Option<PathBuf>) -> Self {
        Self {
            file: file.to_owned(),
            path,
            first: 0,
            end: i64::MAX,
            of_child: false,
            whole_items: false,
            length: None,
        }
    }

    pub fn holds(&self, line: i64) -> bool {
        (self.first..self.end).contains(&line)
    }

    /// Whether this is the same part of the same file, however long that is by now.
    pub fn is(&self, other: &Self) -> bool {
        (&self.file, self.first, self.end) == (&other.file, other.first, other.end)
    }
}

/// What the first line of a file says about the one before it.
#[derive(Clone, Default)]
struct Head {
    /// The file before, and where it ends.
    base: Option<(String, i64)>,
    /// A side conversation keeps to itself what it was started with.
    hides_base: bool,
    /// A child begins with what its parent knew, which is no part of its own history.
    first: i64,
    of_child: bool,
    whole_items: bool,
}

/// The first line of a file. It also holds the instructions and the tools of the conversation.
#[derive(serde::Deserialize)]
struct FirstLine {
    r#type: String,
    payload: Meta,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Meta {
    history_base: Value,
    history_mode: Value,
    attached_thread: Value,
    forked_from_id: Value,
    forked_from_ordinal_exclusive: Value,
    subagent_history_start_ordinal: Value,
    source: Value,
}

impl Head {
    /// Nothing while the first line is not all there, because Codex creates a file a moment before
    /// it writes that line. Files of older versions begin with another kind of line.
    fn read(path: &Path) -> Result<Option<Self>> {
        const LONGEST: u64 = 4 * 1024 * 1024;
        let mut line = Vec::new();
        reader_from(path, 0, LONGEST)?
            .read_until(b'\n', &mut line)
            .map_err(internal)?;
        if line.last() != Some(&b'\n') && (line.len() as u64) < LONGEST {
            return Ok(None);
        }
        let first = serde_json::from_slice::<FirstLine>(&line).ok();
        let first = first.filter(|row| row.r#type == "session_meta");
        let Some(FirstLine { payload: meta, .. }) = first else {
            return Ok(Some(Self::default()));
        };
        let base = &meta.history_base;
        let end = base["end_ordinal_exclusive"].as_i64();
        let base = string(base, "thread_id").zip(end);
        let own = meta.subagent_history_start_ordinal.as_i64();
        let of_child = meta.source["subagent"].is_object();
        let whole_items = meta.history_mode == "paginated";
        let Some((file, end)) = &base else {
            return Ok(Some(Self {
                first: own.unwrap_or_default(),
                of_child,
                whole_items,
                ..Self::default()
            }));
        };
        // Older files do not say where the fork was. It is the end of the base then, if that is
        // the conversation it came from or this is the fork's first file.
        let forked_at = meta.forked_from_ordinal_exclusive.as_i64().or_else(|| {
            let direct = meta.forked_from_id == file.as_str() || file_id(path) == rollout_id(path);
            (direct && meta.forked_from_id.is_string()).then_some(*end)
        });
        Ok(Some(Self {
            hides_base: meta.attached_thread == true && forked_at.is_some_and(|at| *end <= at),
            first: own.unwrap_or_default().max(end + 1),
            of_child,
            whole_items,
            base,
        }))
    }
}

/// Finds the files that a conversation continues.
#[derive(Default)]
pub(super) struct Lineage {
    /// Copies in different accounts can share an id but have different first lines and offsets.
    heads: Mutex<HashMap<PathBuf, Head>>,
    /// Files by their own id, as a look at the folders found them last.
    files: Mutex<HashMap<String, PathBuf>>,
    /// Conversations that begin with their only file.
    alone: Mutex<HashMap<String, PathBuf>>,
    /// The byte where the first line that counts begins. A child can have a copy of all that its
    /// parent knew before that.
    starts: Mutex<HashMap<PathBuf, u64>>,
    /// The files that were read on last, newest first.
    rest: Mutex<VecDeque<KeptRest>>,
}

/// Conversations in progress at one time, and those that someone goes back in.
const READ_ON: usize = 16;

impl Lineage {
    /// The one part of a conversation that has only one file and begins with it, without a look into
    /// that file. Codex notes the line where each turn begins. The first turn of a conversation
    /// stands on line 1, and further down in a file that goes on from another or begins with a copy.
    pub fn whole(&self, conn: &Connection, id: &str, files: &[PathBuf]) -> Option<Vec<Span>> {
        let [path] = files else { return None };
        let known = self
            .alone
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|known| known == path);
        if !known {
            if file_id(path) != Some(id) {
                return None;
            }
            let first = conn
                .prepare_cached("SELECT min(rollout_ordinal) FROM thread_turns WHERE thread_id=?1")
                .and_then(|mut stmt| stmt.query_row([id], |row| row.get::<_, Option<i64>>(0)));
            if first.ok().flatten() != Some(1) {
                return None;
            }
            let mut alone = self.alone.lock().unwrap();
            if alone.len() > 4096 {
                alone.clear();
            }
            alone.insert(id.to_owned(), path.clone());
        }
        Some(vec![Span {
            whole_items: true,
            length: plain_length(path),
            ..Span::whole(id, Some(path.clone()))
        }])
    }

    /// The parts of a conversation, oldest first, from the files that carry its id.
    pub fn spans(&self, root: &Path, id: &str, files: &[PathBuf]) -> Result<Vec<Span>> {
        let Some(newest) = newest(files) else {
            return Ok(vec![Span::whole(id, None)]);
        };
        let mut spans: Vec<Span> = Vec::new();
        let mut next = Some((file_id(newest).unwrap_or(id).to_owned(), i64::MAX));
        while let Some((file, end)) = next.take() {
            arco_agent_api::blocking::check()?;
            // A file continues an earlier one. Anything else would be a circle.
            if spans.iter().any(|span| span.file == file) {
                break;
            }
            let path = self.find(root, &file, files)?;
            let head = match &path {
                Some(path) => self.head(path)?,
                // Its items can still be there without it.
                None => Head::default(),
            };
            next = match head.base {
                Some(base) => (!head.hides_base).then_some(base),
                // A later file that does not say where it goes on follows all of the one before.
                None => older(files, &file).map(|file| (file.to_owned(), i64::MAX)),
            };
            let length = path.as_deref().filter(|_| spans.is_empty());
            spans.push(Span {
                length: length.and_then(plain_length),
                file,
                path,
                first: head.first,
                end,
                of_child: head.of_child,
                whole_items: head.whole_items,
            });
        }
        spans.reverse();
        Ok(spans)
    }

    fn head(&self, path: &Path) -> Result<Head> {
        if let Some(head) = self.heads.lock().unwrap().get(path) {
            return Ok(head.clone());
        }
        let Some(head) = Head::read(path)? else {
            return Ok(Head::default());
        };
        let mut heads = self.heads.lock().unwrap();
        if heads.len() > 4096 {
            heads.clear();
        }
        heads.insert(path.to_owned(), head.clone());
        Ok(head)
    }

    fn find(&self, root: &Path, file: &str, files: &[PathBuf]) -> Result<Option<PathBuf>> {
        let own = files.iter().find(|path| file_id(path) == Some(file));
        if let Some(path) = own {
            return Ok(Some(path.clone()));
        }
        let known = self.files.lock().unwrap().get(file).cloned();
        // Accounts can hold copies of the same files, and each one keeps to its own.
        if let Some(path) = known.filter(|path| path.starts_with(root) && path.is_file()) {
            return Ok(Some(path));
        }
        let mut found = HashMap::new();
        for folder in ["sessions", "archived_sessions"] {
            visit_rollouts(&root.join(folder), |_, path, _| {
                if let Some(id) = file_id(&path).map(str::to_owned) {
                    found.insert(id, path);
                }
            })?;
        }
        let path = found.get(file).cloned();
        *self.files.lock().unwrap() = found;
        Ok(path)
    }

    /// What a file holds beyond the items that Codex has prepared from it. Codex can stop before
    /// it has gone through a file, and a running one is a moment ahead.
    pub fn rest(&self, conn: &Connection, span: &Span) -> Result<Arc<Rest>> {
        Ok(self.read_rest(conn, span, false)?.0)
    }

    /// The same with the items themselves, for a read of the whole conversation.
    pub fn whole_rest(&self, conn: &Connection, span: &Span) -> Result<RestItems> {
        let (rest, items) = self.read_rest(conn, span, true)?;
        items.map_or_else(|| rest.read_all(), Ok)
    }

    fn read_rest(
        &self,
        conn: &Connection,
        span: &Span,
        with_items: bool,
    ) -> Result<(Arc<Rest>, Option<RestItems>)> {
        let nothing = || Ok((Arc::default(), Some(RestItems::default())));
        let Some(path) = &span.path else {
            return nothing();
        };
        let start = self.look_up_start(conn, span, path);
        let from = match reach(conn, &span.file)? {
            Reach::Unknown => return nothing(),
            Reach::Nothing => 0,
            Reach::Line { next, .. } if next >= span.end => return nothing(),
            Reach::Line { offset, .. } => offset,
        };
        let length = span.length.or_else(|| plain_length(path));
        if length.is_some_and(|length| length <= from) {
            return nothing();
        }
        let from = from.max(start);
        let place = (path.clone(), from, span.first, span.end);
        // Codex goes on writing, and another file can take the place of this one.
        let state = file_state(path);
        if state.is_some()
            && let Some(rest) = self.kept_rest(&place, &state)
        {
            return Ok((rest, None));
        }
        let mut items = with_items.then(RestItems::default);
        let (rest, start) = Rest::read(conn, path, from, span, items.as_mut())?;
        self.found_start(path, start);
        let rest = Arc::new(rest);
        let mut kept = self.rest.lock().unwrap();
        kept.retain(|kept| kept.place.0 != place.0);
        kept.push_front(KeptRest {
            place,
            state,
            used: Instant::now(),
            rest: rest.clone(),
        });
        kept.truncate(READ_ON);
        Ok((rest, items))
    }

    fn kept_rest(&self, place: &RestPlace, state: &Option<String>) -> Option<Arc<Rest>> {
        let mut all = self.rest.lock().unwrap();
        let mut all = all.iter_mut();
        let kept = all.find(|kept| kept.place == *place && kept.state == *state)?;
        kept.used = Instant::now();
        Some(kept.rest.clone())
    }

    /// Where a child's own history begins, by the first turn that Codex has prepared of it.
    fn look_up_start(&self, conn: &Connection, span: &Span, path: &Path) -> u64 {
        if span.first < 2 {
            return 0;
        }
        let known = self.start(path);
        if known > 0 {
            return known;
        }
        // Mail or usage can precede the first prepared turn. Only an exact
        // ordinal is a safe starting point for both the item and usage readers.
        let start = conn.query_row(
            "SELECT min(rollout_byte_offset) FROM thread_turns
             WHERE thread_id=?1 AND rollout_ordinal=?2",
            rusqlite::params![span.file, span.first],
            |row| row.get::<_, Option<u64>>(0),
        );
        // An older store does not say. Then the file does.
        let start = start.ok().flatten();
        self.found_start(path, start);
        start.unwrap_or_default()
    }

    pub fn start(&self, path: &Path) -> u64 {
        let starts = self.starts.lock().unwrap();
        starts.get(path).copied().unwrap_or_default()
    }

    fn found_start(&self, path: &Path, start: Option<u64>) {
        // The beginning is where every read starts anyway, and before the first line of a child is
        // all there it seems to be the start of its own history.
        let Some(start) = start.filter(|start| *start > 0) else {
            return;
        };
        let mut starts = self.starts.lock().unwrap();
        if starts.len() > 4096 {
            starts.clear();
        }
        starts.entry(path.to_owned()).or_insert(start);
    }

    /// Lets go of what nobody has asked for in a while.
    pub fn expire(&self) {
        const IDLE: Duration = Duration::from_secs(600);
        let mut rest = self.rest.lock().unwrap();
        rest.retain(|kept| kept.used.elapsed() < IDLE);
    }
}

/// The file and the byte where the reading began, and the lines that count.
type RestPlace = (PathBuf, u64, i64, i64);

struct KeptRest {
    place: RestPlace,
    state: Option<String>,
    used: Instant,
    rest: Arc<Rest>,
}

/// Items that Codex has not prepared yet. These can be all of a file, so only their places are
/// kept, and what they hold is read again.
#[derive(Default)]
pub(super) struct Rest {
    path: PathBuf,
    /// New ones by their line, oldest first.
    pub items: Vec<RestItem>,
    /// Later forms of prepared ones, by id.
    changed: HashMap<String, FoundAt>,
}

pub(super) struct RestItem {
    pub line: i64,
    pub id: String,
    pub turn: Option<String>,
    /// Whether it holds words of the conversation.
    pub message: bool,
    at: FoundAt,
}

/// The items of a `Rest` themselves.
#[derive(Default)]
pub(super) struct RestItems {
    pub items: Vec<Placed>,
    pub changed: HashMap<String, ItemDraft>,
}

impl Rest {
    /// Also says where the first line that counts begins, if it is among those read. `whole` gets
    /// the items.
    pub fn read(
        conn: &Connection,
        path: &Path,
        from: u64,
        span: &Span,
        mut whole: Option<&mut RestItems>,
    ) -> Result<(Self, Option<u64>)> {
        let mut prepared = conn
            .prepare("SELECT 1 FROM thread_items WHERE thread_id=?1 AND item_id=?2")
            .map_err(internal)?;
        let mut changed = HashMap::new();
        let mut items: Vec<(RestItem, Option<ItemDraft>)> = Vec::new();
        let mut places = HashMap::new();
        let mut taken = HashSet::new();
        let start = read_on(path, from, span, |mut line, at, item| {
            taken.insert(line);
            if let ItemKind::Notice {
                level: NoticeLevel::Error,
                ..
            } = item.kind
            {
                line = free_line(conn, &span.file, line, &taken)?;
                taken.insert(line);
            }
            if prepared.exists([&span.file, &item.id]).map_err(internal)? {
                changed.insert(item.id.clone(), at);
                if let Some(whole) = &mut whole {
                    whole.changed.insert(item.id.clone(), item);
                }
                return Ok(());
            }
            let known = places.get(&item.id).copied();
            let words = crate::transcript::message_text(&item.kind);
            let new = RestItem {
                line: known.map_or(line, |at: usize| items[at].0.line),
                id: item.id.clone(),
                turn: item.turn_id.clone(),
                message: words.is_some_and(|words| !words.is_empty()),
                at,
            };
            let new = (new, whole.is_some().then_some(item));
            match known {
                Some(at) => items[at] = new,
                None => {
                    places.insert(new.0.id.clone(), items.len());
                    items.push(new);
                }
            }
            Ok(())
        })?;
        items.sort_by_key(|(item, _)| item.line);
        let (items, drafts): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        if let Some(whole) = whole {
            let lines = items.iter().map(|item: &RestItem| item.line);
            whole.items = lines.zip(drafts.into_iter().flatten()).collect();
        }
        let rest = Self {
            path: path.to_owned(),
            items,
            changed,
        };
        Ok((rest, start))
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.changed.is_empty()
    }

    /// What some of the new items hold.
    pub fn items<'a>(&self, items: impl IntoIterator<Item = &'a RestItem>) -> Result<Vec<Placed>> {
        let mut items: Vec<_> = items.into_iter().collect();
        items.sort_by_key(|item| item.at.0.offset);
        let mut file = Again::new(&self.path);
        let items = items.into_iter().map(|item| {
            arco_agent_api::blocking::check()?;
            Ok((item.line, read_again(&mut file, item.at)?))
        });
        let mut items: Vec<Placed> = items.collect::<Result<_>>()?;
        items.sort_by_key(|(line, _)| *line);
        Ok(items)
    }

    /// What a prepared item holds by now, if it has changed since.
    pub fn later(&self, id: &str) -> Result<Option<ItemDraft>> {
        let at = self.changed.get(id);
        at.map(|at| read_again(&mut Again::new(&self.path), *at))
            .transpose()
    }

    fn read_all(&self) -> Result<RestItems> {
        let mut places: Vec<_> = self.changed.iter().collect();
        places.sort_by_key(|(_, at)| at.0.offset);
        let mut file = Again::new(&self.path);
        let changed = places
            .into_iter()
            .map(|(id, at)| Ok((id.clone(), read_again(&mut file, *at)?)));
        Ok(RestItems {
            changed: changed.collect::<Result<_>>()?,
            items: self.items(&self.items)?,
        })
    }
}

/// How far Codex has gone through a file to prepare its items.
#[derive(Debug, PartialEq)]
pub(super) enum Reach {
    /// It has not begun.
    Nothing,
    /// Up to this line and byte.
    Line { next: i64, offset: u64 },
    /// An older store does not say.
    Unknown,
}

pub(super) fn reach(conn: &Connection, file: &str) -> Result<Reach> {
    let says = conn
        .prepare_cached(
            "SELECT 1 FROM pragma_table_info('thread_history_projection_state')
             WHERE name='next_rollout_byte_offset'",
        )
        .and_then(|mut statement| statement.exists([]))
        .map_err(internal)?;
    if !says {
        return Ok(Reach::Unknown);
    }
    let reach = conn
        .prepare_cached(
            "SELECT next_rollout_ordinal, next_rollout_byte_offset
             FROM thread_history_projection_state WHERE thread_id=?1",
        )
        .map_err(internal)?
        .query_row([file], |row| {
            Ok(Reach::Line {
                next: row.get(0)?,
                offset: row.get(1)?,
            })
        })
        .optional()
        .map_err(internal)?;
    Ok(reach.unwrap_or(Reach::Nothing))
}

/// The file that Codex writes to now. A later file has an id of its own, and these ids count the
/// time. The time in the names is that of the clock on the wall, which can go back.
pub(super) fn newest(files: &[PathBuf]) -> Option<&PathBuf> {
    files.iter().max_by_key(|path| age(path))
}

/// Whether a conversation went back once, by the files that carry its id.
pub(in crate::history) fn went_back(files: &[PathBuf]) -> bool {
    files.iter().any(|path| file_id(path) != rollout_id(path))
}

/// The id of the file before a later one of the same conversation.
fn older<'a>(files: &'a [PathBuf], file: &str) -> Option<&'a str> {
    let age_of_it = files
        .iter()
        .find(|path| file_id(path) == Some(file))
        .map(|path| age(path))?;
    let before = files.iter().filter(|path| age(path) < age_of_it);
    file_id(before.max_by_key(|path| age(path))?)
}

fn age(path: &Path) -> (bool, Option<&str>) {
    let file = file_id(path);
    (file != rollout_id(path), file)
}

/// The id of the file itself. Only a later one of a conversation has another than that.
pub(super) fn file_id(path: &Path) -> Option<&str> {
    let conversation = rollout_id(path)?;
    let (_, rest) = path.file_name()?.to_str()?.split_once(conversation)?;
    let own = rest.strip_prefix('_').and_then(|rest| rest.get(..36));
    Some(own.filter(|id| uuid(id)).unwrap_or(conversation))
}

/// The number of a line, which stands at its start.
pub(super) fn line_number(line: &[u8]) -> Option<i64> {
    const NAME: &[u8] = b"\"ordinal\":";
    let head = &line[..line.len().min(128)];
    let digits = &head[memchr::memmem::find(head, NAME)? + NAME.len()..];
    let end = digits.iter().position(|byte| !byte.is_ascii_digit())?;
    std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
}

/// What changes with every change of a file, and when another one takes its place.
pub(super) fn file_state(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mark = crate::history::metadata_mark(&meta)?;
    Some(mark + &identity(&meta))
}

/// The length of a file without its compression, which the head of a compressed one says.
fn plain_length(path: &Path) -> Option<u64> {
    if path.extension().is_none_or(|ext| ext != "zst") {
        return Some(path.metadata().ok()?.len());
    }
    let mut head = Vec::new();
    let file = File::open(path).ok()?;
    file.take(18).read_to_end(&mut head).ok()?;
    zstd::zstd_safe::get_frame_content_size(&head).ok()?
}
