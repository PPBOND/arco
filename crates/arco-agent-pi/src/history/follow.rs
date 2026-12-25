//! Reads on where the last read of a session file ended. Only the index uses this: it needs the
//! text and the commands of the new records, and nothing of what it already has.

use std::{
    collections::{BTreeMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

use super::*;

/// What a session can hold open or have behind it. Beyond that it is read as a whole.
const OPEN_ITEMS: usize = 256;
const OPEN_BYTES: usize = 8 * 1024 * 1024;
const SEEN: usize = 256 * 1024;

/// What a full read would know after the same records, without the items it has given out.
pub struct Follower {
    /// The newest record. The next one has to name it as its parent.
    leaf: String,
    /// The hash of every record, item and call so far. Two that share one cost a full read.
    seen: HashSet<u64>,
    log: Log,
}

impl Follower {
    /// Reads a whole file, whose transcript is the one that opening the session gives. The
    /// follower is missing if two records have one id, if a command that is still open shares its
    /// id with another one, or if too much is open.
    pub fn start(bytes: &[u8]) -> Result<(Transcript, Option<Self>)> {
        let tree = Tree::read(bytes)?;
        let log = tree.log()?;
        let Some((newest, _)) = tree.rows.last() else {
            return Ok((log.finish(), None));
        };
        let mut follower = Self {
            leaf: newest.id.to_owned(),
            seen: HashSet::new(),
            log,
        };
        let mut unique = true;
        for (head, _) in &tree.rows {
            unique &= follower.first("record", head.id);
        }
        follower.first_items(0);
        // The index knows a call by its id alone.
        let (mut calls, mut twice) = (HashSet::new(), HashSet::new());
        for tool in follower.log.items.iter().filter_map(call) {
            if !calls.insert(tool.call_id.clone()) {
                twice.insert(tool.call_id.clone());
            }
        }
        let (transcript, follower) = follower.give();
        let follower = follower.filter(|follower| {
            let mut open = follower.log.items.iter().filter_map(call);
            unique && !open.any(|tool| twice.contains(&tool.call_id))
        });
        Ok((transcript, follower))
    }

    /// The entry of a session in a list, from the start of the file or its bytes.
    pub fn record(path: &Path, id: &str, bytes: &[u8]) -> Result<Option<SessionRecord>> {
        read_record(
            bytes,
            path,
            id,
            fs::metadata(path).map_or(0, |data| modified(&data)),
        )
    }

    /// The same entry after `bytes` were added, or nothing if they can have given it a new name.
    pub fn grown_record(
        path: &Path,
        before: &SessionRecord,
        bytes: &[u8],
    ) -> Option<SessionRecord> {
        let mut record = before.clone();
        let mut last = None;
        for line in records(bytes)? {
            if matches!(Head::read(line)?.kind, Kind::Session | Kind::SessionInfo) {
                return None;
            }
            last = Some(line);
        }
        match last {
            Some(last) => {
                let time = written(last).or_else(|| Some(modified(&fs::metadata(path).ok()?)));
                record.updated_at = time?;
            }
            None if !bytes.is_empty() => return None,
            None => {}
        }
        record.model = last_model(path);
        Some(record)
    }

    /// The items that `bytes` add or change, among them every command that is still open. Some
    /// items only stand for one that was given out before, because their time ends a command.
    ///
    /// Nothing comes back for a branch, half a line, or anything that belongs to an older item.
    pub fn read(mut self, bytes: &[u8]) -> Result<Option<(Transcript, Option<Self>)>> {
        let Some(records) = records(bytes) else {
            return Ok(None);
        };
        for line in records {
            arco_agent_api::blocking::check()?;
            let Some(head) = Head::read(line) else {
                return Ok(None);
            };
            if head.kind == Kind::Session
                || head.parent != Some(self.leaf.as_str())
                || !self.first("record", head.id)
            {
                return Ok(None);
            }
            self.leaf = head.id.to_owned();
            if head.kind == Kind::Other {
                continue;
            }
            let Ok(row) = serde_json::from_slice::<Value>(line) else {
                return Ok(None);
            };
            if self.repeats_a_call(&row["message"]) {
                return Ok(None);
            }
            let known = self.log.items.len();
            self.log.row(&head, &row);
            if !self.first_items(known) {
                return Ok(None);
            }
        }
        Ok(Some(self.give()))
    }

    fn first(&mut self, kind: &str, id: &str) -> bool {
        self.seen.insert(hash(kind, id))
    }

    /// Whether none of the items from `at` on, nor their calls, came before.
    fn first_items(&mut self, at: usize) -> bool {
        let seen = &mut self.seen;
        let mut first = true;
        for item in &self.log.items[at..] {
            first &= seen.insert(hash("item", &item.id));
            if let Some(tool) = call(item) {
                first &= seen.insert(hash("call", &tool.call_id));
            }
        }
        first
    }

    /// Some models number their calls from zero in every reply. The follower forgets a call once
    /// it has a result, so it cannot say which one is meant.
    fn repeats_a_call(&self, message: &Value) -> bool {
        let over = |id: Option<&str>| {
            id.is_some_and(|id| {
                self.seen.contains(&hash("call", id)) && !self.log.calls.pending(id)
            })
        };
        match string(message, "role") {
            Some("assistant") => {
                let blocks = message["content"].as_array().into_iter().flatten();
                blocks
                    .filter(|block| string(block, "type") == Some("toolCall"))
                    .any(|block| over(string(block, "id")))
            }
            Some("toolResult") => over(string(message, "toolCallId")),
            _ => false,
        }
    }

    /// Takes the items out as a full read shows them now. The log itself stays as it is before
    /// the end of the conversation, because the next record can continue the same turn.
    fn give(mut self) -> (Transcript, Option<Self>) {
        self.log.calls.forget_settled();
        let open = self.open_items();
        // Only a running call is written again. Whatever else comes back with the id of an item
        // has to count as a repeated one.
        let places = open.iter().enumerate().filter(|(_, item)| self.runs(item));
        let places = places.map(|(at, item)| (item.id.clone(), at)).collect();
        let items = std::mem::replace(&mut self.log.items, open);
        let places = std::mem::replace(&mut self.log.places, places);
        let mut now = self.log.clone();
        now.items = items;
        now.places = places;
        let items: usize = self.log.items.iter().map(size).sum();
        let running: usize = self.log.calls.running().map(size).sum();
        let error = self
            .log
            .ended
            .as_ref()
            .and_then(|(.., error)| error.as_ref());
        let error = error.map_or(0, String::len);
        let follows = !self.leaf.is_empty()
            && self.seen.len() <= SEEN
            && self.log.items.len() <= OPEN_ITEMS
            && items + running + error <= OPEN_BYTES;
        (now.finish(), follows.then_some(self))
    }

    fn runs(&self, item: &ItemDraft) -> bool {
        call(item).is_some_and(|tool| self.log.calls.pending(&tool.call_id))
    }

    /// The items that a later record can still change, each with the item whose time ends it. That
    /// is a call without a result, and the last command. One that no item of its own turn follows
    /// lasts as long as the session.
    fn open_items(&self) -> Vec<ItemDraft> {
        let items = &self.log.items;
        let mut kept = BTreeMap::new();
        let mut next = None;
        for (at, item) in items.iter().enumerate().rev() {
            if let Some(tool) = call(item)
                && (self.runs(item)
                    || starts_sessions(tool)
                        && next.is_none_or(|next: usize| items[next].turn_id != item.turn_id))
            {
                kept.insert(at, Some(tool));
                if let Some(next) = next {
                    kept.entry(next).or_insert(None);
                }
            }
            if item.ts.is_some() {
                next = Some(at);
            }
        }
        kept.into_iter()
            .map(|(at, tool)| ItemDraft {
                id: items[at].id.clone(),
                ts: items[at].ts,
                turn_id: items[at].turn_id.clone(),
                kind: match tool {
                    Some(tool) => ItemKind::ToolCall(brief(tool)),
                    None => ItemKind::Reasoning {
                        text: String::new(),
                        streaming: false,
                    },
                },
            })
            .collect()
    }
}

/// Every line, unless Pi is still writing the last one.
fn records(bytes: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    (bytes.is_empty() || bytes.ends_with(b"\n")).then(|| {
        let lines = bytes.split(|byte| *byte == b'\n').map(<[u8]>::trim_ascii);
        lines.filter(|line| !line.is_empty())
    })
}

fn call(item: &ItemDraft) -> Option<&ToolCall> {
    match &item.kind {
        ItemKind::ToolCall(tool) => Some(tool),
        _ => None,
    }
}

fn starts_sessions(tool: &ToolCall) -> bool {
    matches!(tool.kind, ToolKind::Execute | ToolKind::Agent)
}

/// Of a tool that starts no other session the index needs only the place, and its result can be
/// a picture of several megabytes.
fn brief(tool: &ToolCall) -> ToolCall {
    if starts_sessions(tool) {
        return tool.clone();
    }
    ToolCall {
        call_id: tool.call_id.clone(),
        kind: tool.kind,
        name: tool.name.clone(),
        title: String::new(),
        status: tool.status,
        input: None,
        output: None,
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: Vec::new(),
    }
}

fn size(item: &ItemDraft) -> usize {
    match &item.kind {
        ItemKind::ToolCall(_) => {
            serde_json::to_vec(&item.kind).map_or(usize::MAX / OPEN_ITEMS, |text| text.len())
        }
        _ => 0,
    }
}

fn hash(kind: &str, id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    (kind, id).hash(&mut hasher);
    hasher.finish()
}
