use super::*;

#[derive(Default)]
pub(super) struct CallLog<'a> {
    calls: Vec<(usize, Option<&'a str>, Call)>,
    shell_reads: Vec<(usize, &'a str, Vec<String>)>,
}

impl<'a> CallLog<'a> {
    pub(super) fn observe(
        &mut self,
        position: usize,
        summary: &ThreadSummary,
        entry: Entry<'a>,
        tool: &'a ToolCall,
        native_children: Option<&HashMap<String, Vec<String>>>,
    ) {
        if let Some(shell) = shell_reference(tool) {
            let mut ids = Vec::new();
            output_ids(tool, false, &mut ids);
            if !ids.is_empty() {
                self.shell_reads.push((position, shell, ids));
            }
            return;
        }
        if !matches!(tool.kind, ToolKind::Execute | ToolKind::Agent) {
            return;
        }
        let (_, _, timestamp, turn, next, receipts) = entry;
        let (command, working_dir) = Self::command(tool);
        let (targets, activity) = Self::targets(summary, tool, command);
        let allow_bare = !targets.is_empty();
        let mut ids = receipts;
        output_ids(tool, allow_bare, &mut ids);
        let shell = (tool.kind == ToolKind::Execute)
            .then(|| background_shell(tool))
            .flatten();
        let (start, end, launch) = Self::timing(
            summary,
            tool,
            (timestamp, turn, next),
            shell.is_some(),
            allow_bare,
        );
        if !allow_bare && ids.is_empty() && shell.is_none() && !launch {
            return;
        }
        Self::add_children(tool, native_children, allow_bare, &mut ids);
        let cwd = Self::working_dir(summary, working_dir);
        let call = Call {
            id: tool.call_id.clone(),
            targets,
            ids,
            command: command.chars().take(32_768).collect(),
            cwd,
            start,
            end,
            activity,
            launch,
        };
        self.calls.push((position, shell, call));
    }

    fn command(tool: &ToolCall) -> (&str, Option<&str>) {
        let terminal = tool.content.iter().find_map(|content| match content {
            ToolContent::Terminal { command, cwd, .. } => {
                Some((command.as_deref(), cwd.as_deref()))
            }
            _ => None,
        });
        let input = tool.input.as_ref().unwrap_or(&Value::Null);
        let command = terminal
            .and_then(|(command, _)| command)
            .or_else(|| {
                string(
                    input,
                    &["command", "cmd", "CommandLine", "commandLine", "prompt"],
                )
            })
            .or_else(|| input.as_str())
            .unwrap_or(&tool.title);
        let cwd = terminal
            .and_then(|(_, cwd)| cwd)
            .or_else(|| string(input, &["cwd", "workdir", "workingDirectory", "Cwd"]));
        (command, cwd)
    }

    fn working_dir(summary: &ThreadSummary, cwd: Option<&str>) -> Option<String> {
        cwd.or(summary.cwd.as_deref()).map(|path| {
            files::normalize(Path::new(path))
                .to_string_lossy()
                .into_owned()
        })
    }

    fn add_children(
        tool: &ToolCall,
        native_children: Option<&HashMap<String, Vec<String>>>,
        allow_bare: bool,
        ids: &mut Vec<String>,
    ) {
        if allow_bare {
            for child in native_children
                .and_then(|children| children.get(&tool.call_id))
                .unwrap_or(&tool.child_thread_ids)
            {
                let native = child.split_once(':').map_or(child.as_str(), |(_, id)| id);
                push_id(native, ids);
            }
        }
    }

    fn targets(summary: &ThreadSummary, tool: &ToolCall, command: &str) -> (Vec<String>, bool) {
        let mut targets = invocations(command);
        let activity = tool.kind == ToolKind::Agent
            && crate::history::is_codex(&summary.agent_id)
            && tool.title == "started"
            && tool
                .output
                .as_ref()
                .is_some_and(|output| output["agentThreadId"].is_string());
        if tool.kind == ToolKind::Agent
            && (!crate::history::is_codex(&summary.agent_id)
                || tool.name.as_deref() == Some("spawnAgent")
                || activity)
        {
            targets.push(summary.agent_id.clone());
        }
        targets.sort_unstable();
        targets.dedup();
        (targets, activity)
    }

    fn timing(
        summary: &ThreadSummary,
        tool: &ToolCall,
        timing: Timing<'_>,
        background: bool,
        has_targets: bool,
    ) -> (Option<i64>, Option<i64>, bool) {
        let (timestamp, turn, next) = timing;
        let input = tool.input.as_ref().unwrap_or(&Value::Null);
        let start = input["startedAtMs"].as_i64().or(timestamp);
        let end = if background {
            None
        } else {
            input["completedAtMs"].as_i64().or_else(|| {
                (!matches!(tool.status, ToolStatus::Pending | ToolStatus::InProgress)).then(|| {
                    next.filter(|(next_turn, _)| *next_turn == turn)
                        .map_or(summary.updated_at, |(_, ts)| ts)
                })
            })
        };
        let launch = tool.kind == ToolKind::Execute
            && !has_targets
            && start.is_some_and(|start| {
                background || end.is_none_or(|end| end.saturating_sub(start) >= LAUNCH_MIN_RUN)
            });
        (start, end, launch)
    }

    pub(super) fn finish(self, projection: &mut Projection) -> bool {
        let Self {
            mut calls,
            shell_reads,
        } = self;
        let mut launches = HashMap::new();
        for (index, (position, shell, _)) in calls.iter().enumerate() {
            if arco_agent_api::blocking::cancelled() {
                return false;
            }
            if let Some(shell) = shell {
                launches
                    .entry(*shell)
                    .and_modify(|launch| *launch = None)
                    .or_insert(Some((*position, index)));
            }
        }
        for (position, shell, ids) in shell_reads {
            if arco_agent_api::blocking::cancelled() {
                return false;
            }
            if let Some(Some((launch, index))) = launches.get(shell)
                && position < *launch
            {
                calls[*index].2.ids.extend(ids);
            }
        }
        let mut call_positions = HashMap::new();
        for (_, _, mut call) in calls.into_iter().rev() {
            if arco_agent_api::blocking::cancelled() {
                return false;
            }
            if call.targets.is_empty() && call.ids.is_empty() && !call.launch {
                continue;
            }
            call.ids.sort_unstable();
            call.ids.dedup();
            if let Some(index) = call_positions.get(&call.id).copied() {
                projection.calls[index] = call;
            } else {
                call_positions.insert(call.id.clone(), projection.calls.len());
                projection.calls.push(call);
            }
        }
        true
    }
}

type Timing<'a> = (Option<i64>, Option<&'a str>, Option<(Option<&'a str>, i64)>);
