use super::{
    Block, Container, Row, Stream, Timeline, TrackedSelection, Vector, markdown, remap_selection,
    selected_rows,
};

impl Timeline {
    pub fn delta(&mut self, id: &str, delta: &str) {
        if delta.is_empty() {
            return;
        }
        if let Some(pending) = self.final_messages.get_mut(id) {
            pending.suffix.push_str(delta);
            return;
        }
        if let Some(call) = self.tools.get_mut(id) {
            call.append_output(delta);
        } else if let Some(thought) = self.thoughts.get_mut(id) {
            thought.delta(delta);
            if let Some(ordinal) = self.ids.get(id).copied() {
                self.projection.text_delta(ordinal, delta, 1);
            }
        } else if let Some(state) = self.streaming.get_mut(id) {
            let ordinal = state.ordinal;
            let first = if let Some(last) = self.rows.back().filter(|row| row.ordinal == ordinal) {
                self.rows.len() - 1 - last.part
            } else {
                super::raw_position(&self.rows, ordinal, 0)
            };
            let previous_part = state.part;
            state.append(&mut self.rows, &mut self.selection, first, delta);
            if state.part != previous_part {
                self.projection.rows_changed(ordinal, state.part + 1);
            }
            self.actions.delta(id, delta);
        } else {
            return;
        }
        self.live_revision += 1;
    }
}

impl Stream {
    /// Initial rows have no selection yet. The caller remaps the previous item as a whole.
    pub(super) fn start(rows: &mut Vector<Row>, ordinal: u64, text: &str) -> Self {
        let first = rows.len();
        rows.push_back(Row {
            ordinal,
            part: 0,
            block: Block::Live(String::new()),
        });
        let mut state = Self {
            ordinal,
            ..Self::default()
        };
        state.append(rows, &mut None, first, text);
        state
    }

    fn append(
        &mut self,
        rows: &mut Vector<Row>,
        selection: &mut Option<TrackedSelection>,
        first: usize,
        delta: &str,
    ) {
        let mut stream = StreamRows {
            rows,
            selection,
            first,
            suffix: None,
            state: self,
        };
        for line in delta.split_inclusive('\n') {
            stream.push_line(line);
        }
        if let Some(suffix) = stream.suffix {
            stream.rows.append(suffix);
        }
    }
}
type Fence = (u8, usize);

struct StreamRows<'a> {
    rows: &'a mut Vector<Row>,
    selection: &'a mut Option<TrackedSelection>,
    first: usize,
    suffix: Option<Vector<Row>>,
    state: &'a mut Stream,
}

struct Replacement {
    start: usize,
    tail: Row,
    preceding: Option<Row>,
    mapped: bool,
}

impl StreamRows<'_> {
    fn push_line(&mut self, mut remaining: &str) {
        while !remaining.is_empty() {
            let continued = self.state.physical_continuation;
            let tail = &mut self.state.tail_raw;
            // Bound the layout of a single unfinished line during an unbroken stream.
            let room = 4096usize.saturating_sub(tail.len());
            let end = remaining.floor_char_boundary(room.min(remaining.len()));
            let chunk = &remaining[..end];
            tail.push_str(chunk);
            remaining = &remaining[end..];
            let complete = tail.ends_with('\n') || !remaining.is_empty() || tail.len() >= 4096;
            let text = complete.then(|| std::mem::take(tail));
            self.extend_code(text.as_deref(), continued);
            let Some(text) = text else {
                self.preview_tail(continued);
                break;
            };
            self.complete_line(&text, continued);
        }
    }

    fn extend_code(&mut self, text: Option<&str>, continued: bool) {
        let current_raw = text.unwrap_or(&self.state.tail_raw);
        if let Some(Block::CodeHeader(_, code)) = self
            .state
            .header
            .or(self.state.container_header)
            .and_then(|part| self.rows.get_mut(self.first + part))
            .map(|row| row.block.content_mut())
        {
            let body = if let Some((mark, _)) = self.state.fence {
                // The copy button and preview omit a possible closing fence until it is code.
                let closing = text.is_none() && !continued && {
                    let line = current_raw.trim();
                    !line.is_empty() && line.bytes().all(|b| b == mark)
                };
                (!closing).then_some(current_raw)
            } else if continued && self.state.container_tail.in_code() {
                Some(current_raw)
            } else {
                self.state.container_tail.code_body(current_raw)
            };
            if let Some(body) = body {
                code.push_str(body.get(self.state.code_pending_len..).unwrap_or(""));
                self.state.code_pending_len = body.len();
            } else if self.state.code_pending_len != 0 {
                code.truncate(code.len().saturating_sub(self.state.code_pending_len));
                self.state.code_pending_len = 0;
            }
        }
        if text.is_some() {
            self.state.code_pending_len = 0;
        }
    }

    fn preview_tail(&mut self, continued: bool) {
        let pos = self.first + self.state.part;
        let previous = selected_rows(
            self.selection,
            self.state.ordinal,
            std::iter::once(&self.rows[pos]),
        );
        let (block, work) = if self.state.table_fragments {
            (
                self.state
                    .container_tail
                    .literal_fragment(&self.state.tail_raw, continued),
                0,
            )
        } else if self.state.fence.is_some() {
            (self.code_tail(continued), self.state.tail_raw.len())
        } else if continued {
            self.state
                .container_tail
                .preview_fragment(&self.state.tail_raw)
        } else if self.state.container.is_some()
            || crate::document::container_prefix(&self.state.tail_raw)
        {
            self.state.container_tail.preview(&self.state.tail_raw)
        } else {
            (self.prose_tail(), self.state.tail_raw.len())
        };
        #[cfg(test)]
        {
            self.state.tail_parsed_bytes += work;
        }
        #[cfg(not(test))]
        let _ = work;
        self.rows.get_mut(pos).unwrap().block = block;
        if let Some(previous) = previous {
            remap_selection(self.selection, previous, self.rows, pos, pos + 1);
        }
    }

    fn code_tail(&self, continued: bool) -> Block {
        let state = &*self.state;
        if state.code_pending_len == 0 {
            return Block::Live(String::new());
        }
        let mut block = crate::syntax::Code::unfinished(&state.tail_raw);
        if continued {
            block.ensure_markup().join_previous = true;
        }
        block
    }

    fn prose_tail(&self) -> Block {
        let state = &*self.state;
        if let Some(header) = &state.table
            && state.tail_raw.trim_start().starts_with('|')
            && let Some(row) = crate::document::unfinished_row(header, &state.tail_raw)
        {
            let mut row = [row];
            if let Some(layout) = &state.table_layout {
                crate::document_table::provisional(layout, &mut row);
            }
            let [row] = row;
            return row;
        }
        Self::prose_line(&state.buffer, &state.tail_raw)
    }

    /// A line of the open paragraph, which keeps close to the lines above it.
    fn prose_line(before: &str, line: &str) -> Block {
        let mut block = crate::document::unfinished(line);
        if !before.trim().is_empty() && !matches!(block, Block::Live(_)) {
            block.ensure_markup().before = Some(0.);
        }
        block
    }

    fn complete_line(&mut self, text: &str, continued: bool) {
        let line = text.strip_suffix('\n').unwrap_or(text);
        if !text.ends_with('\n') && self.state.container_tail.in_table() {
            self.state.table_fragments = true;
        }
        let fence = line.trim_start();
        let raw_marker = fence
            .as_bytes()
            .first()
            .filter(|&&b| b == b'`' || b == b'~')
            .copied()
            .map(|b| (b, fence.bytes().take_while(|c| *c == b).count()))
            .filter(|(_, n)| *n >= 3 && !continued);
        // Detach later items once per delta, only when a line is committed.
        let pos = self.first + self.state.part;
        if pos + 1 < self.rows.len() {
            self.suffix = Some(self.rows.split_off(pos + 1));
        }
        let mut replacement = Replacement {
            tail: self.rows.pop_back().unwrap(),
            start: pos,
            preceding: None,
            mapped: false,
        };
        if self.state.fence.is_none() && !continued {
            self.update_container(line, raw_marker, &mut replacement);
        }
        let marker = if self.state.container.is_some() {
            None
        } else {
            raw_marker
        };
        let parts = match (self.state.fence, marker) {
            (Some((b, n)), Some((close, count)))
                if b == close && count >= n && fence[count..].trim().is_empty() =>
            {
                self.close_fence(text)
            }
            (None, Some(key)) => self.open_fence(key, fence, &mut replacement),
            (Some(_), _) => self.state.syntax.as_mut().unwrap().lines(text),
            (None, _) => self.markdown_line(text, line, continued, &mut replacement),
        };
        self.insert_blocks(parts, continued, false);
        self.restore_selection(replacement);
        if self.state.fence.is_some() || marker.is_some() || self.state.table.is_some() {
            self.state.start = self.state.part;
        }
        self.rows.push_back(Row {
            ordinal: self.state.ordinal,
            part: self.state.part,
            block: Block::Live(String::new()),
        });
        self.state.physical_continuation = !text.ends_with('\n');
        self.state.committed += text.len();
        if text.ends_with('\n') {
            self.state.table_fragments = false;
        }
    }

    fn update_container(
        &mut self,
        line: &str,
        raw_marker: Option<Fence>,
        replacement: &mut Replacement,
    ) {
        let prefix = crate::document::container_prefix(line);
        let close = self.state.container.as_ref().is_some_and(|container| {
            container.fence.is_none()
                && !prefix
                && !line.trim().is_empty()
                && !(line.starts_with(' ') || line.starts_with('\t'))
                && (container.blank || raw_marker.is_some())
        });
        if close {
            self.flush_before_line(replacement);
            self.state.container = None;
            self.state.container_tail = Default::default();
        }
        if prefix {
            self.state.container.get_or_insert_with(Container::default);
        }
        if let Some(container) = &mut self.state.container {
            let marker = crate::document::container_fence(line);
            match (container.fence, marker) {
                (Some((kind, length)), Some((close, count, true)))
                    if kind == close && count >= length =>
                {
                    container.fence = None
                }
                (None, Some((kind, count, _))) => container.fence = Some((kind, count)),
                _ => {}
            }
            container.blank = container.fence.is_none() && crate::document::container_blank(line);
        }
    }

    fn close_fence(&mut self, text: &str) -> Vec<Block> {
        if let Some(header) = self.state.header
            && let Some(Block::CodeHeader(language, code)) = self
                .rows
                .get_mut(self.first + header)
                .map(|row| row.block.content_mut())
        {
            code.truncate(code.len().saturating_sub(text.len()));
            if let Some(fence) = super::LiveFence::from_header(
                language,
                code,
                self.state.committed,
                header + 1..self.state.part,
            ) {
                self.state.closed.push(fence);
            }
        }
        self.state.fence = None;
        self.state.syntax = None;
        self.state.header = None;
        vec![Block::CodeEnd]
    }

    fn open_fence(&mut self, key: Fence, fence: &str, replacement: &mut Replacement) -> Vec<Block> {
        self.flush_before_line(replacement);
        self.state.table = None;
        self.state.table_layout = None;
        self.state.fence = Some(key);
        let language = fence[key.1..]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_owned();
        self.state.syntax = Some(crate::syntax::Code::new(&language));
        self.state.header = Some(self.state.part);
        vec![Block::CodeHeader(language, String::new())]
    }

    fn markdown_line(
        &mut self,
        text: &str,
        line: &str,
        continued: bool,
        replacement: &mut Replacement,
    ) -> Vec<Block> {
        if self.state.table.is_some() {
            if let Some(parts) = self.table_line(text, line) {
                return parts;
            }
            self.state.table = None;
            self.state.table_layout = None;
            self.state.buffer.push_str(text);
            self.flush(line.trim().is_empty(), Some(&replacement.tail));
            replacement.mapped = true;
        } else {
            let prose = self.state.container.is_none() && !self.state.table_fragments;
            let before = self.state.buffer.len();
            self.state.buffer.push_str(text);
            let boundary = self.state.container.is_none()
                && (line.trim().is_empty() || self.state.buffer.len() >= 65536);
            // The rule under a header makes the lines so far a table.
            let table = prose && crate::document::table_rule(line);
            if boundary
                || table
                || self.state.buffer.len() >= self.state.next_parse
                    && (!self.state.table_fragments || text.ends_with('\n'))
            {
                self.flush(boundary, Some(&replacement.tail));
                replacement.mapped = true;
            } else {
                let parts = if prose {
                    vec![Self::prose_line(&self.state.buffer[..before], line)]
                } else {
                    self.preview_blocks(text, continued, replacement)
                };
                self.insert_blocks(parts, continued, true);
            }
        }
        Vec::new()
    }

    fn table_line(&mut self, text: &str, line: &str) -> Option<Vec<Block>> {
        let header = self.state.table.as_ref()?;
        let source = format!("{header}{text}");
        #[cfg(test)]
        {
            self.state.parsed_bytes += source.len();
        }
        let mut parsed = markdown(&source);
        let body = parsed
            .iter()
            .position(|block| matches!(block.content(), Block::Table(_, false)));
        if let Some(body) = body.filter(|body| {
            !line.trim().is_empty()
                && parsed[..*body]
                    .iter()
                    .filter(|block| !matches!(block.content(), Block::InlineImage { .. }))
                    .all(|block| matches!(block.content(), Block::Table(_, true)))
                && parsed[body + 1..]
                    .iter()
                    .all(|block| matches!(block.content(), Block::InlineImage { .. }))
        }) {
            parsed.drain(..body);
            if let Some(layout) = &self.state.table_layout {
                crate::document_table::append(layout, &mut parsed);
            }
            Some(parsed)
        } else {
            None
        }
    }

    fn preview_blocks(
        &mut self,
        text: &str,
        continued: bool,
        replacement: &mut Replacement,
    ) -> Vec<Block> {
        if self.state.table_fragments {
            return vec![self.state.container_tail.literal_fragment(text, continued)];
        }
        (if continued {
            self.state.container_tail.fragment(text)
        } else {
            self.state.container_tail.project(text)
        })
        .map(|(blocks, work, replace)| {
            #[cfg(test)]
            {
                self.state.tail_parsed_bytes += work;
            }
            #[cfg(not(test))]
            let _ = work;
            if replace && self.state.part > self.state.start {
                replacement.preceding = self.rows.pop_back();
                self.state.part -= 1;
                replacement.start = self.rows.len();
            }
            blocks
        })
        .unwrap_or_else(|| {
            let (blocks, capture) = crate::document::markdown_stream(text);
            self.state.container_tail = capture.finish(&blocks);
            #[cfg(test)]
            {
                self.state.tail_parsed_bytes += text.len();
            }
            blocks
        })
    }

    fn insert_blocks(&mut self, parts: Vec<Block>, continued: bool, container: bool) {
        for (index, mut block) in parts.into_iter().enumerate() {
            if continued && index == 0 {
                block.ensure_markup().join_previous = true;
            }
            if container && matches!(block.content(), Block::CodeHeader(..)) {
                self.state.container_header = Some(self.state.part);
            }
            self.rows.push_back(Row {
                ordinal: self.state.ordinal,
                part: self.state.part,
                block,
            });
            self.state.part += 1;
        }
    }

    fn restore_selection(&mut self, replacement: Replacement) {
        if replacement.mapped || self.selection.is_none() {
            return;
        }
        let rows = replacement.preceding.iter().chain([&replacement.tail]);
        if let Some(old) = selected_rows(self.selection, self.state.ordinal, rows) {
            remap_selection(
                self.selection,
                old,
                self.rows,
                replacement.start,
                self.rows.len(),
            );
        }
    }

    fn flush_before_line(&mut self, replacement: &mut Replacement) {
        // The preview belongs to the next paragraph, even if the previous one repeats its text.
        self.flush(true, None);
        replacement.start = self.rows.len();
        replacement.tail.part = self.state.part;
    }

    fn flush(&mut self, boundary: bool, tail: Option<&Row>) {
        let state = &mut *self.state;
        if state.buffer.is_empty() {
            return;
        }
        #[cfg(test)]
        {
            state.parsed_bytes += state.buffer.len();
        }
        let blocks = if state.container.is_some() {
            let (blocks, capture) = crate::document::markdown_stream(&state.buffer);
            state.container_tail = capture.finish(&blocks);
            blocks
        } else if boundary {
            markdown(&state.buffer)
        } else {
            // More of the paragraph follows, and can close what is open.
            markdown(&crate::document::closed(&state.buffer))
        };
        let table = state.container.is_none()
            && blocks
                .iter()
                .any(|block| matches!(block.content(), Block::Table(_, true)));
        let table_layout = blocks.iter().rev().find_map(crate::document_table::layout);
        self.replace_buffer(tail, blocks);
        let state = &mut *self.state;
        if table {
            Self::track_table(state, table_layout);
        }
        if boundary || state.table.is_some() {
            state.buffer.clear();
            state.next_parse = 0;
            state.start = state.part;
            if boundary {
                state.table = None;
                state.table_layout = None;
            }
        } else {
            // Geometric reparsing keeps the total parsed bytes linear in the stream.
            state.next_parse = state.buffer.len().saturating_mul(2).max(128);
        }
    }

    fn replace_buffer(&mut self, tail: Option<&Row>, blocks: Vec<Block>) {
        let start = self.first + self.state.start;
        let old = (start..self.rows.len())
            .map(|at| &self.rows[at])
            .chain(tail);
        let selected = selected_rows(self.selection, self.state.ordinal, old);
        self.rows.truncate(start);
        self.state.part = self.state.start;
        self.state.container_header = None;
        self.insert_blocks(blocks, false, true);
        if let Some(selected) = selected {
            remap_selection(self.selection, selected, self.rows, start, self.rows.len());
        }
    }

    fn track_table(state: &mut Stream, table_layout: Option<crate::document_table::RowLayout>) {
        let content_end = state.buffer.trim_end().len();
        state.table_layout = table_layout;
        #[cfg(test)]
        {
            state.parsed_bytes += state.buffer.len();
        }
        state.table =
            pulldown_cmark::Parser::new_ext(&state.buffer, pulldown_cmark::Options::ENABLE_TABLES)
                .into_offset_iter()
                .find_map(|(event, range)| {
                    (range.end >= content_end
                        && matches!(
                            event,
                            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Table(_))
                        ))
                    .then(|| {
                        state.buffer[range.start..]
                            .split_inclusive('\n')
                            .take(2)
                            .collect::<String>()
                    })
                })
                .filter(|header| header.len() <= 4096);
        if state.table.is_none() {
            state.table_layout = None;
        }
    }
}
