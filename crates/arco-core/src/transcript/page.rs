//! Keep large terminal output behind the explicit expansion request.
use arco_proto::{Item, ItemKind, ToolCall, ToolContent, ToolStatus};
pub(crate) const INLINE_OUTPUT_BYTES: usize = 8 * 1024;

/// Keep the source intact for later expansion. In particular, never clone a large
/// terminal string into a page only to discard it at the transport boundary.
pub(crate) fn page_item(item: &Item) -> Item {
    let ItemKind::ToolCall(tool) = &item.kind else {
        return item.clone();
    };
    if !matches!(
        tool.status,
        ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
    ) || !tool
        .content
        .iter()
        .any(|b| matches!(b,ToolContent::Terminal{output,..} if output.len()>INLINE_OUTPUT_BYTES))
    {
        return item.clone();
    }
    let content = tool
        .content
        .iter()
        .map(|block| match block {
            ToolContent::Terminal {
                command,
                cwd,
                output,
                exit_code,
                ..
            } if output.len() > INLINE_OUTPUT_BYTES => ToolContent::Terminal {
                command: command.clone(),
                cwd: cwd.clone(),
                output: String::new(),
                output_deferred: Some(true),
                exit_code: *exit_code,
            },
            other => other.clone(),
        })
        .collect();
    Item {
        id: item.id.clone(),
        ordinal: item.ordinal,
        turn_id: item.turn_id.clone(),
        ts: item.ts,
        kind: ItemKind::ToolCall(ToolCall {
            call_id: tool.call_id.clone(),
            kind: tool.kind,
            name: tool.name.clone(),
            title: tool.title.clone(),
            status: tool.status,
            input: tool.input.clone(),
            output: tool.output.clone(),
            content,
            locations: tool.locations.clone(),
            child_thread_ids: tool.child_thread_ids.clone(),
        }),
    }
}
