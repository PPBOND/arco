//! Heap estimates for retained items and serialized metadata.
use arco_proto::{ContentBlock, Item, ItemKind, ToolContent, ToolLocation};

/// A budget estimate, not an allocator census. Keep the serialized-size
/// fallback for infrequent structured metadata, never for large terminal blocks.
pub(crate) fn item_heap(item: &Item) -> usize {
    let fields = item.id.capacity() + optional(&item.turn_id);
    fields
        + match &item.kind {
            ItemKind::AgentMessage { text, .. } | ItemKind::Reasoning { text, .. } => {
                text.capacity()
            }
            ItemKind::UserMessage { content, .. } => {
                content.capacity() * size_of::<ContentBlock>()
                    + content
                        .iter()
                        .map(|part| match part {
                            ContentBlock::Text { text } => text.capacity(),
                            ContentBlock::Image {
                                mime_type,
                                data,
                                uri,
                            } => mime_type.capacity() + optional(data) + optional(uri),
                            ContentBlock::File { path, name } => path.capacity() + optional(name),
                        })
                        .sum::<usize>()
            }
            ItemKind::ToolCall(call) => tool_heap(call),
            other => json_len(other),
        }
}

fn optional(text: &Option<String>) -> usize {
    text.as_ref().map_or(0, String::capacity)
}
fn tool_heap(call: &arco_proto::ToolCall) -> usize {
    let metadata = |v: &Option<serde_json::Value>| {
        v.as_ref().map_or(0, |v| match v {
            serde_json::Value::String(s) => s.capacity(),
            _ => json_len(v),
        })
    };
    call.call_id.capacity()
        + optional(&call.name)
        + call.title.capacity()
        + metadata(&call.input)
        + metadata(&call.output)
        + call.child_thread_ids.capacity() * size_of::<String>()
        + call
            .child_thread_ids
            .iter()
            .map(String::capacity)
            .sum::<usize>()
        + call.locations.capacity() * size_of::<ToolLocation>()
        + call
            .locations
            .iter()
            .map(|l| l.path.capacity())
            .sum::<usize>()
        + call.content.capacity() * size_of::<ToolContent>()
        + call.content.iter().map(tool_content_heap).sum::<usize>()
}
fn tool_content_heap(block: &ToolContent) -> usize {
    match block {
        ToolContent::Text { text } => text.capacity(),
        ToolContent::Terminal {
            command,
            cwd,
            output,
            ..
        } => optional(command) + optional(cwd) + output.capacity(),
        ToolContent::Diff {
            path,
            old_text,
            new_text,
            unified,
        } => path.capacity() + optional(old_text) + optional(new_text) + optional(unified),
        ToolContent::Image { mime_type, data } => mime_type.capacity() + data.capacity(),
    }
}

pub(crate) fn json_len(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}
