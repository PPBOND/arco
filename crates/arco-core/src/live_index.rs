use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};

use arco_proto::{Item, ItemKind, ThreadSummary, ToolKind, ToolStatus};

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

    fn observe_time(&mut self, index: usize, item: &Item, visited: &mut usize) {
        let stamp = item.ts.map(|ts| (item.turn_id.as_deref(), ts));
        if self
            .times
            .get(&index)
            .map(|(turn, ts)| (turn.as_deref(), *ts))
            == stamp
        {
            return;
        }
        if let Some(ts) = item.ts {
            self.times.insert(index, (item.turn_id.clone(), ts));
        } else {
            self.times.remove(&index);
        }
        // Positions arrive in order, so earlier timestamps and tools are already current.
        if !self.seed && !self.tools.is_empty() {
            let previous = self.times.range(..index).next_back().map_or(0, |(&i, _)| i);
            self.changed_calls.extend(
                self.tools
                    .range(previous.max(*visited)..index)
                    .map(|(_, tool)| tool.call.clone()),
            );
            *visited = index;
        }
    }

    fn observe_tool(
        &mut self,
        index: usize,
        item: &Item,
        shells: &mut HashSet<String>,
        reads: &mut Vec<(usize, String, arco_proto::ToolCall)>,
    ) {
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

    fn observe_message(&mut self, index: usize, item: &Item, delta: &mut Delta) {
        let text = message_text(&item.kind).unwrap_or_default();
        if matches!(item.kind, ItemKind::UserMessage { .. }) && !text.trim().is_empty() {
            self.users.insert(index);
            if self.users.first() == Some(&index) {
                self.prompt_changed = true;
                delta.prompt = Some(Some(prompt_prefix(&text)));
            }
        } else {
            self.prompt_changed |= self.users.first() == Some(&index);
            self.users.remove(&index);
        }
        // An empty patch also removes a body when the same ID changes kind.
        if !delta.replace || !text.trim().is_empty() {
            delta.messages.push(IndexedMessage {
                item_id: item.id.clone(),
                text: text.into_owned(),
            });
        }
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
        let mut delta = Delta {
            seed: self.seed,
            replace: self.seed && !partial,
            partial,
            ..Delta::default()
        };
        let reads = if self.seed {
            self.collect_changes(0..items.len(), items, updated_at, &mut delta)
        } else {
            self.collect_changes(pending.items.keys().copied(), items, updated_at, &mut delta)
        };
        let tools = self.changed_tools(items, native_children);
        delta.call_ids = self.changed_calls.clone();
        // Removing the first prompt can promote an unchanged message outside the patch.
        if delta.prompt.is_none() && (self.seed || self.prompt_changed) {
            delta.prompt = Some(
                self.users
                    .first()
                    .map(|&i| prompt_prefix(&message_text(&items[i].kind).unwrap_or_default())),
            );
        }
        Snapshot {
            tools,
            receipts: &mut self.receipts,
            reads,
            delta,
        }
    }

    fn collect_changes(
        &mut self,
        positions: impl ExactSizeIterator<Item = usize>,
        items: &[Item],
        updated_at: i64,
        delta: &mut Delta,
    ) -> Vec<(usize, String, arco_proto::ToolCall)> {
        let mut shells = HashSet::new();
        let mut visited = 0;
        let mut reads = Vec::new();
        if !delta.replace {
            delta.messages.reserve_exact(positions.len());
        }
        for index in positions {
            let item = &items[index];
            self.observe_time(index, item, &mut visited);
            self.observe_tool(index, item, &mut shells, &mut reads);
            self.observe_message(index, item, delta);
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
        &mut self,
        items: &[Item],
        native_children: &HashMap<String, Vec<String>>,
    ) -> Vec<ToolInput> {
        let input = |(&i, tool): (&usize, &Tool)| {
            let mut item = items[i].clone();
            if let ItemKind::ToolCall(tool) = &mut item.kind {
                tool.child_thread_ids = native_children
                    .get(&tool.call_id)
                    .cloned()
                    .unwrap_or_default();
            }
            let next = if tool.implicit_end {
                let next = self.times.range(i + 1..).next();
                if next.is_none_or(|(_, (turn, _))| *turn != item.turn_id) {
                    self.summary_end.insert(i);
                } else {
                    self.summary_end.remove(&i);
                }
                next.map(|(_, stamp)| stamp.clone())
            } else {
                None
            };
            let shell = tool
                .shell
                .as_ref()
                .filter(|key| self.by_shell[*key].len() == 1)
                .cloned();
            (i, item, next, shell)
        };
        if self.seed {
            return self.tools.iter().map(input).collect();
        }
        // Each position belongs to one call ID, even when that ID has multiple items.
        let mut selected: Vec<_> = self
            .changed_calls
            .iter()
            .filter_map(|id| self.by_call.get(id))
            .flatten()
            .collect();
        selected.sort_unstable();
        selected
            .into_iter()
            .map(|i| (i, &self.tools[i]))
            .map(input)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{ContentBlock, ToolCall};

    fn item(ordinal: u64, kind: ItemKind) -> Item {
        Item {
            id: ordinal.to_string(),
            ordinal,
            ts: Some(ordinal as i64 * 1000),
            turn_id: None,
            kind,
        }
    }

    fn project(cache: &mut Cache, items: &[Item], changed: &[usize], updated_at: i64) -> Delta {
        let mut pending = Pending::default();
        for &index in changed {
            pending.item(index, true);
        }
        let mut summary = crate::sessions::new_summary("codex", "live", "Live".into(), None);
        summary.updated_at = updated_at;
        cache
            .snapshot(0, false, updated_at, items, &HashMap::new(), &pending)
            .project(&summary)
            .unwrap()
    }

    #[test]
    fn implicit_end_tracks_timestamp_edits_and_retries() {
        let mut cache = Cache::default();
        let call = ToolCall {
            call_id: "run".into(),
            kind: ToolKind::Execute,
            name: None,
            title: "wrapper".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content: vec![],
            locations: vec![],
            child_thread_ids: vec![],
        };
        let mut items = [
            item(1, ItemKind::ToolCall(call)),
            item(2, ItemKind::user(vec![])),
            item(3, ItemKind::user(vec![])),
        ];
        assert!(project(&mut cache, &items, &[], 20_000).calls.is_empty());
        cache.committed();

        // With neither timestamp left, only the summary can end the command.
        items[1].ts = None;
        items[2].ts = None;
        for _ in 0..2 {
            let delta = project(&mut cache, &items, &[2, 1], 20_000);
            assert_eq!(delta.calls.len(), 1);
            assert_eq!(delta.calls[0].id, "run");
        }
        cache.committed();
        let shortened = project(&mut cache, &items, &[], 3000);
        assert!(shortened.call_ids.contains("run"));
        assert!(shortened.calls.is_empty());
        cache.committed();

        items[2].ts = Some(20_000);
        assert_eq!(project(&mut cache, &items, &[2], 20_000).calls.len(), 1);
        cache.committed();
        assert!(project(&mut cache, &items, &[], 21_000).call_ids.is_empty());
    }

    #[test]
    fn first_prompt_moves_to_an_unchanged_message_and_survives_retry() {
        let mut cache = Cache::default();
        let text = |s: &str| ContentBlock::Text { text: s.into() };
        let mut items = [
            item(1, ItemKind::user(vec![text("one"), text("two")])),
            item(2, ItemKind::user(vec![text("next")])),
        ];
        let seed = project(&mut cache, &items, &[], 2000);
        assert_eq!(seed.prompt, Some(Some("one\ntwo".into())));
        assert_eq!(seed.messages[0].text, "one\ntwo");
        cache.committed();

        items[0].kind = ItemKind::user(vec![text(" "), text("")]);
        for _ in 0..2 {
            let patch = project(&mut cache, &items, &[0], 2000);
            assert_eq!(patch.prompt, Some(Some("next".into())));
            assert_eq!(patch.messages.len(), 1);
            assert!(patch.messages[0].text.trim().is_empty());
        }
        cache.committed();
        items[1].kind = ItemKind::user(vec![]);
        assert_eq!(project(&mut cache, &items, &[1], 2000).prompt, Some(None));
    }
}
