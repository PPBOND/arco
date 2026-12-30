use super::Timeline;
use crate::{
    document::{Block, Run},
    hot_sessions::Budget,
};
use arco_proto::{
    ContentBlock, InteractionRequest, Item, ItemKind, MessageSource, RequestBody,
    RequestResolution, ToolCall, ToolContent,
};
use std::mem::size_of;

fn slots<T>(budget: &mut Budget, count: usize) -> Option<()> {
    budget.add(count.checked_mul(size_of::<T>().checked_add(32)?)?)
}
fn optional(budget: &mut Budget, text: &Option<String>) -> Option<()> {
    if let Some(text) = text {
        budget.string(text)?;
    }
    Some(())
}
fn runs(budget: &mut Budget, values: &Vec<Run>) -> Option<()> {
    budget.add(values.capacity().checked_mul(size_of::<Run>())?)?;
    for run in values {
        budget.add(run.text.capacity())?;
        if let Some(link) = &run.link {
            budget.add(link.capacity())?;
        }
    }
    Some(())
}
fn block(budget: &mut Budget, mut block: &Block) -> Option<()> {
    while let Block::Markup {
        layout,
        block: content,
    } = block
    {
        budget.add(size_of::<Block>())?;
        slots::<crate::document::Indent>(budget, layout.path.capacity())?;
        slots::<crate::document::Marker>(budget, layout.markers.capacity())?;
        block = content;
    }
    match block {
        Block::Paragraph(crate::document::ParagraphRuns::Inline(text, _), _)
        | Block::Highlighted(text) => runs(budget, text)?,
        Block::Paragraph(crate::document::ParagraphRuns::Shared(run, _), _) => {
            budget.add(size_of::<Run>() + 2 * size_of::<usize>())?;
            budget.string(&run.text)?;
            optional(budget, &run.link)?;
        }
        Block::Table(cells, _) => table_bytes(budget, cells)?,
        Block::Answered(rows) => {
            slots::<crate::user_message::Answer>(budget, rows.capacity())?;
            for row in rows {
                budget.string(&row.question)?;
                budget.string(&row.answer)?;
            }
        }
        Block::CodeHeader(language, text) => {
            budget.string(language)?;
            budget.string(text)?;
        }
        Block::From(source) => budget.add(source.bytes())?,
        Block::User(text)
        | Block::Thought(text)
        | Block::Formula(text)
        | Block::Diagram(text)
        | Block::Tool(text)
        | Block::Request(text)
        | Block::Note(text)
        | Block::Notice(_, text)
        | Block::Live(text) => budget.string(text)?,
        Block::InlineImage { path, alt } => {
            budget.string(path)?;
            budget.string(alt)?;
        }
        Block::Image(picture) => {
            let picture = picture.try_borrow().ok()?;
            // An encoded image is plain data and is counted as such: one above the first screen
            // stays encoded until it is scrolled into view.
            if picture.pending_decode() {
                return None;
            }
            budget.add(picture.memory_usage())?;
        }
        Block::CodeFold(_) | Block::CodeEnd | Block::Rule | Block::TurnEnd => {}
        Block::Markup { .. } => unreachable!(),
    }
    Some(())
}

/// What the blocks of a parsed answer take, outside of a timeline.
pub(crate) fn blocks_bytes(blocks: &Vec<Block>) -> usize {
    let mut budget = Budget::new(usize::MAX);
    let _ = slots::<Block>(&mut budget, blocks.capacity());
    for value in blocks {
        let _ = block(&mut budget, value);
    }
    budget.finish()
}

fn table_bytes(budget: &mut Budget, cells: &[Vec<Run>]) -> Option<()> {
    budget.add(2 * size_of::<usize>())?;
    slots::<Vec<Run>>(budget, cells.len())?;
    for cell in cells {
        runs(budget, cell)?;
    }
    Some(())
}
pub(crate) fn value(budget: &mut Budget, value: &serde_json::Value) -> Option<()> {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        budget.add(size_of::<serde_json::Value>() + 32)?;
        match value {
            serde_json::Value::String(text) => budget.string(text)?,
            serde_json::Value::Array(values) => {
                slots::<serde_json::Value>(budget, values.capacity())?;
                pending.extend(values);
            }
            serde_json::Value::Object(values) => {
                slots::<(String, serde_json::Value)>(budget, values.len().checked_mul(2)?)?;
                for (key, value) in values {
                    budget.string(key)?;
                    pending.push(value);
                }
            }
            _ => {}
        }
    }
    Some(())
}
pub(crate) fn tool_call(budget: &mut Budget, tool: &ToolCall) -> Option<()> {
    budget.add(size_of::<ToolCall>())?;
    budget.string(&tool.call_id)?;
    budget.string(&tool.title)?;
    optional(budget, &tool.name)?;
    for source in [&tool.input, &tool.output].into_iter().flatten() {
        value(budget, source)?;
    }
    slots::<ToolContent>(budget, tool.content.capacity())?;
    for content in &tool.content {
        match content {
            ToolContent::Text { text } => budget.string(text)?,
            ToolContent::Diff {
                path,
                old_text,
                new_text,
                unified,
            } => {
                budget.string(path)?;
                for text in [old_text, new_text, unified] {
                    optional(budget, text)?;
                }
            }
            ToolContent::Terminal {
                command,
                cwd,
                output,
                ..
            } => {
                optional(budget, command)?;
                optional(budget, cwd)?;
                budget.string(output)?;
            }
            ToolContent::Image { mime_type, data } => {
                budget.string(mime_type)?;
                budget.string(data)?;
            }
        }
    }
    slots::<arco_proto::ToolLocation>(budget, tool.locations.capacity())?;
    for location in &tool.locations {
        budget.string(&location.path)?;
    }
    slots::<String>(budget, tool.child_thread_ids.capacity())?;
    for child in &tool.child_thread_ids {
        budget.string(child)?;
    }
    Some(())
}
fn request(budget: &mut Budget, request: &InteractionRequest) -> Option<()> {
    budget.add(size_of::<InteractionRequest>())?;
    budget.string(&request.request_id)?;
    budget.string(&request.title)?;
    optional(budget, &request.call_id)?;
    optional(budget, &request.detail)?;
    match &request.body {
        RequestBody::Permission { options } => {
            slots::<arco_proto::PermissionOption>(budget, options.capacity())?;
            for option in options {
                budget.string(&option.id)?;
                budget.string(&option.label)?;
            }
        }
        RequestBody::Questions { questions } => {
            slots::<arco_proto::Question>(budget, questions.capacity())?;
            for question in questions {
                budget.string(&question.id)?;
                budget.string(&question.text)?;
                optional(budget, &question.header)?;
                slots::<arco_proto::QuestionChoice>(budget, question.choices.capacity())?;
                for choice in &question.choices {
                    budget.string(&choice.label)?;
                    optional(budget, &choice.description)?;
                }
            }
        }
    }
    if let Some(resolution) = &request.resolution {
        match resolution {
            RequestResolution::Selected { option_id } => budget.string(option_id)?,
            RequestResolution::Answered { answers } => {
                slots::<(String, Vec<String>)>(budget, answers.len())?;
                for (key, values) in answers {
                    budget.string(key)?;
                    slots::<String>(budget, values.capacity())?;
                    for value in values {
                        budget.string(value)?;
                    }
                }
            }
            RequestResolution::Cancelled => {}
        }
    }
    Some(())
}
pub(crate) fn item(budget: &mut Budget, item: &Item) -> Option<()> {
    budget.add(size_of::<Item>())?;
    budget.string(&item.id)?;
    optional(budget, &item.turn_id)?;
    match &item.kind {
        ItemKind::UserMessage { content, from } => {
            // The action index keeps this source separately from the rendered attribution.
            if let Some(source) = from {
                match source {
                    MessageSource::Parent { thread_id } => budget.string(thread_id)?,
                    MessageSource::Arco { children } => {
                        slots::<arco_proto::ChildTurn>(budget, children.capacity())?;
                        for child in children {
                            budget.string(&child.thread_id)?;
                        }
                    }
                }
            }
            slots::<ContentBlock>(budget, content.capacity())?;
            for block in content {
                match block {
                    ContentBlock::Text { text } => budget.string(text)?,
                    ContentBlock::Image {
                        mime_type,
                        data,
                        uri,
                    } => {
                        budget.string(mime_type)?;
                        optional(budget, data)?;
                        optional(budget, uri)?;
                    }
                    ContentBlock::File { path, name } => {
                        budget.string(path)?;
                        optional(budget, name)?;
                    }
                }
            }
        }
        ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => {
            budget.string(text)?
        }
        ItemKind::ToolCall(call) => tool_call(budget, call)?,
        ItemKind::Notice { text, detail, .. } => {
            budget.string(text)?;
            if let Some(detail) = detail {
                value(budget, detail)?;
            }
        }
        ItemKind::Request(body) => request(budget, body)?,
        ItemKind::Plan { entries } => {
            slots::<arco_proto::PlanEntry>(budget, entries.capacity())?;
            for entry in entries {
                budget.string(&entry.content)?;
            }
        }
        ItemKind::TurnEnd { .. } => {}
    }
    Some(())
}
pub(super) fn estimate(timeline: &mut Timeline, limit: usize) -> Option<usize> {
    let mut budget = Budget::new(limit);
    let mut pending = vec![timeline];
    while let Some(timeline) = pending.pop() {
        budget.add(size_of::<Timeline>())?;
        budget.add(timeline.projection.cache_bytes(budget.remaining())?)?;
        slots::<(String, u64)>(&mut budget, timeline.ids.capacity())?;
        slots::<super::Row>(&mut budget, timeline.rows.len().checked_mul(2)?)?;
        for id in timeline.ids.keys() {
            budget.string(id)?;
        }
        for row in &timeline.rows {
            block(&mut budget, &row.block)?;
        }
        slots::<String>(&mut budget, timeline.new_pictures.capacity())?;
        for path in &timeline.new_pictures {
            budget.string(path)?;
        }
        slots::<(u64, usize)>(&mut budget, timeline.code_open.capacity())?;
        slots::<(String, super::Stream)>(&mut budget, timeline.streaming.capacity())?;
        for (id, stream) in &timeline.streaming {
            budget.string(id)?;
            if stream.syntax.is_some() {
                return None;
            }
            budget.add(stream.container_tail.cache_bytes(budget.remaining())?)?;
            budget.string(&stream.buffer)?;
            budget.string(&stream.tail_raw)?;
            slots::<super::LiveFence>(&mut budget, stream.closed.capacity())?;
            for fence in &stream.closed {
                budget.string(&fence.language)?;
            }
            optional(&mut budget, &stream.table)?;
        }
        if let Some((_, selection)) = &timeline.selection_snapshot {
            budget.string(selection)?;
        }
        slots::<(String, crate::reasoning::Thought)>(&mut budget, timeline.thoughts.capacity())?;
        for (id, thought) in &mut timeline.thoughts {
            budget.string(id)?;
            budget.add(thought.cache_text_bytes(budget.remaining())?)?;
            if let Some(content) = &mut thought.content {
                pending.push(content);
            }
        }
        slots::<(String, crate::tool_log::Tool)>(&mut budget, timeline.tools.capacity())?;
        for (id, tool) in &mut timeline.tools {
            budget.string(id)?;
            budget.add(tool.compact_for_cache(budget.remaining())?)?;
        }
        for rows in [&timeline.tool_rows, &timeline.thought_rows] {
            slots::<(u64, String)>(&mut budget, rows.len())?;
            for (_, id) in rows {
                budget.string(id)?;
            }
        }
        slots::<(String, InteractionRequest)>(&mut budget, timeline.requests.capacity())?;
        for (id, body) in &timeline.requests {
            budget.string(id)?;
            request(&mut budget, body)?;
        }
        budget.add(timeline.actions.cache_bytes(budget.remaining())?)?;
        budget.add(timeline.rail.cache_bytes())?;
    }
    Some(budget.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(ordinal: u64, kind: ItemKind) -> Item {
        Item {
            id: ordinal.to_string(),
            ordinal,
            ts: None,
            turn_id: Some("cache-turn".into()),
            kind,
        }
    }
    #[test]
    fn cache_estimate_counts_action_copies_retained_capacity_and_hidden_reasoning_without_parsing()
    {
        let mut timeline = Timeline::default();
        timeline.set(message(
            1,
            ItemKind::user(vec![ContentBlock::Text {
                text: "user body".repeat(1000),
            }]),
        ));
        timeline.set(message(
            2,
            ItemKind::AgentMessage {
                text: "answer body".repeat(1000),
                streaming: false,
            },
        ));
        let bytes = timeline.cache_bytes(8 * 1024 * 1024).unwrap();
        // The original plain answer is shared with its rendered paragraph.
        assert!(bytes >= 2 * 9000 + 11000);
        assert_eq!(timeline.cache_bytes(bytes), Some(bytes));
        assert_eq!(timeline.cache_bytes(bytes - 1), None);
        timeline.set(message(
            3,
            ItemKind::Reasoning {
                text: "x".repeat(9 * 1024 * 1024),
                streaming: false,
            },
        ));
        assert!(
            matches!(timeline.rows.back().unwrap().block.content(), Block::Thought(text) if text.is_empty())
        );
        assert!(timeline.thoughts["3"].content.is_none());
        assert_eq!(timeline.cache_bytes(8 * 1024 * 1024), None);
        assert!(timeline.thoughts["3"].content.is_none());
        check_reserved_capacity()
    }

    fn check_reserved_capacity() {
        let mut reserved = String::with_capacity(1024 * 1024);
        reserved.push('x');
        let mut timeline = Timeline::default();
        timeline.rows.push_back(super::super::Row {
            ordinal: 1,
            part: 0,
            block: Block::User(reserved),
        });
        assert_eq!(timeline.cache_bytes(64 * 1024), None);
        let mut timeline = Timeline::default();
        timeline.set(message(
            1,
            ItemKind::AgentMessage {
                text: "first".into(),
                streaming: false,
            },
        ));
        let mut next = message(
            2,
            ItemKind::AgentMessage {
                text: "small answer".into(),
                streaming: false,
            },
        );
        next.turn_id = Some("t".repeat(9 * 1024 * 1024));
        timeline.set(next);
        assert_eq!(timeline.cache_bytes(8 * 1024 * 1024), None);
    }
    #[test]
    fn cache_estimate_includes_stream_buffers_and_completed_selection_and_rejects_large_values_by_capacity()
     {
        let mut timeline = Timeline::default();
        timeline.streaming.insert(
            "stream".into(),
            super::super::Stream {
                buffer: "b".repeat(256 * 1024),
                tail_raw: "t".repeat(4096),
                ..Default::default()
            },
        );
        let point = cpui::SelectionPoint {
            order: [0, 0, 0],
            byte: 0,
        };
        timeline.selection_snapshot = Some((
            cpui::SelectionRange {
                start: point,
                end: point,
            },
            "s".repeat(128 * 1024),
        ));
        assert!(timeline.cache_bytes(1024 * 1024).unwrap() >= 384 * 1024 + 4096);
        assert_eq!(timeline.cache_bytes(128 * 1024), None);
        let mut text = String::with_capacity(1024 * 1024);
        text.push('x');
        let source = serde_json::Value::String(text);
        assert_eq!(value(&mut Budget::new(4096), &source), None);
        assert_eq!(source.as_str(), Some("x"));
    }
    #[test]
    fn cache_counts_retained_source_and_pending_picture_capacity() {
        let mut timeline = Timeline::default();
        let mut thread_id = String::with_capacity(128 * 1024);
        thread_id.push('p');
        timeline.set(message(
            1,
            ItemKind::UserMessage {
                content: vec![],
                from: Some(MessageSource::Parent { thread_id }),
            },
        ));
        assert_eq!(timeline.cache_bytes(64 * 1024), None);
        let mut timeline = Timeline::default();
        timeline
            .new_pictures
            .push(String::with_capacity(128 * 1024));
        assert_eq!(timeline.cache_bytes(64 * 1024), None);
    }

    #[test]
    fn table_estimate_charges_shared_cells_once() {
        let source = format!(
            "| A | B |\n| --- | --- |\n{}",
            "| first | second |\n".repeat(256)
        );
        let mut timeline = Timeline::default();
        timeline.set(message(
            1,
            ItemKind::AgentMessage {
                text: source,
                streaming: false,
            },
        ));
        let bytes = timeline.cache_bytes(8 * 1024 * 1024).unwrap();
        let rendered: usize = timeline
            .rows
            .iter()
            .map(|row| match row.block.content() {
                Block::Table(cells, _) => {
                    cells.iter().flatten().map(|run| run.text.capacity()).sum()
                }
                _ => 0,
            })
            .sum();
        assert!(bytes >= rendered);
        let mut budget = Budget::new(8 * 1024 * 1024);
        let cell = Run {
            text: "x".repeat(100_000),
            ..Default::default()
        };
        block(&mut budget, &Block::Table(vec![vec![cell]].into(), false)).unwrap();
        assert!((100_000..101_000).contains(&budget.finish()));
        assert!(bytes < 1024 * 1024);
        assert_eq!(timeline.cache_bytes(bytes - 1), None);
    }
}
