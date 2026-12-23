use super::*;

impl Builder {
    pub(super) fn push(&mut self, id: String, ts: Option<i64>, kind: ItemKind) {
        self.items.push(ItemDraft {
            id,
            ts,
            turn_id: self.turn.clone(),
            kind,
        });
    }

    pub(super) fn notice(
        &mut self,
        id: String,
        ts: Option<i64>,
        level: NoticeLevel,
        text: String,
        detail: Option<Value>,
    ) {
        self.push(
            id,
            ts,
            ItemKind::Notice {
                level,
                text,
                detail,
            },
        );
    }

    pub(super) fn start_turn(&mut self, idx: i64, ts: Option<i64>) {
        self.finish_turn();
        self.turn = Some(format!("turn-{idx}"));
        self.started_at = ts;
        self.started = true;
    }

    pub(super) fn finish_turn(&mut self) {
        self.items.extend(self.turn_end.take());
    }

    pub fn step(
        &mut self,
        idx: i64,
        step_type: i64,
        status: i64,
        payload: &[u8],
        error: Option<&[u8]>,
    ) {
        let p = Msg(payload);
        let meta = p.msg(5).unwrap_or(Msg(&[]));
        let ts = meta.msg(1).and_then(timestamp_ms);
        let error = error.filter(|e| !e.is_empty()).map(Msg);
        // Tools requested together are recorded after the refused one. Only a later answer or
        // message shows that the run went on.
        self.refused = step_type == STEP_TOOL && (self.refused || error.is_some_and(is_refusal));
        let required_body = match step_type {
            STEP_USER_INPUT => Some((19, "user-input")),
            STEP_PLANNER => Some((20, "planner")),
            STEP_SYSTEM_MESSAGE => Some((114, "system-message")),
            _ => None,
        };
        if let Some((_, shape)) = required_body.filter(|(field, _)| p.msg(*field).is_none()) {
            arco_agent_api::drift::report("antigravity", "step without body", Some(shape));
        }
        match step_type {
            STEP_USER_INPUT => self.user_input(idx, ts, p.msg(19).unwrap_or(Msg(&[]))),
            STEP_PLANNER => self.planner(idx, ts, status, p.msg(20).unwrap_or(Msg(&[])), meta),
            STEP_TOOL => {
                self.turn_end = None;
                return self.tool(idx, ts, status, meta, p.msg(140), error);
            }
            STEP_SYSTEM_MESSAGE => self.system_message(idx, ts, p.msg(114).unwrap_or(Msg(&[]))),
            STEP_EPHEMERAL => {
                let text = p
                    .path(&[24, 3])
                    .and_then(|m| m.text(2))
                    .unwrap_or("System message");
                self.notice(
                    format!("step-{idx}"),
                    ts,
                    NoticeLevel::Info,
                    text.to_owned(),
                    None,
                );
            }
            STEP_COMPACTION => {
                let summary = p.msg(30).and_then(|m| m.text(5));
                self.notice(
                    format!("step-{idx}"),
                    ts,
                    NoticeLevel::Info,
                    "Context compacted".into(),
                    summary.map(|s| json!({ "summary": s })),
                );
            }
            _ => self.unknown(idx, ts, step_type, status, p),
        }
        self.record_error(error, idx, ts)
    }

    fn record_error(&mut self, error: Option<crate::wire::Msg<'_>>, idx: i64, ts: Option<i64>) {
        if let Some(e) = error {
            self.turn_end = None;
            let text = e.text(2).or(e.text(3)).unwrap_or("Step failed").to_owned();
            let detail = e.text(3).map(|d| json!({ "detail": d }));
            self.notice(
                format!("step-{idx}-error"),
                ts,
                NoticeLevel::Error,
                text,
                detail,
            );
        }
    }

    pub(super) fn user_input(&mut self, idx: i64, ts: Option<i64>, m: Msg<'_>) {
        self.start_turn(idx, ts);
        let text = m.text(2).map(str::to_owned).unwrap_or_else(|| {
            m.msgs(3)
                .filter_map(|i| i.text(1))
                .collect::<Vec<_>>()
                .join("")
        });
        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(ContentBlock::Text { text });
        }
        for att in m.msgs(9) {
            let uri = att.text(5).map(str::to_owned);
            match image(att, 1, 6, USER_IMAGE_LIMIT) {
                Some(Ok((mime_type, data))) => content.push(ContentBlock::Image {
                    mime_type,
                    data: Some(data),
                    uri: None,
                }),
                _ if uri.is_some() => content.push(ContentBlock::Image {
                    mime_type: att.text(1).unwrap_or("image/png").to_owned(),
                    data: None,
                    uri,
                }),
                _ => {}
            }
        }
        if !content.is_empty() {
            self.push(format!("step-{idx}"), ts, ItemKind::UserMessage { content });
        }
    }

    pub(super) fn planner(
        &mut self,
        idx: i64,
        ts: Option<i64>,
        status: i64,
        m: Msg<'_>,
        meta: Msg<'_>,
    ) {
        let answer = m.text(1).or(m.text(8));
        self.turn_end = self
            .turn
            .as_deref()
            .filter(|_| {
                matches!(status, 3 | 5)
                    && answer.is_some_and(|text| !text.trim().is_empty())
                    && m.msgs(7).next().is_none()
            })
            .map(|turn| {
                let ended_at = meta.msg(26).and_then(|history| {
                    history
                        .msgs(1)
                        .filter(|update| update.uint(1) == Some(3))
                        .filter_map(|update| update.msg(2).and_then(timestamp_ms))
                        .last()
                });
                let duration = ended_at
                    .zip(self.started_at)
                    .and_then(|(end, start)| end.checked_sub(start))
                    .and_then(|duration| u64::try_from(duration).ok());
                ItemDraft::turn_end(turn, StopReason::EndTurn, ended_at, duration, None)
            });
        if let Some(text) = m.text(3) {
            self.push(
                format!("step-{idx}-thinking"),
                ts,
                ItemKind::Reasoning {
                    text: text.to_owned(),
                    streaming: false,
                },
            );
        }
        if let Some(text) = answer {
            self.push(
                format!("step-{idx}-text"),
                ts,
                ItemKind::AgentMessage {
                    text: text.to_owned(),
                    streaming: false,
                },
            );
        }
        self.append_planner_calls(m, status, ts)
    }

    fn append_planner_calls(&mut self, m: Msg<'_>, status: i64, ts: Option<i64>) {
        for call in m.msgs(7) {
            let Some(id) = call.text(1) else { continue };
            let name = call.text(2).unwrap_or("tool");
            let input = parse_args(Some(call), None);
            let tool = ToolCall {
                call_id: id.to_owned(),
                kind: kind_of(name),
                name: Some(name.to_owned()),
                title: fallback_title(name, input.as_ref()),
                status: if matches!(status, 6 | 7) {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Pending
                },
                input,
                output: None,
                content: Vec::new(),
                locations: Vec::new(),
                child_thread_ids: Vec::new(),
            };
            self.calls.insert(id.to_owned(), self.items.len());
            self.push(id.to_owned(), ts, ItemKind::ToolCall(tool));
        }
    }

    pub(super) fn system_message(&mut self, idx: i64, ts: Option<i64>, m: Msg<'_>) {
        let kind = m.text(3).unwrap_or("");
        let title = m.path(&[2]).and_then(|r| r.text(1));
        let body = m
            .path(&[2, 10])
            .and_then(|b| b.text(1))
            .or_else(|| m.msg(4).and_then(|r| r.text(4)))
            .or_else(|| m.text(1));
        if kind == "agent_message"
            && !self.started
            && let Some(text) = body
        {
            self.start_turn(idx, ts);
            let content = vec![ContentBlock::Text {
                text: text.to_owned(),
            }];
            self.push(format!("step-{idx}"), ts, ItemKind::UserMessage { content });
            return;
        }
        let text = title
            .map(str::to_owned)
            .or_else(|| (!kind.is_empty()).then(|| kind.replace('_', " ")))
            .unwrap_or_else(|| "System message".into());
        let detail = body.map(|b| json!({ "kind": kind, "text": b }));
        self.notice(format!("step-{idx}"), ts, NoticeLevel::Info, text, detail);
    }

    pub(super) fn unknown(
        &mut self,
        idx: i64,
        ts: Option<i64>,
        step_type: i64,
        status: i64,
        p: Msg<'_>,
    ) {
        let body = p
            .fields()
            .find(|(n, _)| !matches!(n, 1 | 4 | 5))
            .and_then(|(_, v)| match v {
                crate::wire::Value::Bytes(b) => Some(Msg(b)),
                _ => None,
            });
        let title = body
            .and_then(|b| first_text(b, 0))
            .unwrap_or_else(|| format!("Step type {step_type}"));
        let tool = ToolCall {
            call_id: format!("step-{idx}"),
            kind: ToolKind::Other,
            name: Some(format!("{UNKNOWN_STEP_PREFIX}{step_type}")),
            title,
            status: status_of(status, false),
            input: None,
            output: None,
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        };
        self.push(format!("step-{idx}"), ts, ItemKind::ToolCall(tool));
    }

    pub(super) fn tool(
        &mut self,
        idx: i64,
        ts: Option<i64>,
        status: i64,
        meta: Msg<'_>,
        body: Option<Msg<'_>>,
        error: Option<Msg<'_>>,
    ) {
        let call = meta.msg(4);
        let call_id = call
            .and_then(|c| c.text(1))
            .map_or_else(|| format!("step-{idx}"), str::to_owned);
        let name = call.and_then(|c| c.text(2)).unwrap_or("tool").to_owned();
        let mut input = parse_args(call, body);
        if matches!(kind_of(&name), ToolKind::Execute | ToolKind::Agent) {
            // The planner reserves the row before the command actually starts.
            // The result may contain only a subset of the original arguments.
            if let Some(&pos) = self.calls.get(&call_id)
                && let ItemKind::ToolCall(previous) = &mut self.items[pos].kind
                && let Some(Value::Object(mut args)) = previous.input.take()
            {
                if let Some(Value::Object(fields)) = input.take() {
                    args.extend(fields);
                }
                input = Some(Value::Object(args));
            }
            if let Some(start) = ts
                && let Value::Object(args) = input.get_or_insert_with(|| Value::Object(Map::new()))
            {
                args.entry("startedAtMs").or_insert(Value::from(start));
            }
        }
        let result = body.and_then(|b| b.msg(2)).unwrap_or(Msg(&[]));
        let render = result.msg(3).unwrap_or(Msg(&[]));
        let typed = result.msg(6).and_then(|a| a.msg(2)).unwrap_or(Msg(&[]));

        let mut tool = ToolCall {
            call_id: call_id.clone(),
            kind: kind_of(&name),
            title: render_title(render).unwrap_or_else(|| fallback_title(&name, input.as_ref())),
            status: status_of(status, error.is_some()),
            name: Some(name.clone()),
            input,
            output: None,
            content: Vec::new(),
            locations: Vec::new(),
            child_thread_ids: Vec::new(),
        };
        Self::project_result(&mut tool, &name, result, render, typed, error);
        match self.calls.get(&call_id).copied() {
            Some(pos) => {
                let item = &mut self.items[pos];
                item.ts = item.ts.or(ts);
                item.kind = ItemKind::ToolCall(tool);
            }
            None => {
                self.calls.insert(call_id.clone(), self.items.len());
                self.push(call_id, ts, ItemKind::ToolCall(tool));
            }
        }
    }

    fn project_result(
        tool: &mut ToolCall,
        name: &str,
        result: Msg<'_>,
        render: Msg<'_>,
        typed: Msg<'_>,
        error: Option<Msg<'_>>,
    ) {
        let mut text = result
            .text(1)
            .map(result_text)
            .filter(|t| !t.trim().is_empty());
        let mut text_used = false;
        match name {
            "run_command" => text_used = Self::command_output(tool, render, typed, &mut text),
            "edit_file" | "write_file" => Self::edit_output(tool, name, render, typed),
            "read_file" | "view_file" => Self::read_location(tool, render, typed),
            "search_web" => text_used = Self::web_results(tool, typed),
            "call_mcp_tool" => {
                if let Some(raw) = typed.text(3).or(typed.text(4)) {
                    tool.output = Some(
                        serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned())),
                    );
                }
            }
            "invoke_subagent" => {
                let child = typed.path(&[2]).and_then(|c| c.text(1)).or_else(|| {
                    render
                        .msgs(9)
                        .find_map(|c| c.msg(5).and_then(|s| s.text(1)))
                });
                if let Some(child) = child {
                    tool.child_thread_ids.push(format!("antigravity:{child}"));
                    tool.output = Some(json!({ "conversationId": child }));
                }
            }
            _ => {}
        }
        if !text_used {
            if let Some(md) = render.path(&[10]).and_then(|b| b.text(1)) {
                tool.content.push(ToolContent::Text {
                    text: md.to_owned(),
                });
            } else if let Some(text) = text
                && tool.kind != ToolKind::Execute
            {
                tool.content.push(ToolContent::Text { text });
            }
        }
        Self::append_images_and_error(tool, result, error);
    }

    fn command_output(
        tool: &mut ToolCall,
        render: Msg<'_>,
        typed: Msg<'_>,
        text: &mut Option<String>,
    ) -> bool {
        let input = tool.input.as_ref();
        let term = render.path(&[10, 3]);
        let command = term
            .and_then(|t| t.text(1))
            .or(typed.text(6))
            .or(arg(input, "CommandLine"))
            .map(str::to_owned);
        let cwd = term
            .and_then(|t| t.text(2))
            .or(typed.text(7))
            .map(str::to_owned);
        let exit_code = term
            .and_then(|t| t.int(3))
            .or_else(|| typed.int(1))
            .or_else(|| (!typed.0.is_empty()).then_some(0))
            .map(|c| c as i32);
        let output = term.and_then(|t| t.str(4)).map(str::to_owned);
        let text_used = output.is_none() && text.is_some();
        let output = output.or_else(|| text.take()).unwrap_or_default();
        if command.is_some() || !output.is_empty() {
            tool.content.push(ToolContent::Terminal {
                command,
                cwd,
                output,
                output_deferred: None,
                exit_code,
            });
        }
        text_used
    }

    fn edit_output(tool: &mut ToolCall, name: &str, render: Msg<'_>, typed: Msg<'_>) {
        let input = tool.input.as_ref();
        let path = typed
            .text(2)
            .map(display_path)
            .or_else(|| arg(input, "Path").map(display_path))
            .or_else(|| {
                render
                    .msgs(9)
                    .find_map(|c| c.msg(4).and_then(|d| d.text(1)).map(display_path))
            });
        if let Some(path) = path {
            let lines: Vec<(u64, &str)> = typed
                .path(&[3, 3])
                .into_iter()
                .flat_map(|d| d.msgs(3))
                .map(|l| (l.uint(2).unwrap_or(3), l.str(1).unwrap_or("")))
                .collect();
            let unified = unified_diff(&path, &lines);
            let (old_text, new_text) = if unified.is_some() {
                (None, None)
            } else if name == "write_file" {
                (None, arg(input, "Content").map(str::to_owned))
            } else {
                (
                    arg(input, "Target").map(str::to_owned),
                    arg(input, "Replacement").map(str::to_owned),
                )
            };
            if unified.is_some() || old_text.is_some() || new_text.is_some() {
                tool.content.push(ToolContent::Diff {
                    path: path.clone(),
                    old_text,
                    new_text,
                    unified,
                });
            } else if let Some(stats) = render.msgs(9).find_map(|c| c.path(&[4, 2])) {
                tool.content.push(ToolContent::Text {
                    text: format!(
                        "+{} -{}",
                        stats.uint(1).unwrap_or(0),
                        stats.uint(2).unwrap_or(0)
                    ),
                });
            }
            tool.locations.push(ToolLocation { path, line: None });
        }
    }

    fn read_location(tool: &mut ToolCall, render: Msg<'_>, typed: Msg<'_>) {
        let input = tool.input.as_ref();
        let path = typed
            .text(3)
            .map(display_path)
            .or_else(|| {
                arg(input, "Path")
                    .or(arg(input, "AbsolutePath"))
                    .map(display_path)
            })
            .or_else(|| {
                render
                    .msgs(9)
                    .find_map(|c| c.msg(2).and_then(|f| f.text(1)).map(display_path))
            });
        let line = typed
            .uint(4)
            .or_else(|| arg(input, "StartLine").and_then(|s| s.parse().ok()))
            .and_then(|l| u32::try_from(l).ok());
        if let Some(path) = path {
            tool.locations.push(ToolLocation { path, line });
        }
    }

    fn web_results(tool: &mut ToolCall, typed: Msg<'_>) -> bool {
        if let Some(summary) = typed.text(4) {
            let mut out = summary.to_owned();
            let sources: Vec<String> = typed
                .msgs(3)
                .filter_map(|s| {
                    let url = s.text(1).or(s.text(3))?;
                    Some(match s.text(4) {
                        Some(site) => format!("- [{site}]({url})"),
                        None => format!("- {url}"),
                    })
                })
                .collect();
            if !sources.is_empty() {
                out.push_str("\n\n");
                out.push_str(&sources.join("\n"));
            }
            tool.content.push(ToolContent::Text { text: out });
            true
        } else {
            false
        }
    }

    fn append_images_and_error(tool: &mut ToolCall, result: Msg<'_>, error: Option<Msg<'_>>) {
        for img in result.msgs(4) {
            match image(img, 1, 2, TOOL_IMAGE_LIMIT) {
                Some(Ok((mime_type, data))) => {
                    tool.content.push(ToolContent::Image { mime_type, data })
                }
                Some(Err(note)) => tool.content.push(ToolContent::Text { text: note }),
                None => {}
            }
        }
        if let Some(e) = error {
            let text = [e.text(2), e.text(3)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n");
            if !text.is_empty() {
                tool.content.push(ToolContent::Text { text });
            }
        }
    }

    /// The conversation stops at a tool that was refused permission.
    pub fn refused(&self) -> bool {
        self.refused
    }

    pub fn finish(mut self) -> Vec<ItemDraft> {
        self.finish_turn();
        self.items
    }
}
