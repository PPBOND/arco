use super::*;

impl Tool {
    pub(crate) fn compact_for_cache(&mut self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        // Keep images owned only by the view. A single generated picture lives on the tool.
        if let Some(mut view) = self.view.take()
            && self.picture.is_none()
        {
            view.content
                .retain(|_, part| matches!(part, View::Image(_)));
            if !view.content.is_empty() {
                view.raw = None;
                view.raw_pending = None;
                view.budget = Default::default();
                self.view = Some(view);
                let content = &self.view.as_ref().unwrap().content;
                budget.add(
                    content
                        .capacity()
                        .checked_mul(std::mem::size_of::<(usize, View)>())?,
                )?;
                for part in content.values() {
                    if let View::Image(pic) = part {
                        let pic = pic.try_borrow().ok()?;
                        if pic.pending_decode() {
                            return None;
                        }
                        budget.add(std::mem::size_of::<Picture>())?;
                        budget.add(pic.memory_usage())?;
                    }
                }
            }
        }
        budget.add(std::mem::size_of::<Self>())?;
        crate::timeline::cache::tool_call(&mut budget, &self.call)?;
        if let Some(summary) = self.summary.get() {
            budget.add(summary.parts.capacity() * std::mem::size_of::<(usize, u64, u64)>())?;
        }
        if let Some(clock) = &self.clock {
            budget.string(clock)?;
        }
        if let Some(elapsed) = &self.duration {
            budget.string(elapsed)?;
        }
        if let Some(caption) = self.caption.get() {
            budget.string(caption)?;
        }
        if let Some(line) = self.line.get() {
            budget.string(line)?;
        }
        if let Some(picture) = &self.picture {
            let picture = picture.try_borrow().ok()?;
            // An encoded image is plain data and is counted as such: one above the first screen
            // stays encoded until it is scrolled into view.
            if picture.pending_decode() {
                return None;
            }
            budget.add(std::mem::size_of::<Picture>())?;
            budget.add(picture.memory_usage())?;
        }
        Some(budget.finish())
    }

    /// The page left images of this call out, and they have not been read since.
    pub(crate) fn left_out_images(&self) -> bool {
        self.picture.is_none()
            && self.call.content.iter().enumerate().any(|(i, part)| {
                matches!(part, ToolContent::Image { data, .. } if data.is_empty())
                    && !self
                        .view
                        .as_ref()
                        .is_some_and(|view| view.content.contains_key(&i))
            })
    }

    pub(crate) fn new(call: ToolCall) -> Self {
        Self {
            call,
            revision: 0,
            started: None,
            clock: None,
            duration: None,
            picture: None,
            view: None,
            summary: std::cell::OnceCell::new(),
            caption: std::cell::OnceCell::new(),
            line: std::cell::OnceCell::new(),
        }
    }

    pub(crate) fn with_summary(call: ToolCall, summary: crate::tool_diff::Summary) -> Self {
        Self {
            summary: std::cell::OnceCell::from(summary),
            ..Self::new(call)
        }
    }

    pub fn summary(&self) -> (u64, u64) {
        self.changes().total
    }

    pub(crate) fn changes(&self) -> &crate::tool_diff::Summary {
        self.summary
            .get_or_init(|| crate::tool_diff::summarize(&self.call.content))
    }

    pub fn caption(&self) -> &str {
        self.caption
            .get_or_init(|| crate::tool_terminal::caption(&self.call))
    }

    /// The whole command, on one line.
    pub(crate) fn command_line(&self) -> &str {
        self.line
            .get_or_init(|| crate::tool_terminal::command_line(&self.call))
    }

    pub(super) fn prepare(&mut self) {
        static NEXT_VIEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.view.get_or_insert_with(|| Views {
            id: NEXT_VIEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            raw: None,
            raw_pending: None,
            // Timeline::insert_tool moved this payload out of the first part.
            content: self
                .picture
                .iter()
                .map(|pic| (0, View::Image(pic.clone())))
                .collect(),
            budget: PreparationBudget::default(),
        });
    }

    pub(crate) fn append_output(&mut self, delta: &str) {
        self.revision += 1;
        let (before, _) = self.call.append_output(delta);
        let Some(view) = &mut self.view else {
            return;
        };
        let i = if matches!(
            self.call.content.first(),
            Some(ToolContent::Terminal { .. })
        ) {
            0
        } else {
            self.call.content.len() - 1
        };
        let Some(view) = view.content.get_mut(&i) else {
            return;
        };
        match (view, &self.call.content[i]) {
            (View::Text(lines), ToolContent::Text { text }) => lines.append(text, before),
            (View::Terminal(terminal), ToolContent::Terminal { output, .. }) => {
                terminal.append(output, before)
            }
            _ => {}
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        options: Options<'_>,
    ) -> ShowResult {
        self.show_content(ui, group, true, options)
    }

    pub(crate) fn show_content(
        &mut self,
        ui: &mut Ui<'_>,
        group: impl std::hash::Hash,
        raw: bool,
        options: Options<'_>,
    ) -> ShowResult {
        self.prepare();
        if raw {
            self.show_raw(ui, &group);
        } else if matches!(options.surface, Surface::Inline)
            && self.call.kind == arco_proto::ToolKind::Execute
        {
            self.shell_command(ui);
        }
        let id = self.view.as_ref().unwrap().id;
        let mut result = ShowResult::default();
        let count = self.call.content.len();
        let mut paint =
            |ui: &mut Ui<'_>, i: usize| self.paint_part(ui, i, &group, options, &mut result);
        if count <= INLINE_PARTS {
            for i in 0..count {
                paint(ui, i);
            }
        } else {
            ui.list(count)
                .h(420)
                .estimated_row_height(112)
                .row_key(|i| (id, i))
                .show(|ui, i| {
                    ui.column()
                        .w(cpui::Sizing::Percent(1.))
                        .pb(8)
                        .children(|ui| paint(ui, i));
                });
        }
        result
    }

    pub(crate) fn show_raw(&mut self, ui: &mut Ui<'_>, group: &impl std::hash::Hash) {
        self.prepare();
        let view = self.view.as_mut().unwrap();
        if view.raw.is_none() {
            if view.raw_pending.is_none() && small_raw(&self.call) {
                view.raw = Some((formatted(&self.call.input), formatted(&self.call.output)));
            } else {
                let pending = view.raw_pending.get_or_insert_with(|| {
                    Preparation::new((self.call.input.clone(), self.call.output.clone()))
                });
                if let Some(text) = pending.poll(ui, format_raw) {
                    view.raw = Some(text);
                    view.raw_pending = None;
                }
            }
        }
        if let Some((input, output)) = &view.raw {
            if let Some(input) = input {
                ui.key("input", |ui| {
                    input.show_section(ui, assets::t("item.input"), (group, "input", view.id))
                });
            }
            if let Some(output) = output {
                ui.key("output", |ui| {
                    output.show_section(ui, assets::t("item.output"), (group, "output", view.id))
                });
            }
        }
    }
    fn paint_part(
        &mut self,
        ui: &mut Ui<'_>,
        i: usize,
        group: &impl std::hash::Hash,
        options: Options<'_>,
        result: &mut ShowResult,
    ) {
        let console = matches!(options.surface, Surface::Inline)
            && self.call.kind == arco_proto::ToolKind::Execute;
        let view = self.view.as_mut().unwrap();
        let id = view.id;
        if !view.content.contains_key(&i) && !view.budget.admit(ui.elapsed()) {
            ui.text(assets::t("common.loading")).text_sm().muted();
            ui.request_repaint();
            return;
        }
        let content = view.part(i, &mut self.call.content[i]);
        if let View::Pending(pending) = content
            && let Some(prepared) = pending.poll(ui, PreparedView::build)
        {
            *content = prepared.finish(&self.call.content[i]);
        }
        ui.key(i, |ui| {
            let key = (group, "content", i, id);
            if console {
                let part = &self.call.content[i];
                let output = match (&*content, part) {
                    (View::Text(lines), ToolContent::Text { text }) => Some((lines, text, None)),
                    (
                        View::Terminal(terminal),
                        ToolContent::Terminal {
                            output, exit_code, ..
                        },
                    ) => Some((&terminal.lines, output, *exit_code)),
                    _ => None,
                };
                if let Some((lines, text, exit)) = output {
                    let code = exit.or_else(|| {
                        self.call
                            .output
                            .as_ref()
                            .and_then(crate::tool_terminal::raw_exit)
                    });
                    lines.shell_output(ui, text, code, options.running, key);
                    return;
                }
            }
            Self::paint_view(ui, content, &self.call.content[i], key, options, result)
        });
    }
    fn paint_view(
        ui: &mut Ui<'_>,
        content: &mut View,
        part: &ToolContent,
        key: impl std::hash::Hash,
        options: Options<'_>,
        result: &mut ShowResult,
    ) {
        match content {
            View::Pending(_) => {
                ui.text(assets::t("common.loading")).text_sm().muted();
            }
            View::Text(lines) => {
                let text = match part {
                    ToolContent::Text { text } | ToolContent::Terminal { output: text, .. } => text,
                    _ => unreachable!(),
                };
                lines.show(ui, text, key);
            }
            View::Terminal(terminal) => {
                if let ToolContent::Terminal {
                    output, exit_code, ..
                } = part
                {
                    terminal.show(
                        ui,
                        output,
                        *exit_code,
                        options.running,
                        options.surface,
                        key,
                    );
                }
            }
            View::Diff(diff) => {
                if diff.show(ui, key, options)
                    && let ToolContent::Diff { path, .. } = part
                {
                    result.open_file = Some(path.clone());
                }
            }
            View::Image(image) => {
                let label = assets::t("native.previewImage");
                if let Some(act) = crate::inline_images::thumbnail(ui, image, label) {
                    result.picture = Some(crate::inline_images::Opening {
                        copy: act == crate::inline_images::Act::Copy,
                        ..image.clone().into()
                    });
                }
            }
        }
    }
}
