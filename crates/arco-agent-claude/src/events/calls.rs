use super::*;

impl Timeline {
    pub(super) fn emit(
        &mut self,
        draft: ItemDraft,
        parent: Option<&str>,
        events: &mut Vec<SessionEvent>,
    ) {
        let Some(parent) = parent else {
            events.push(SessionEvent::Item(draft));
            return;
        };
        if !self.calls.contains_key(parent) {
            self.open_call(&json!({"id":parent,"name":"Agent"}), None, draft.ts, events);
        }
        let Some(call) = self.calls.get_mut(parent) else {
            return;
        };
        if let Some(position) = call.positions.get(&draft.id) {
            call.children[*position] = draft;
        } else {
            call.positions.insert(draft.id.clone(), call.children.len());
            call.children.push(draft);
        }
        if !self.historical {
            self.emit_call(parent, events);
        }
    }

    pub(super) fn open_call(
        &mut self,
        block: &Value,
        parent: Option<&str>,
        ts: Option<i64>,
        events: &mut Vec<SessionEvent>,
    ) {
        let Some(id) = string(block, "id").filter(|id| Some(*id) != parent) else {
            return;
        };
        if self.historical
            && let Some(previous) = self
                .calls
                .get(id)
                .filter(|call| call.parent.as_deref() != parent)
                .map(|call| call.parent.clone())
        {
            let Some(snapshot) = self.history_snapshot(id) else {
                return;
            };
            if let Some(parent) = previous {
                if let Some(call) = self.calls.get_mut(&parent)
                    && let Some(position) = call.positions.get(id)
                {
                    call.children[*position] = snapshot;
                }
            } else {
                events.push(SessionEvent::Item(snapshot));
            }
        }
        let name = string(block, "name").unwrap_or("Tool");
        let input = block.get("input").cloned();
        let (title, locations) = Self::call_metadata(&input, name);
        let draft = self.draft(
            id.into(),
            ts,
            ItemKind::ToolCall(ToolCall {
                call_id: id.into(),
                kind: tool_kind(name),
                name: Some(name.into()),
                title,
                status: ToolStatus::InProgress,
                input,
                output: None,
                content: Vec::new(),
                locations,
                child_thread_ids: Vec::new(),
            }),
        );
        self.record_call(id, draft, ts, parent);
        self.emit_call(id, events);
    }

    fn call_metadata(input: &Option<Value>, name: &str) -> (String, Vec<arco_proto::ToolLocation>) {
        let title = input
            .as_ref()
            .and_then(|input| string(input, "description"))
            .unwrap_or(name)
            .into();
        let locations = input
            .as_ref()
            .and_then(|input| string(input, "file_path"))
            .map(|path| {
                vec![ToolLocation {
                    path: path.into(),
                    line: None,
                }]
            })
            .unwrap_or_default();
        (title, locations)
    }

    fn record_call(&mut self, id: &str, draft: ItemDraft, ts: Option<i64>, parent: Option<&str>) {
        use std::collections::hash_map::Entry;
        let call = match self.calls.entry(id.into()) {
            Entry::Vacant(slot) => slot.insert(Call {
                draft,
                parent: None,
                output: None,
                children: Vec::new(),
                positions: HashMap::new(),
                background: false,
                outcome: None,
            }),
            Entry::Occupied(slot) => {
                let call = slot.into_mut();
                if let (ItemKind::ToolCall(previous), ItemKind::ToolCall(mut current)) =
                    (&mut call.draft.kind, draft.kind)
                {
                    current.status = previous.status;
                    current.content = std::mem::take(&mut previous.content);
                    *previous = current;
                }
                call
            }
        };
        call.draft.ts = ts.or(call.draft.ts);
        call.parent = parent.map(str::to_owned);
    }

    pub(super) fn complete_call(
        &mut self,
        row: &Value,
        result: &Value,
        events: &mut Vec<SessionEvent>,
    ) {
        let Some(id) = string(result, "tool_use_id") else {
            return;
        };
        let Some(call) = self.calls.get_mut(id) else {
            return;
        };
        let ItemKind::ToolCall(tool) = &mut call.draft.kind else {
            return;
        };
        let native = row
            .get("tool_use_result")
            .or_else(|| row.get("toolUseResult"));
        call.output = native
            .filter(|value| !value.is_null())
            .or_else(|| result.get("content"))
            .cloned();
        let failed = result["is_error"] == true;
        let (launched, task) = Self::background_task(native);
        call.background = !failed && (launched || task.is_some());
        tool.status = if failed {
            ToolStatus::Failed
        } else if call.background {
            ToolStatus::InProgress
        } else {
            ToolStatus::Completed
        };
        tool.content = tool_content(&result["content"]);
        if let Some(command) = shell_command(tool) {
            tool.content = terminal_content(command, std::mem::take(&mut tool.content), failed);
        }
        if let Some(outcome) = call.outcome.take().filter(|_| call.background) {
            outcome.apply(tool);
        }
        let stopped = native
            .filter(|_| !failed && tool.name.as_deref() == Some("TaskStop"))
            .and_then(|native| string(native, "task_id"))
            .and_then(|task| self.tasks.get(task).cloned());
        if let Some(task) = task.filter(|_| call.background) {
            self.tasks.insert(task.into(), id.into());
        }
        self.emit_call(id, events);
        if let Some(stopped) = stopped {
            let outcome = Outcome {
                status: ToolStatus::Cancelled,
                exit_code: None,
            };
            self.settle(&stopped, outcome, events);
        }
    }

    fn background_task(native: Option<&Value>) -> (bool, Option<&str>) {
        let launched = native.is_some_and(|native| {
            native["detachedToolCall"] == true || native["status"] == "async_launched"
        });
        let task = native.and_then(|native| {
            string(native, "backgroundTaskId")
                .or_else(|| string(native, "agentId").filter(|_| launched))
        });
        (launched, task)
    }

    pub(super) fn emit_call(&mut self, id: &str, events: &mut Vec<SessionEvent>) {
        let call = &mut self.calls.get_mut(id).unwrap();
        if !self.historical
            && let ItemKind::ToolCall(tool) = &mut call.draft.kind
        {
            tool.output =
                if call.children.is_empty() {
                    call.output.clone()
                } else {
                    let children: Vec<_> = call.children.iter().map(|item| json!({
                    "id": item.id, "ts": item.ts, "turnId": item.turn_id, "kind": item.kind,
                })).collect();
                    Some(json!({"result": call.output, "subagentItems": children}))
                };
        }
        if !self.historical {
            let mut ancestors = HashSet::from([id]);
            let mut parent = self.calls[id].parent.as_deref();
            while let Some(id) = parent {
                #[cfg(test)]
                {
                    self.ancestry_visits += 1;
                }
                if !ancestors.insert(id) {
                    return;
                }
                parent = self.calls.get(id).and_then(|call| call.parent.as_deref());
            }
        }
        let call = &self.calls[id];
        let (draft, parent) = (call.draft.clone(), call.parent.clone());
        self.emit(draft, parent.as_deref(), events);
    }

    pub(super) fn history_snapshot(&self, id: &str) -> Option<ItemDraft> {
        let mut snapshot = Self::for_history();
        let mut pending = vec![id.to_owned()];
        while let Some(id) = pending.pop() {
            if arco_agent_api::blocking::cancelled() {
                return None;
            }
            if snapshot.calls.contains_key(&id) {
                continue;
            }
            let call = &self.calls[&id];
            pending.extend(
                call.children
                    .iter()
                    .filter(|child| {
                        self.calls
                            .get(&child.id)
                            .is_some_and(|call| call.parent.as_ref() == Some(&id))
                    })
                    .map(|child| child.id.clone()),
            );
            snapshot.calls.insert(id, call.clone());
        }
        snapshot.calls.get_mut(id).unwrap().parent = None;
        snapshot.streams = self
            .streams
            .iter()
            .filter(|(parent, _)| {
                parent
                    .as_ref()
                    .is_some_and(|parent| snapshot.calls.contains_key(parent))
            })
            .map(|(parent, stream)| (parent.clone(), stream.clone()))
            .collect();
        let mut events = Vec::new();
        snapshot.finish_history_calls(&mut events);
        events.into_iter().find_map(|event| match event {
            SessionEvent::Item(item) if item.id == id => Some(item),
            _ => None,
        })
    }

    pub fn finish_history_calls(&mut self, events: &mut Vec<SessionEvent>) {
        self.finish_streams(events);
        let mut calls = std::mem::take(&mut self.calls);
        let mut parents = HashMap::new();
        let mut pending = HashMap::new();
        for (id, call) in &calls {
            if arco_agent_api::blocking::cancelled() {
                return;
            }
            let mut count = 0usize;
            for child in &call.children {
                if calls
                    .get(&child.id)
                    .is_some_and(|child| child.parent.as_ref() == Some(id))
                {
                    parents.insert(child.id.clone(), id.clone());
                    count += 1;
                }
            }
            pending.insert(id.clone(), count);
        }
        let mut ready: VecDeque<_> = pending
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| id.clone())
            .collect();
        let mut serialized = HashMap::new();
        while let Some(id) = ready.pop_front() {
            if arco_agent_api::blocking::cancelled() {
                return;
            }
            let Some(mut call) = calls.remove(&id) else {
                continue;
            };
            self.resolve_children(&id, &mut call, &parents, &mut serialized, false);
            if let Some(parent) = parents.get(&id) {
                serialized.insert(id, history_child(call.draft));
                let remaining = pending.get_mut(parent).unwrap();
                *remaining -= 1;
                if *remaining == 0 {
                    ready.push_back(parent.clone());
                }
            } else {
                events.push(SessionEvent::Item(call.draft));
            }
        }
        // Malformed reparenting can restore a previously rejected cycle. Retain each call once
        // without recursively following that cycle; valid parent trees were completed above.
        for (id, mut call) in calls {
            if arco_agent_api::blocking::cancelled() {
                return;
            }
            self.resolve_children(&id, &mut call, &parents, &mut serialized, true);
            events.push(SessionEvent::Item(call.draft));
        }
    }

    fn resolve_children(
        &mut self,
        id: &str,
        call: &mut Call,
        parents: &HashMap<String, String>,
        serialized: &mut HashMap<String, Value>,
        cyclic: bool,
    ) {
        #[cfg(test)]
        if !cyclic {
            self.history_materialized.0 += 1;
            self.history_materialized.1 += call.children.len();
        }
        let children: Vec<_> = std::mem::take(&mut call.children)
            .into_iter()
            .map(|child| {
                if parents.get(&child.id).is_some_and(|owner| owner == id) {
                    serialized
                        .remove(&child.id)
                        .unwrap_or_else(|| history_child(child))
                } else {
                    history_child(child)
                }
            })
            .collect();
        if let ItemKind::ToolCall(tool) = &mut call.draft.kind {
            let output = call.output.take();
            tool.output = if children.is_empty() && !cyclic {
                output
            } else {
                Some(Value::Object(Map::from_iter([
                    ("result".into(), output.unwrap_or(Value::Null)),
                    ("subagentItems".into(), Value::Array(children)),
                ])))
            };
        }
    }
}
