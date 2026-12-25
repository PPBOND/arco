use super::{
    Instant, ItemKind, MessageSearch, Result, Thread, ThreadEvent, ThreadFindResult,
    ThreadItemsResult, ThreadOpenResult, ThreadUsage, Timeline, message_text,
};

use crate::transcript::page::{ToolOutput, summarize_tools};

impl Thread {
    pub(crate) fn is_tool(&self, id: &str) -> bool {
        let state = self.state.lock().unwrap();
        state
            .by_id
            .get(id)
            .is_some_and(|&index| matches!(state.items[index].kind, ItemKind::ToolCall(_)))
    }
    // Preserve the actual tail cursor independently of the filtered evidence.
    pub(crate) fn meter_snapshot(&self, limit: usize, proof: bool) -> (ThreadOpenResult, u64) {
        let state = self.state.lock().unwrap();
        let tail = &state.items[state.items.len().saturating_sub(limit)..];
        let first = tail.last().map_or(0, |i| i.ordinal.saturating_add(1));
        let items = tail
            .iter()
            .filter(|i| {
                matches!(i.kind, ItemKind::TurnEnd { .. })
                    || (proof && matches!(i.kind, ItemKind::UserMessage { .. }))
            })
            .cloned()
            .collect();
        let mut thread = state.summary.clone();
        if let Some(o) = state
            .options
            .iter()
            .find(|o| o.category == arco_proto::ConfigCategory::Model)
        {
            thread.model = Some(o.current_value.clone());
        }
        let usage = ThreadUsage {
            last_turn: state.usage.last_turn.clone(),
            total: state.usage.total.clone(),
            ..Default::default()
        };
        (
            ThreadOpenResult {
                thread,
                items,
                pending_requests: vec![],
                has_more: state.items.len() > limit,
                seq: state.seq,
                options: vec![],
                commands: vec![],
                queue: vec![],
                usage,
            },
            first,
        )
    }

    pub(crate) fn snapshot(&self, limit: Option<u32>) -> ThreadOpenResult {
        self.snapshot_with_page(limit, None, ToolOutput::Full, true)
    }

    pub(super) fn snapshot_with_page(
        &self,
        limit: Option<u32>,
        stored: Option<ThreadItemsResult>,
        output: ToolOutput,
        include_idle_settings: bool,
    ) -> ThreadOpenResult {
        let mut state = self.state.lock().unwrap();
        state.last_access = Instant::now();
        let page = match stored.filter(|_| state.paged_history) {
            Some(mut page) => {
                for item in &mut page.items {
                    state.decorate(&mut item.kind);
                }
                if output == ToolOutput::Summary {
                    summarize_tools(&mut page.items);
                }
                page
            }
            None => state.page(state.items.len(), limit, output),
        };
        let thread = self.core().overlay(state.summary.clone());
        // Opens resolve dormant settings against the detected adapter version.
        // Avoid cloning entire model catalogues just to immediately replace them.
        let (options, commands) = if thread.live || include_idle_settings {
            (state.options.clone(), state.commands.clone())
        } else {
            (Vec::new(), Vec::new())
        };
        ThreadOpenResult {
            thread,
            items: page.items,
            pending_requests: state.pending_requests(),
            has_more: page.has_more,
            seq: state.seq,
            options,
            commands,
            usage: state.usage.clone(),
            queue: state.queue.iter().cloned().collect(),
        }
    }

    pub(super) async fn read_page(
        &self,
        before: u64,
        limit: usize,
        snapshot_seq: Option<u64>,
        defer: bool,
    ) -> Result<Option<ThreadItemsResult>> {
        let (summary, view) = {
            let mut state = self.state.lock().unwrap();
            state.check_history_seq(snapshot_seq)?;
            if !state.paged_history {
                return Ok(None);
            }
            state.last_access = Instant::now();
            (state.summary.clone(), state.history_view.clone())
        };
        let result = match view {
            Some(view) => view.page(before, limit).await?,
            None => {
                self.core()
                    .read_history_page(&summary, before, limit, defer)
                    .await
            }
        };
        let Some(mut page) = result else {
            return Ok(None);
        };
        let state = self.state.lock().unwrap();
        state.check_history_seq(snapshot_seq)?;
        if !state.paged_history {
            return Ok(None);
        }
        for item in &mut page.items {
            state.decorate(&mut item.kind);
        }
        Ok(Some(page))
    }

    /// Whether the conversation is shown from Arco's copy and its agent was not asked yet.
    pub(super) fn unconfirmed(&self) -> bool {
        self.state.lock().unwrap().unconfirmed
    }

    /// Reads the whole history from its owner, for a conversation of which only a page or Arco's
    /// copy was loaded.
    pub(super) async fn materialize_history(&self) -> Result<()> {
        let needed = |state: &Timeline| state.paged_history || state.unconfirmed;
        if !needed(&self.state.lock().unwrap()) {
            return Ok(());
        }
        let _operation = self.operations.lock().await;
        let summary = {
            let state = self.state.lock().unwrap();
            if !needed(&state) {
                return Ok(());
            }
            state.summary.clone()
        };
        let core = self.core();
        let registry = core.registry();
        let agent = registry.get(&summary.agent_id)?;
        let transcript = core
            .user_agent_call_on(&registry, &summary.agent_id, || {
                core.read_history_items(&agent, &summary)
            })
            .await?;
        let (mut state, activity) = self.state_for_summary(&core, None);
        let changes = if std::mem::take(&mut state.paged_history) {
            state.rebuild(transcript);
            None
        } else if state.unconfirmed {
            state.confirm(transcript)
        } else {
            return Ok(());
        };
        for event in changes.unwrap_or_else(|| {
            let thread = core.overlay_observed(state.summary.clone(), activity.as_ref());
            vec![ThreadEvent::Summary { thread }]
        }) {
            state.emit(&core, event);
        }
        Ok(())
    }

    pub(crate) fn items(
        &self,
        before: u64,
        limit: Option<u32>,
        snapshot_seq: Option<u64>,
        output: impl Into<ToolOutput>,
    ) -> Result<ThreadItemsResult> {
        let mut state = self.state.lock().unwrap();
        state.check_history_seq(snapshot_seq)?;
        state.last_access = Instant::now();
        Ok(state.page(
            state.items.partition_point(|item| item.ordinal < before),
            limit,
            output,
        ))
    }

    pub(crate) fn find(&self, query: &str) -> ThreadFindResult {
        let Some(mut search) = MessageSearch::new(query) else {
            return ThreadFindResult {
                matches: Vec::new(),
            };
        };
        // Searching the texts in place holds the lock for less time than copying them out did.
        let state = self.state.lock().unwrap();
        let matches = state
            .items
            .iter()
            .filter_map(|item| {
                let text = message_text(&item.kind)?;
                search.find(&item.id, item.ordinal, &text)
            })
            .collect();
        ThreadFindResult { matches }
    }
}
