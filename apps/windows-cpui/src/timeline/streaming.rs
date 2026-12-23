use super::{
    Block, Container, Row, Stream, Timeline, TrackedSelection, Vector, affects_selection, markdown,
    remap_selection, selected_rows,
};

impl Timeline {
    pub fn delta(&mut self, id: &str, delta: &str) {
        if let Some(pending) = self.final_messages.get_mut(id) {
            pending.suffix.push_str(delta);
            return;
        }
        self.live_revision += 1;
        if let Some(call) = self.tools.get_mut(id) {
            call.append_output(delta);
            return;
        }
        if let Some(thought) = self.thoughts.get_mut(id) {
            thought.delta(delta);
            if let Some(ordinal) = self.ids.get(id).copied() {
                self.projection.text_delta(ordinal, delta, 1);
            }
            return;
        }
        let accepted = self.stream_delta(id, delta);
        if accepted != 0 {
            self.actions.delta(id, &delta[..accepted]);
        }
    }
    pub(super) fn stream_delta(&mut self, id: &str, delta: &str) -> usize {
        let Some(&ordinal) = self.ids.get(id) else {
            return 0;
        };
        let first = if let Some(last) = self.rows.back().filter(|row| row.ordinal == ordinal) {
            self.rows.len() - 1 - last.part
        } else {
            self.bound(ordinal, false)
        };
        let Some(state) = self.streaming.get_mut(id) else {
            return 0;
        };

        let previous_part = state.part;
        let mut stream = StreamRows {
            rows: &mut self.rows,
            selection: &mut self.selection,
            first,
            pos: first + state.part,
            state,
            ordinal,
        };
        for line in delta.split_inclusive('\n') {
            stream.push_line(line);
        }
        if state.part != previous_part {
            self.projection.rows_changed(ordinal, state.part + 1);
        }
        delta.len()
    }
}
type Fence = (u8, usize);

struct StreamRows<'a> {
    rows: &'a mut Vector<Row>,
    selection: &'a mut Option<TrackedSelection>,
    first: usize,
    pos: usize,
    state: &'a mut Stream,
    ordinal: u64,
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
            self.extend_code(chunk, text.as_deref(), continued);
            let Some(text) = text else {
                self.preview_tail(continued);
                break;
            };
            self.complete_line(&text, continued);
        }
    }

    fn extend_code(&mut self, chunk: &str, text: Option<&str>, continued: bool) {
        if let Some(Block::CodeHeader(_, code)) = self
            .state
            .header
            .and_then(|part| self.rows.get_mut(self.first + part))
            .map(|row| row.block.content_mut())
        {
            code.push_str(chunk);
        }
        let current_raw = text.unwrap_or(&self.state.tail_raw);
        if let Some(Block::CodeHeader(_, code)) = self
            .state
            .container_header
            .and_then(|part| self.rows.get_mut(self.first + part))
            .map(|row| row.block.content_mut())
        {
            let body = if continued && self.state.container_tail.in_code() {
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
        let previous = selected_rows(self.selection, self.rows, self.pos, self.pos + 1);
        let (block, work) = if self.state.table_fragments {
            (
                self.state
                    .container_tail
                    .literal_fragment(&self.state.tail_raw, continued),
                0,
            )
        } else if self.state.fence.is_some() {
            (self.code_tail(), self.state.tail_raw.len())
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
        self.rows.get_mut(self.pos).unwrap().block = block;
        if let Some(previous) = previous {
            remap_selection(self.selection, &previous, self.rows, self.pos, self.pos + 1);
        }
    }

    /// The unfinished line of an open code block, in its card and colors like the ones above it.
    fn code_tail(&mut self) -> Block {
        let state = &mut *self.state;
        let text = state.tail_raw.as_str();
        // It can be the end of the block.
        let closing = state.fence.is_some_and(|(mark, _)| {
            let text = text.trim();
            !text.is_empty() && text.bytes().all(|b| b == mark)
        });
        match &mut state.syntax {
            Some(syntax) if !closing && !text.is_empty() => syntax.unfinished(text),
            _ => Block::Live(String::new()),
        }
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
        self.prose_line(&state.tail_raw)
    }

    /// A line of the open paragraph, which keeps close to the lines above it.
    fn prose_line(&self, line: &str) -> Block {
        let mut block = crate::document::unfinished(line);
        if !self.state.buffer.trim().is_empty() && !matches!(block, Block::Live(_)) {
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
        let mut replacement = Replacement {
            tail: self.rows.remove(self.pos),
            start: self.pos,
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
        self.rows.insert(
            self.pos,
            Row {
                ordinal: self.ordinal,
                part: self.state.part,
                block: Block::Live(String::new()),
            },
        );
        self.state.physical_continuation = !text.ends_with('\n');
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
            self.flush(true, replacement);
            self.state.container = None;
            self.state.container_tail = Default::default();
            replacement.mapped = true;
            replacement.start = self.pos;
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
        if let Some(Block::CodeHeader(_, code)) = self
            .state
            .header
            .and_then(|part| self.rows.get_mut(self.first + part))
            .map(|row| row.block.content_mut())
        {
            code.truncate(code.len().saturating_sub(text.len()));
        }
        self.state.fence = None;
        self.state.syntax = None;
        self.state.header = None;
        vec![Block::CodeEnd]
    }

    fn open_fence(&mut self, key: Fence, fence: &str, replacement: &mut Replacement) -> Vec<Block> {
        self.flush(true, replacement);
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
            self.flush(line.trim().is_empty(), replacement);
        } else {
            // Before the buffer has this line, as the unfinished line was shown.
            let shown = (self.state.container.is_none() && !self.state.table_fragments)
                .then(|| self.prose_line(line));
            self.state.buffer.push_str(text);
            let boundary = self.state.container.is_none()
                && (line.trim().is_empty() || self.state.buffer.len() >= 65536);
            // The rule under a header makes the lines so far a table.
            let table = shown.is_some() && crate::document::table_rule(line);
            if boundary
                || table
                || self.state.buffer.len() >= self.state.next_parse
                    && (!self.state.table_fragments || text.ends_with('\n'))
            {
                self.flush(boundary, replacement);
            } else {
                let parts = match shown {
                    Some(block) => vec![block],
                    None => self.preview_blocks(text, continued, replacement),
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
            if replace && self.pos > self.first + self.state.start {
                let previous = self.rows.remove(self.pos - 1);
                self.pos -= 1;
                self.state.part -= 1;
                replacement.start = self.pos;
                replacement.preceding = Some(previous);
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
            self.rows.insert(
                self.pos,
                Row {
                    ordinal: self.ordinal,
                    part: self.state.part,
                    block,
                },
            );
            self.state.part += 1;
            self.pos += 1;
        }
    }

    fn restore_selection(&mut self, replacement: Replacement) {
        if replacement.mapped || self.selection.is_none() {
            return;
        }
        if let Some(previous) = replacement.preceding {
            remap_selection(
                self.selection,
                &[previous, replacement.tail],
                self.rows,
                replacement.start,
                self.pos,
            );
        } else {
            remap_selection(
                self.selection,
                std::slice::from_ref(&replacement.tail),
                self.rows,
                replacement.start,
                self.pos,
            );
        }
    }
    fn flush(&mut self, boundary: bool, replacement: &mut Replacement) {
        let state = &mut *self.state;
        replacement.mapped = !state.buffer.is_empty();
        let tail = &replacement.tail;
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
        Self::replace_buffer(
            self.rows,
            self.first,
            &mut self.pos,
            state,
            self.selection,
            tail,
            blocks,
        );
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

    fn replace_buffer(
        rows: &mut Vector<Row>,
        first: usize,
        pos: &mut usize,
        state: &mut Stream,
        selection: &mut Option<TrackedSelection>,
        tail: &Row,
        blocks: Vec<Block>,
    ) {
        let ordinal = tail.ordinal;
        let start = first + state.start;
        let mut selected = selected_rows(selection, rows, start, *pos);
        if selected.is_none() && affects_selection(selection, tail.ordinal, state.start) {
            selected = Some(Vec::new());
        }
        if let Some(selected) = &mut selected {
            selected.push(tail.clone());
        }
        let suffix = (*pos < rows.len()).then(|| rows.split_off(*pos));
        rows.truncate(start);
        state.part = state.start;
        state.container_header = None;
        for block in blocks {
            if matches!(block.content(), Block::CodeHeader(..)) {
                state.container_header = Some(state.part);
            }
            rows.push_back(Row {
                ordinal,
                part: state.part,
                block,
            });
            state.part += 1;
        }
        *pos = rows.len();
        if let Some(suffix) = suffix {
            rows.append(suffix);
        }
        if let Some(selected) = selected {
            remap_selection(selection, &selected, rows, start, *pos);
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
