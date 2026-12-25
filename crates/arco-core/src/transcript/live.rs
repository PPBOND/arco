//! What a live event carries to a client that reads images on request.
use super::page::{INLINE_IMAGE_BYTES, leave_out_images};
use arco_proto::{ContentBlock, Item, ItemKind, ThreadEvent, ToolContent, rpc::ServerEvent};
use serde_json::Value;
use std::sync::Arc;

/// The event without the larger images of its item. A generated picture would otherwise go to every
/// such client whole, and twice when the tool's raw output repeats it.
pub(crate) fn without_images(event: Arc<ServerEvent>) -> Arc<ServerEvent> {
    let ServerEvent::Thread {
        event: ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item },
        ..
    } = &*event
    else {
        return event;
    };
    if !may_embed(item) {
        return event;
    }
    let mut light = ServerEvent::clone(&event);
    if let ServerEvent::Thread {
        event: ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item },
        ..
    } = &mut light
    {
        leave_out_images(std::slice::from_mut(item));
    }
    Arc::new(light)
}

/// Whether the item holds anything long enough to be such an image, so that others are not copied.
fn may_embed(item: &Item) -> bool {
    let long = |text: &str| text.len() > INLINE_IMAGE_BYTES;
    match &item.kind {
        ItemKind::UserMessage { content, .. } => content.iter().any(|block| {
            matches!(block, ContentBlock::Image { data, uri, .. }
                if [data, uri].into_iter().flatten().any(|text| long(text)))
        }),
        ItemKind::ToolCall(call) => {
            call.content
                .iter()
                .any(|block| matches!(block, ToolContent::Image { data, .. } if long(data)))
                || call.output.as_ref().is_some_and(long_text)
        }
        _ => false,
    }
}

fn long_text(value: &Value) -> bool {
    match value {
        Value::String(text) => text.len() > INLINE_IMAGE_BYTES,
        Value::Array(values) => values.iter().any(long_text),
        Value::Object(fields) => fields.values().any(long_text),
        _ => false,
    }
}
