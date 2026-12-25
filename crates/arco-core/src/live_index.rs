use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};

use arco_proto::{ContentBlock, Item, ItemKind, ThreadSummary, ToolKind, ToolStatus};

use crate::links::{Call, IndexedMessage, Projection, background_shell, shell_reference};
use crate::transcript::{message_text, prompt_prefix};

#[derive(Default)]
pub(crate) struct Pending {
    pub revision: u64,
    items: BTreeMap<usize, u64>,
    pub summary: Option<u64>,
    pub options: Option<u64>,
    ready: Option<u64>,
    tail: Option<(u64, Instant)>,
}

impl Pending {
    fn next(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    pub fn summary(&mut self) {
        self.summary = Some(self.next());
    }

    pub fn options(&mut self) {
        self.options = Some(self.next());
    }

    pub fn reset_items(&mut self) {
        self.items.clear();
        self.ready = None;
        self.tail = None;
        self.next();
    }

    pub fn request_body(&mut self) {
        self.ready = Some(self.next());
    }

    pub fn has_tail(&self) -> bool {
        self.tail.is_some()
    }

    pub fn item(&mut self, index: usize, immediate: bool) {
        let revision = self.next();
        self.items.insert(index, revision);
        if immediate {
            self.ready = Some(revision);
        } else {
            self.tail = Some((revision, Instant::now()));
        }
    }

    pub fn has_body(&self) -> bool {
        self.ready.is_some() || self.tail.is_some()
    }

    pub fn any(&self) -> bool {
        self.has_body() || self.summary.is_some() || self.options.is_some()
    }

    pub fn body_ready(&self, force: bool, idle: Duration) -> bool {
        self.ready.is_some()
            || self
                .tail
                .is_some_and(|(_, at)| force || at.elapsed() >= idle)
    }

    pub fn committed(&mut self, revision: u64, body: bool) {
        self.summary.take_if(|v| *v <= revision);
        self.options.take_if(|v| *v <= revision);
        if body {
            self.ready.take_if(|v| *v <= revision);
            self.tail.take_if(|(v, _)| *v <= revision);
            self.items.retain(|_, v| *v > revision);
        }
    }
}

#[derive(Default)]
pub(crate) struct Delta {
    pub seed: bool,
    pub replace: bool,
    pub partial: bool,
    pub messages: Vec<IndexedMessage>,
    pub prompt: Option<Option<String>>,
    pub call_ids: HashSet<String>,
    pub calls: Vec<Call>,
}

type Timestamp = (Option<String>, i64);
type ToolInput = (usize, Item, Option<Timestamp>, Option<String>);

// A long-running shell can have thousands of polls. Keep only the positions
// that reported each child ID so edits can retract evidence without replay.
#[derive(Default)]
struct Receipts {
    reads: HashMap<usize, (String, Vec<String>)>,
    ids: HashMap<String, Positions>,
}

impl Receipts {
    fn remove(&mut self, index: usize) -> Option<String> {
        let (shell, ids) = self.reads.remove(&index)?;
        if let Some(entries) = self.ids.get_mut(&shell) {
            for id in ids {
                remove_position(entries, &id, index);
            }
            if entries.is_empty() {
                self.ids.remove(&shell);
            }
        }
        Some(shell)
    }

    fn record(&mut self, index: usize, shell: String, tool: &arco_proto::ToolCall) {
        let mut ids = Vec::new();
        crate::links::output_ids(tool, false, &mut ids);
        if ids.is_empty() {
            return;
        }
        ids.sort_unstable();
        ids.dedup();
        let entries = self.ids.entry(shell.clone()).or_default();
        for id in &ids {
            entries.entry(id.clone()).or_default().insert(index);
        }
        self.reads.insert(index, (shell, ids));
    }

    fn after(&self, shell: &str, index: usize) -> Vec<String> {
        self.ids
            .get(shell)
            .into_iter()
            .flatten()
            .filter(|(_, reads)| reads.last().is_some_and(|&last| last > index))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

pub(crate) struct Snapshot<'a> {
    receipts: &'a mut Receipts,
    reads: Vec<(usize, String, arco_proto::ToolCall)>,
    delta: Delta,
    tools: Vec<ToolInput>,
}

impl Snapshot<'_> {
    pub fn project(mut self, summary: &ThreadSummary) -> arco_agent_api::Result<Delta> {
        for (index, shell, tool) in self.reads {
            arco_agent_api::blocking::check()?;
            self.receipts.record(index, shell, &tool);
        }
        let entries = self.tools.iter().rev().map(|(index, item, next, shell)| {
            (
                item.id.as_str(),
                &item.kind,
                item.ts,
                item.turn_id.as_deref(),
                next.as_ref().map(|(turn, ts)| (turn.as_deref(), *ts)),
                shell
                    .as_deref()
                    .map(|name| self.receipts.after(name, *index))
                    .unwrap_or_default(),
            )
        });
        let projection = Projection::from_entries(summary, entries, None);
        arco_agent_api::blocking::check()?;
        self.delta.calls = projection
            .calls
            .into_iter()
            .filter(|call| self.delta.call_ids.contains(&call.id))
            .collect();
        Ok(self.delta)
    }
}

struct Tool {
    call: String,
    shell: Option<String>,
    implicit_end: bool,
}

impl Tool {
    fn from(item: &ItemKind) -> Option<Self> {
        let ItemKind::ToolCall(tool) = item else {
            return None;
        };
        if !matches!(tool.kind, ToolKind::Execute | ToolKind::Agent) {
            return None;
        }
        let shell = (tool.kind == ToolKind::Execute)
            .then(|| background_shell(tool))
            .flatten();
        Some(Self {
            call: tool.call_id.clone(),
            shell: shell.map(str::to_owned),
            implicit_end: shell.is_none()
                && !matches!(tool.status, ToolStatus::Pending | ToolStatus::InProgress)
                && !tool
                    .input
                    .as_ref()
                    .is_some_and(|v| v["completedAtMs"].is_i64()),
        })
    }
}

type Positions = HashMap<String, BTreeSet<usize>>;

fn remove_position(positions: &mut Positions, key: &str, index: usize) {
    if let Some(entries) = positions.get_mut(key) {
        entries.remove(&index);
        if entries.is_empty() {
            positions.remove(key);
        }
    }
}

// Only ordinals, IDs and timing dependencies survive a successful write. The timeline owns
// the text and tool payloads. Failed transactions retain their invalidations until commit.
#[derive(Default)]
pub(crate) struct Cache {
    source: Option<u64>,
    seed: bool,
    updated: Option<i64>,
    times: BTreeMap<usize, Timestamp>,
    users: BTreeSet<usize>,
    tools: BTreeMap<usize, Tool>,
    by_call: Positions,
    by_shell: Positions,
    receipts: Receipts,
    summary_end: BTreeSet<usize>,
    changed_calls: HashSet<String>,
    prompt_changed: bool,
}

impl Cache {
    pub fn committed(&mut self) {
        self.seed = false;
        self.changed_calls = HashSet::new();
        self.prompt_changed = false;
    }

    fn observe(
        &mut self,
        index: usize,
        items: &[Item],
        shells: &mut HashSet<String>,
        timed: &mut BTreeSet<usize>,
        reads: &mut Vec<(usize, String, arco_proto::ToolCall)>,
    ) {
        let item = &items[index];
        self.observe_user(item, index);

        let stamp = item.ts.map(|ts| (item.turn_id.as_deref(), ts));
        if self
            .times
            .get(&index)
            .map(|(turn, ts)| (turn.as_deref(), *ts))
            != stamp
        {
            if let Some(ts) = item.ts {
                self.times.insert(index, (item.turn_id.clone(), ts));
            } else {
                self.times.remove(&index);
            }
            timed.insert(index);
        }
        if let Some(old) = self.tools.remove(&index) {
            self.summary_end.remove(&index);
            remove_position(&mut self.by_call, &old.call, index);
            self.changed_calls.insert(old.call);
            if let Some(shell) = old.shell {
                remove_position(&mut self.by_shell, &shell, index);
                shells.insert(shell);
            }
        }
        if let Some(shell) = self.receipts.remove(index) {
            shells.insert(shell);
        }
        if let ItemKind::ToolCall(tool) = &item.kind
            && let Some(shell) = shell_reference(tool)
        {
            shells.insert(shell.to_owned());
            reads.push((index, shell.to_owned(), tool.clone()));
            return;
        }
        if let Some(tool) = Tool::from(&item.kind) {
            self.changed_calls.insert(tool.call.clone());
            self.by_call
                .entry(tool.call.clone())
                .or_default()
                .insert(index);
            if let Some(shell) = &tool.shell {
                self.by_shell
                    .entry(shell.clone())
                    .or_default()
                    .insert(index);
                shells.insert(shell.clone());
            }
            self.tools.insert(index, tool);
        }
    }

    fn observe_user(&mut self, item: &arco_proto::Item, index: usize) {
        let first = self.users.first().copied();
        let user = matches!(&item.kind, ItemKind::UserMessage { content, .. } if content.iter().any(|part| matches!(part, ContentBlock::Text { text } if !text.trim().is_empty())));
        if user {
            self.users.insert(index);
        } else {
            self.users.remove(&index);
        }
        self.prompt_changed |= first != self.users.first().copied() || first == Some(index);
    }

    pub fn snapshot(
        &mut self,
        source: u64,
        partial: bool,
        updated_at: i64,
        items: &[Item],
        native_children: &HashMap<String, Vec<String>>,
        pending: &Pending,
    ) -> Snapshot<'_> {
        if self.source != Some(source) {
            *self = Self {
                source: Some(source),
                seed: true,
                ..Self::default()
            };
        }
        let positions: Vec<_> = if self.seed {
            (0..items.len()).collect()
        } else {
            pending.items.keys().copied().collect()
        };
        let reads = self.update_affected_calls(&positions, items, updated_at);
        let tools = self.changed_tools(items, native_children);
        let prompt = (self.seed || self.prompt_changed).then(|| {
            self.users
                .first()
                .map(|&i| prompt_prefix(&message_text(&items[i].kind).unwrap_or_default()))
        });
        let messages = positions
            .into_iter()
            .filter_map(|i| {
                let item = &items[i];
                let text = message_text(&item.kind).unwrap_or_default();
                // An empty patch also removes a body when the same ID changes kind.
                (!self.seed || partial || !text.trim().is_empty()).then(|| IndexedMessage {
                    item_id: item.id.clone(),
                    text: text.into_owned(),
                })
            })
            .collect();
        Snapshot {
            tools,
            receipts: &mut self.receipts,
            reads,
            delta: Delta {
                seed: self.seed,
                replace: self.seed && !partial,
                partial,
                prompt,
                messages,
                call_ids: self.changed_calls.clone(),
                calls: Vec::new(),
            },
        }
    }

    fn update_affected_calls(
        &mut self,
        positions: &[usize],
        items: &[Item],
        updated_at: i64,
    ) -> Vec<(usize, String, arco_proto::ToolCall)> {
        let mut shells = HashSet::new();
        let mut timed = BTreeSet::new();
        let mut affected = BTreeSet::new();
        let mut reads = Vec::new();
        for &index in positions {
            self.observe(index, items, &mut shells, &mut timed, &mut reads);
            if self.tools.contains_key(&index) {
                affected.insert(index);
            }
        }
        let mut visited = 0;
        for index in timed {
            let previous = self.times.range(..index).next_back().map_or(0, |(&i, _)| i);
            affected.extend(
                self.tools
                    .range(previous.max(visited)..index)
                    .map(|(&i, _)| i),
            );
            visited = index;
        }
        for i in affected {
            let tool = &self.tools[&i];
            let next = self.times.range(i + 1..).next();
            if tool.implicit_end && next.is_none_or(|(_, (turn, _))| *turn != items[i].turn_id) {
                self.summary_end.insert(i);
            } else {
                self.summary_end.remove(&i);
            }
            self.changed_calls.insert(tool.call.clone());
        }
        if self.updated != Some(updated_at) {
            self.updated = Some(updated_at);
            self.changed_calls
                .extend(self.summary_end.iter().map(|i| self.tools[i].call.clone()));
        }
        for shell in shells {
            if let Some(group) = self.by_shell.get(&shell) {
                self.changed_calls
                    .extend(group.iter().map(|i| self.tools[i].call.clone()));
            }
        }
        reads
    }

    fn changed_tools(
        &self,
        items: &[Item],
        native_children: &HashMap<String, Vec<String>>,
    ) -> Vec<ToolInput> {
        let mut selected = BTreeSet::new();
        for id in &self.changed_calls {
            if let Some(group) = self.by_call.get(id) {
                selected.extend(group.iter().copied());
            }
        }
        selected
            .into_iter()
            .map(|i| {
                let mut item = items[i].clone();
                if let ItemKind::ToolCall(tool) = &mut item.kind {
                    tool.child_thread_ids = native_children
                        .get(&tool.call_id)
                        .cloned()
                        .unwrap_or_default();
                }
                let next = self
                    .times
                    .range(i + 1..)
                    .next()
                    .map(|(_, stamp)| stamp.clone());
                let shell = self.tools[&i]
                    .shell
                    .as_ref()
                    .filter(|key| self.by_shell[*key].len() == 1)
                    .cloned();
                (i, item, next, shell)
            })
            .collect()
    }
}
