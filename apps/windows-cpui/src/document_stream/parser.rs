use super::*;
type FrameMap = HashMap<u64, (u64, usize)>;
impl Context {
    pub(crate) fn in_table(&self) -> bool {
        self.header.is_some() && self.table.is_some()
    }

    pub(crate) fn literal_fragment(&self, raw: &str, continued: bool) -> Block {
        let text = if continued {
            raw
        } else {
            self.container_body(raw).unwrap_or(raw)
        };
        Block::Markup {
            layout: Markup {
                path: self.path.clone(),
                before: Some(0.),
                continuing: self.path.len(),
                join_previous: continued,
                ..Default::default()
            },
            block: Box::new(Block::Live(text.trim_end_matches(['\r', '\n']).into())),
        }
    }

    pub(crate) fn cache_bytes(&self, limit: usize) -> Option<usize> {
        let mut budget = crate::hot_sessions::Budget::new(limit);
        budget.add(std::mem::size_of::<Self>())?;
        budget.add(
            self.path
                .capacity()
                .checked_mul(std::mem::size_of::<Indent>())?,
        )?;
        budget.add(
            self.frames
                .capacity()
                .checked_mul(std::mem::size_of::<Frame>())?,
        )?;
        for frame in &self.frames {
            budget.string(&frame.token)?;
        }
        if let Some(code) = &self.code {
            budget.string(&code.language)?;
        }
        for text in [&self.header, &self.candidate].into_iter().flatten() {
            budget.string(text)?;
        }
        Some(budget.finish())
    }

    pub(super) fn bounded(&self) -> bool {
        self.path.len() <= MAX_DEPTH
            && self.frames.len() <= MAX_DEPTH
            && self
                .code
                .as_ref()
                .is_none_or(|code| code.language.len() <= MAX_PREFIX && code.fence.1 <= MAX_PREFIX)
            && self
                .header
                .as_ref()
                .is_none_or(|header| header.len() <= MAX_HEADER)
            && self
                .candidate
                .as_ref()
                .is_none_or(|candidate| candidate.len() <= 4096)
    }

    pub(crate) fn in_code(&self) -> bool {
        self.code.is_some() || self.indented
    }

    pub(super) fn opening(&self) -> Option<(String, String)> {
        if !self.bounded() {
            return None;
        }
        if self.path.is_empty() || self.frames.len() != self.path.len() {
            return None;
        }
        let mut open = String::new();
        let mut continuation = String::new();
        let mut open_column = 0;
        let mut continuation_column = 0;
        for (frame, entry) in self.frames.iter().zip(&self.path) {
            if frame.column < open_column || frame.column + frame.token.len() > MAX_PREFIX {
                return None;
            }
            open.extend(std::iter::repeat_n(' ', frame.column - open_column));
            open.push_str(&frame.token);
            open_column = advance(frame.column, &frame.token);
            if open_column > MAX_PREFIX {
                return None;
            }
            continuation.extend(std::iter::repeat_n(
                ' ',
                frame.column.saturating_sub(continuation_column),
            ));
            match entry {
                Indent::Quote { .. } => {
                    continuation.push_str(&frame.token);
                }
                Indent::List { .. } => {
                    continuation.extend(std::iter::repeat_n(
                        ' ',
                        open_column.saturating_sub(frame.column.max(continuation_column)),
                    ));
                }
            }
            continuation_column = open_column;
        }
        Some((open, continuation))
    }

    pub(crate) fn project(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        if !self.bounded() {
            return None;
        }
        if self.indented {
            return self.project_indented(raw);
        }
        if self.candidate.is_some() {
            let mut trial = self.clone();
            if let Some((blocks, work)) = trial.project_inner(raw, true) {
                if blocks
                    .iter()
                    .any(|block| matches!(block.content(), Block::Table(_, true)))
                {
                    *self = trial;
                    return Some((blocks, work, true));
                }
                let (blocks, next) = self.project_inner(raw, false)?;
                return Some((blocks, work + next, false));
            }
        }
        self.project_inner(raw, false)
            .map(|(blocks, work)| (blocks, work, false))
    }

    pub(super) fn project_indented(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        if let Some(body) = self.code_body(raw) {
            let mut context = self.clone();
            context.indented = false;
            context.code = Some(Code {
                language: String::new(),
                fence: (b'`', 3),
            });
            let (mut blocks, work, _) = context.fragment(body)?;
            context.code = None;
            context.indented = true;
            for block in &mut blocks {
                block.ensure_markup().join_previous = false;
            }
            *self = context;
            Some((blocks, work, false))
        } else {
            self.indented = false;
            let path = self.path.clone();
            let (mut blocks, work, replace) = self.project(raw)?;
            for block in &mut blocks {
                let layout = block.ensure_markup();
                if layout
                    .path
                    .iter()
                    .any(|entry| matches!(entry, Indent::Quote { .. }))
                {
                    layout.before = Some(0.);
                    layout.inner_before = crate::typography::GAP;
                } else {
                    layout.before = Some(crate::typography::GAP);
                }
            }
            blocks.insert(
                0,
                Block::Markup {
                    layout: Markup {
                        path,
                        ..Default::default()
                    },
                    block: Box::new(Block::CodeEnd),
                },
            );
            Some((blocks, work, replace))
        }
    }

    pub(super) fn project_inner(
        &mut self,
        raw: &str,
        candidate: bool,
    ) -> Option<(Vec<Block>, usize)> {
        let (source, cutoff) = self.projection_source(raw, candidate)?;
        let mut capture = Capture {
            cutoff,
            ..Default::default()
        };
        let mut blocks = super::super::markdown_impl(&source, false, Some(&mut capture)).0;
        let mut mapping = self.frame_mapping(&capture.context, cutoff);
        let mut keep = capture.flags.into_iter();
        blocks.retain(|block| {
            keep.next().unwrap_or(false) && !matches!(block.content(), Block::CodeEnd)
        });
        let closes_code = self.code.is_some()
            && (capture.context.code.is_none()
                || blocks
                    .iter()
                    .any(|block| matches!(block.content(), Block::CodeHeader(..))));
        for block in &mut blocks {
            self.map_block(block, &mut mapping);
        }
        self.map_path(&mut capture.context.path, &mut mapping);
        for frame in &mut capture.context.frames {
            if let Some((id, _)) = mapping.get(&frame.id) {
                frame.id = *id;
            }
        }
        if closes_code {
            // Leaving a quote can end its fence on the same line that starts outside prose.
            blocks.insert(
                0,
                Block::Markup {
                    layout: Markup {
                        path: self.path.clone(),
                        ..Default::default()
                    },
                    block: Box::new(Block::CodeEnd),
                },
            );
        }
        self.advance_context(raw, &mut blocks, capture.context);
        Some((blocks, source.len()))
    }

    fn projection_source(&self, raw: &str, candidate: bool) -> Option<(String, usize)> {
        let (open, continuation) = self.opening()?;
        let mut source = format!("{open}context\n{continuation}\n");
        if let Some(code) = &self.code {
            source.push_str(&continuation);
            source.extend(std::iter::repeat_n(code.fence.0 as char, code.fence.1));
            source.push_str(&code.language);
            source.push('\n');
        } else if let Some(header) = &self.header {
            source.push_str(header);
        }
        let cutoff = source.len();
        if candidate {
            source.push_str(self.candidate.as_deref()?);
        }
        source.push_str(raw);
        Some((source, cutoff))
    }

    fn frame_mapping(&self, next: &Context, cutoff: usize) -> FrameMap {
        let mut mapping = HashMap::new();
        let previous: HashMap<_, _> = self
            .frames
            .iter()
            .enumerate()
            .map(|(at, frame)| ((frame.column, frame.token.as_str()), (frame.id, at)))
            .collect();
        for frame in &next.frames {
            if frame.source < cutoff
                && let Some(old) = previous.get(&(frame.column, frame.token.as_str()))
            {
                mapping.insert(frame.id, *old);
            }
        }
        mapping
    }

    fn map_path(&mut self, path: &mut [Indent], mapping: &mut FrameMap) {
        for entry in path {
            let id = match entry {
                Indent::Quote { id } | Indent::List { id, .. } => id,
            };
            let local = *id;
            let (mapped, old) = *mapping.entry(local).or_insert_with(|| {
                self.next_id += 1;
                (self.next_id, usize::MAX)
            });
            *id = mapped;
            if let Indent::List { item, .. } = entry
                && let Some(Indent::List {
                    item: current,
                    ordered,
                    ..
                }) = self.path.get(old)
            {
                let seed = if *ordered { self.frames[old].seed } else { 1 };
                *item = current.saturating_add(item.saturating_sub(seed));
            }
        }
    }

    fn map_block(&mut self, block: &mut Block, mapping: &mut FrameMap) {
        let above = super::super::heading_room(block).map(|(above, _)| above);
        let framed = matches!(
            block.content(),
            Block::CodeHeader(..) | Block::Table(_, true)
        );
        if let Block::Markup { layout, .. } = block {
            let before = if layout.markers.is_empty() {
                Vec::new()
            } else {
                layout.path.clone()
            };
            self.map_path(&mut layout.path, mapping);
            for marker in &mut layout.markers {
                if let (Some(Indent::List { item: old, .. }), Some(Indent::List { item: new, .. })) =
                    (before.get(marker.path), layout.path.get(marker.path))
                    && let MarkerKind::Ordered(value) = &mut marker.kind
                {
                    *value = value.saturating_add(new.saturating_sub(*old));
                }
            }
            layout.continuing = self
                .path
                .iter()
                .zip(&layout.path)
                .take_while(|(a, b)| a == b)
                .count();
            let gap = if !layout.markers.is_empty()
                && self
                    .path
                    .iter()
                    .any(|entry| matches!(entry, Indent::List { .. }))
            {
                crate::typography::ITEM_GAP
            } else if let Some(room) = above.or(self.below) {
                room
            } else if framed || self.blank || layout.path.len() > self.path.len() {
                crate::typography::GAP
            } else {
                0.
            };
            let quote = layout.path[..layout.continuing]
                .iter()
                .any(|entry| matches!(entry, Indent::Quote { .. }));
            layout.before = Some(if quote { 0. } else { gap });
            layout.inner_before = if quote { gap } else { 0. };
        }
    }

    fn advance_context(&mut self, raw: &str, blocks: &mut [Block], mut next: Context) {
        next.next_id = self.next_id;
        next.blank = super::super::container_blank(raw);
        if blocks.is_empty() {
            next.below = self.below;
        }
        next.table = blocks.iter().rev().find_map(crate::document_table::layout);
        if let Some(table) = &self.table
            && blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(_, false)))
        {
            crate::document_table::append(table, blocks);
            next.table = Some(table.clone());
        }
        if next.code.is_none()
            && !blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(..)))
        {
            next.header = None;
            next.table = None;
            next.candidate = None;
        }
        if next.header.is_none()
            && next.code.is_none()
            && raw.len() <= 4096
            && raw.contains('|')
            && blocks.len() == 1
            && matches!(blocks[0].content(), Block::Paragraph(..))
        {
            next.candidate = Some(raw.to_owned());
        }
        *self = next;
    }

    pub(crate) fn preview(&self, raw: &str) -> (Block, usize) {
        if !self.bounded() {
            return (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0);
        }
        // Code shows as it is. Prose shows as it will look once its marks close.
        let closed = if self.in_code() {
            raw.into()
        } else {
            super::super::unfinished::close_marks(raw)
        };
        let raw = closed.as_ref();
        let mut context = self.clone();
        context.table = None;
        context.candidate = None;
        if let Some((mut blocks, work, _)) = context.project(raw) {
            if let Some(table) = &self.table {
                crate::document_table::provisional(table, &mut blocks);
            }
            if !blocks.is_empty() {
                let index = blocks
                    .iter()
                    .position(|block| !matches!(block.content(), Block::CodeEnd))
                    .unwrap_or(0);
                return (blocks.swap_remove(index), work);
            }
            return (Block::Live(String::new()), work);
        }
        if super::super::container_prefix(raw) {
            let (blocks, _) = super::super::markdown_stream(raw);
            (
                blocks
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| Block::Live(String::new())),
                raw.len(),
            )
        } else {
            (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0)
        }
    }

    pub(crate) fn fragment(&mut self, raw: &str) -> Option<(Vec<Block>, usize, bool)> {
        let (_, continuation) = self.opening()?;
        let source = format!(
            "{continuation}{}x{raw}",
            if self.indented { "    " } else { "" }
        );
        self.candidate = None;
        let table = self.table.take();
        let (mut blocks, work, _) = self.project(&source)?;
        if let Some(first) = blocks.first_mut() {
            let run = match first.content_mut() {
                Block::Paragraph(runs, _) => runs.first_mut(),
                Block::Highlighted(runs) => runs.first_mut(),
                Block::Table(cells, _) => std::sync::Arc::make_mut(cells)
                    .first_mut()
                    .and_then(|cell| cell.first_mut()),
                _ => None,
            };
            if let Some(run) = run
                && run.text.starts_with('x')
            {
                run.text.remove(0);
            }
            first.ensure_markup().join_previous = true;
        }
        // Strip the parser prefix before sharing the cells with the copy action.
        if let Some(table) = &table {
            crate::document_table::provisional(table, &mut blocks);
        }
        self.table = table;
        Some((blocks, work, false))
    }

    pub(crate) fn preview_fragment(&self, raw: &str) -> (Block, usize) {
        if !self.bounded() {
            let mut block = Block::Live(raw.trim_end_matches(['\r', '\n']).into());
            block.ensure_markup().join_previous = true;
            return (block, 0);
        }
        let mut context = self.clone();
        let (mut block, work) = context
            .fragment(raw)
            .map(|(blocks, work, _)| {
                (
                    blocks
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| Block::Live(String::new())),
                    work,
                )
            })
            .unwrap_or_else(|| (Block::Live(raw.trim_end_matches(['\r', '\n']).into()), 0));
        block.ensure_markup().join_previous = true;
        (block, work)
    }

    fn container_body<'a>(&self, mut raw: &'a str) -> Option<&'a str> {
        if self.path.is_empty() || self.frames.len() != self.path.len() {
            return None;
        }
        let mut column = 0;
        for (frame, entry) in self.frames.iter().zip(&self.path) {
            let end = advance(frame.column, &frame.token);
            match entry {
                // A quote permits up to three leading spaces and one optional space
                // after '>' on each line, independently of the opening line.
                Indent::Quote { .. } => {
                    let marker = raw.trim_start_matches(' ');
                    if raw.len() - marker.len() > 3 {
                        return None;
                    }
                    raw = marker.strip_prefix('>')?;
                    raw = raw.strip_prefix(' ').unwrap_or(raw);
                }
                Indent::List { .. } => {
                    for _ in column..end {
                        if raw.is_empty() || raw.starts_with(['\r', '\n']) {
                            break;
                        }
                        raw = raw.strip_prefix(' ')?;
                    }
                }
            }
            column = end;
        }
        Some(raw)
    }

    pub(crate) fn code_body<'a>(&self, raw: &'a str) -> Option<&'a str> {
        if self.indented {
            let raw = self.container_body(raw)?;
            return raw
                .strip_prefix("    ")
                .or_else(|| raw.strip_prefix('\t'))
                .or_else(|| {
                    raw.trim_matches(['\r', '\n', ' ', '\t'])
                        .is_empty()
                        .then(|| raw.trim_start_matches([' ', '\t']))
                });
        }
        let code = self.code.as_ref()?;
        let body = self.container_body(raw)?;
        let line = body.trim_start_matches(' ');
        let fence = line.trim_end_matches([' ', '\r', '\n']);
        if body.len() - line.len() < 4
            && fence.len() >= code.fence.1
            && fence.bytes().all(|byte| byte == code.fence.0)
        {
            return None;
        }
        Some(body)
    }
}
