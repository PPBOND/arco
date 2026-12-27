//! Sparse checkpoints for independent text turns. Index only rows for which a
//! user boundary resets all replay state. Tools, sidechains, rewinds, duplicate
//! identifiers and incomplete lines stay with the authoritative replay reader.
use super::*;
use arco_agent_api::{HistoryView, async_trait};
use arco_proto::{Item, rpc::ThreadItemsResult};
use serde_json::value::RawValue;
use std::{borrow::Cow, sync::Arc};

const MIN_SIZE: u64 = 256 * 1024;
const STRIDE: usize = 16;
const MAX_ROWS: usize = 500_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    uuid: Option<&'a str>,
    #[serde(borrow)]
    message: Option<Message<'a>>,
    #[serde(alias = "parent_tool_use_id", alias = "parentToolUseID")]
    parent_tool_use_id: Option<&'a str>,
    is_sidechain: Option<bool>,
    is_synthetic: Option<bool>,
    is_meta: Option<bool>,
    is_visible_in_transcript_only: Option<bool>,
    is_compact_summary: Option<bool>,
    is_replay: Option<bool>,
    api_block_index: Option<usize>,
}

#[derive(Deserialize)]
struct Message<'a> {
    id: Option<&'a str>,
    #[serde(borrow)]
    content: &'a RawValue,
    usage: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    text: &'a RawValue,
}

#[derive(Default)]
struct Builder {
    rows: HashSet<String>,
    messages: HashSet<String>,
    usage: HistoryUsage,
    checkpoints: Vec<(usize, u64)>,
    items: usize,
    turns: usize,
    assistant: bool,
}

impl Builder {
    fn push(&mut self, line: &[u8], offset: u64) -> Option<()> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return Some(());
        }
        let row: Row<'_> = serde_json::from_slice(line).ok()?;
        if matches!(
            row.kind,
            "file-history-snapshot"
                | "queue-operation"
                | "progress"
                | "summary"
                | "custom-title"
                | "ai-title"
                | "tools-used"
                | "derived-from"
                | "relocated"
                | "session-instructions"
                | "agent-name"
                | "agent-color"
        ) {
            return Some(());
        }
        if row.parent_tool_use_id.is_some()
            || row.api_block_index.is_some()
            || [
                row.is_sidechain,
                row.is_synthetic,
                row.is_meta,
                row.is_visible_in_transcript_only,
                row.is_compact_summary,
                row.is_replay,
            ]
            .contains(&Some(true))
            || !has_type(line, |v| v == row.kind.as_bytes())
        {
            return None;
        }
        let id = row.uuid?;
        if self.rows.len() >= MAX_ROWS || !identifier(id) || !self.rows.insert(id.into()) {
            return None;
        }
        let message = row.message?;
        match row.kind {
            "user" => {
                let text: Cow<'_, str> = serde_json::from_str(message.content.get()).ok()?;
                // Injected command notices do not necessarily start a turn.
                if text.trim_start().starts_with(['<', '[']) {
                    return None;
                }
                self.finish_turn();
                if self.turns.is_multiple_of(STRIDE) {
                    self.checkpoints.push((self.items, offset));
                }
                self.turns += 1;
                self.items += 1;
            }
            "assistant" if self.turns > 0 => {
                let key = message.id.unwrap_or(id);
                if !identifier(key) || key == "turn" || !self.messages.insert(key.into()) {
                    return None;
                }
                let blocks: Vec<Block<'_>> = serde_json::from_str(message.content.get()).ok()?;
                if blocks.is_empty()
                    || blocks
                        .iter()
                        .any(|b| b.kind != "text" || !b.text.get().starts_with('"'))
                {
                    return None;
                }
                self.items += blocks.len();
                self.assistant = true;
                if message.usage.is_some() {
                    self.usage
                        .assistant(&serde_json::from_slice(line).ok()?, true);
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn finish_turn(&mut self) {
        if std::mem::take(&mut self.assistant) {
            self.items += 1;
        }
    }
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.contains(':')
}

#[derive(PartialEq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}
impl Stamp {
    fn read(path: &Path) -> io::Result<Self> {
        let meta = path.metadata()?;
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
        })
    }
}

struct Pages {
    path: PathBuf,
    stamp: Stamp,
    checkpoints: Vec<(usize, u64)>,
    usage: ThreadUsage,
    // One small page per active view, never the body of the whole session.
    tail: std::sync::OnceLock<ThreadItemsResult>,
}

type View = Arc<dyn HistoryView>;
type Building = tokio::sync::OnceCell<Option<View>>;

/// Coalesce only overlapping scans of the same native session on this adapter.
/// No caller owns another caller's cancellation, and an idle slot retains no view.
#[derive(Default)]
pub(crate) struct ViewRequests(Mutex<HashMap<String, std::sync::Weak<Building>>>);
impl ViewRequests {
    pub(crate) async fn get(&self, root: &Path, id: &str) -> Result<Option<View>> {
        validate_id(id)?;
        let slot = {
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            all.retain(|_, entry| entry.strong_count() > 0);
            let entry = all.entry(id.to_owned()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let slot = Arc::new(Building::new());
                *entry = Arc::downgrade(&slot);
                slot
            })
        };
        slot.get_or_try_init(|| {
            let root = root.to_owned();
            let id = id.to_owned();
            crate::disk(move || view(&root, &id))
        })
        .await
        .cloned()
    }
}

fn view(root: &Path, id: &str) -> Result<Option<Arc<dyn HistoryView>>> {
    let Some(path) = locate(root, id)? else {
        return Ok(None);
    };
    // A file that is being replaced or is unsupported is re-read by the full reader.
    let Some(view) = Pages::build(path).ok().flatten() else {
        arco_agent_api::blocking::check()?;
        return Ok(None);
    };
    Ok(Some(Arc::new(view)))
}

impl Pages {
    fn build(path: PathBuf) -> io::Result<Option<Self>> {
        let stamp = Stamp::read(&path)?;
        if stamp.len < MIN_SIZE || path.with_extension("").join("subagents").try_exists()? {
            return Ok(None);
        }
        let file = File::open(&path)?;
        let mut input = BufReader::with_capacity(
            65536,
            arco_agent_api::blocking::Reader(file.take(stamp.len)),
        );
        let mut index = Builder::default();
        let mut line = Vec::new();
        let mut offset = 0;
        while offset < stamp.len {
            arco_agent_api::blocking::check_io()?;
            line.clear();
            input.read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") || index.push(&line, offset).is_none() {
                return Ok(None);
            }
            offset += line.len() as u64;
        }
        index.finish_turn();
        if index.items == 0 {
            return Ok(None);
        }
        index.checkpoints.push((index.items, offset));
        Ok(Some(Self {
            path,
            stamp,
            checkpoints: index.checkpoints,
            usage: index.usage.finish(),
            tail: std::sync::OnceLock::new(),
        }))
    }

    fn current(&self) -> bool {
        Stamp::read(&self.path).is_ok_and(|s| s == self.stamp)
            && matches!(
                self.path.with_extension("").join("subagents").try_exists(),
                Ok(false)
            )
    }

    /// Replay complete groups with the same parser as a full open. Only then
    /// slice at the requested item boundaries, including synthetic turn ends.
    fn read(&self, before: u64, limit: usize) -> io::Result<Option<ThreadItemsResult>> {
        if !self.current() {
            return Ok(None);
        }
        let total = self.checkpoints.last().unwrap().0;
        let end = before.saturating_sub(1).min(total as u64) as usize;
        let start = end.saturating_sub(limit);
        if start == end {
            return Ok(Some(ThreadItemsResult {
                seq: None,
                items: vec![],
                has_more: start > 0,
            }));
        }
        if end == total
            && let Some(tail) = self.tail.get()
            && tail.items.len() >= end - start
        {
            return Ok(Some(ThreadItemsResult {
                seq: None,
                items: tail.items[tail.items.len() - (end - start)..].to_vec(),
                has_more: start > 0,
            }));
        }
        let (base, from) =
            self.checkpoints[self.checkpoints.partition_point(|&(at, _)| at <= start) - 1];
        let (stop, to) = self.checkpoints[self.checkpoints.partition_point(|&(at, _)| at < end)];
        let file = File::open(&self.path)?;
        let mut replay = HistoryTranscript::new();
        let mut events = Vec::new();
        let (complete, _) =
            scan_range(&file, from, to, |line| replay.row(line, None, &mut events))?;
        replay.timeline.finish_history_turn(&mut events);
        replay.apply(&mut events);
        if complete != to || replay.items.len() != stop - base || !self.current() {
            return Ok(None);
        }
        let items = replay
            .items
            .into_iter()
            .skip(start - base)
            .take(end - start)
            .enumerate()
            .map(|(idx, draft)| Item {
                id: draft.id,
                ordinal: (start + idx + 1) as u64,
                ts: draft.ts,
                turn_id: draft.turn_id,
                kind: draft.kind,
            })
            .collect();
        let page = ThreadItemsResult {
            seq: None,
            items,
            has_more: start > 0,
        };
        if end == total
            && start > 0
            && limit <= 64
            && to - from <= 128 * 1024
            && self.tail.get().is_none()
        {
            let _ = self.tail.set(page.clone());
        }
        Ok(Some(page))
    }
}

#[async_trait]
impl HistoryView for Pages {
    async fn page(self: Arc<Self>, before: u64, limit: usize) -> Result<Option<ThreadItemsResult>> {
        crate::disk(move || self.read(before, limit).map_err(io_error)).await
    }
    fn usage(&self) -> ThreadUsage {
        self.usage.clone()
    }
    fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + self.checkpoints.capacity() * size_of::<(usize, u64)>()
            + self.path.capacity()
            // Reserve before first use, since the actor memoizes its size.
            + 192 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let path = project.join(format!("{ID}.jsonl"));
        let mut text = String::new();
        for i in 0..121 {
            let user = json!({"type":"user","uuid":format!("u{i}"),"message":{"content":format!("question {i}")}});
            let answer = json!({"type":"assistant","uuid":format!("a{i}"),"timestamp":"2026-10-03T09:15:21Z","message":{
                "id":format!("msg-{i}"),"usage":{"input_tokens":11,"output_tokens":3},
                "content":[{"type":"text","text":"ü".repeat(1200)},{"type":"text","text":format!("answer {i}")}]}});
            text.push_str(&format!("{user}\n{answer}\n"));
        }
        fs::write(&path, text).unwrap();
        (dir, path)
    }

    #[test]
    fn sparse_pages_match_full_replay_across_turn_boundaries() {
        let (dir, path) = fixture();
        let full = read(dir.path(), ID, &Cache::disabled()).unwrap();
        let view = Pages::build(path.clone()).unwrap().unwrap();
        assert_eq!(view.usage, full.usage);
        let mut cursor = u64::MAX;
        let mut end = full.items.len();
        while end > 0 {
            let page = view.read(cursor, 37).unwrap().unwrap();
            let start = end.saturating_sub(37);
            assert_eq!(page.items.len(), end - start);
            assert_eq!(page.has_more, start > 0);
            for (i, (item, draft)) in page.items.iter().zip(&full.items[start..end]).enumerate() {
                assert_eq!(item.ordinal, (start + i + 1) as u64);
                assert_eq!(
                    (&item.id, item.ts, &item.turn_id),
                    (&draft.id, draft.ts, &draft.turn_id)
                );
                assert_eq!(
                    serde_json::to_value(&item.kind).unwrap(),
                    serde_json::to_value(&draft.kind).unwrap()
                );
            }
            cursor = page.items[0].ordinal;
            end = start;
        }
        assert!(view.read(1, 5).unwrap().unwrap().items.is_empty());
        assert!(view.tail.get().is_some());
        let smaller = view.read(u64::MAX, 4).unwrap().unwrap();
        assert_eq!(smaller.items.len(), 4);
        assert_eq!(smaller.items[3].ordinal, full.items.len() as u64);
        fs::write(&path, b"replaced").unwrap();
        assert!(view.read(50, 10).unwrap().is_none());
    }

    #[test]
    fn unsafe_boundaries_use_full_replay() {
        use std::io::Write;
        for row in [
            json!({"type":"user","uuid":"u1","message":{"content":"duplicate"}}),
            json!({"type":"user","uuid":"cmd","message":{"content":"<system-reminder>ignore</system-reminder>"}}),
            json!({"type":"last-prompt","rewound":true,"cutUuid":"u3"}),
            json!({"type":"assistant","uuid":"tool","message":{"content":[{"type":"tool_use","id":"call"}]}}),
        ] {
            let (_dir, path) = fixture();
            writeln!(
                fs::OpenOptions::new().append(true).open(&path).unwrap(),
                "{row}"
            )
            .unwrap();
            assert!(Pages::build(path).unwrap().is_none());
        }
        let (_dir, path) = fixture();
        fs::create_dir_all(path.with_extension("").join("subagents")).unwrap();
        assert!(Pages::build(path).unwrap().is_none());
    }
}
