//! Keep large terminal output and embedded images behind an explicit request.
use arco_proto::{ContentBlock, Item, ItemKind, ToolCall, ToolContent, ToolStatus};
use serde_json::Value;
pub(crate) const INLINE_OUTPUT_BYTES: usize = 8 * 1024;
/// A smaller embedded image stays in the page. It costs less than another request.
pub(super) const INLINE_IMAGE_BYTES: usize = 8 * 1024;

/// Empties the larger images that messages and tool calls embed. One screenshot weighs more than a
/// long conversation, and a client reads those it shows in the size it shows them. A tool's raw
/// output often holds a second copy, which goes too.
pub(crate) fn leave_out_images(items: &mut [Item]) {
    for item in items {
        match &mut item.kind {
            ItemKind::UserMessage { content } => {
                for block in content {
                    if let ContentBlock::Image { data, uri, .. } = block
                        && embedded(data.as_deref(), uri.as_deref())
                            .is_some_and(|data| data.len() > INLINE_IMAGE_BYTES)
                    {
                        *data = Some(String::new());
                        *uri = None;
                    }
                }
            }
            ItemKind::ToolCall(call) => {
                for block in &mut call.content {
                    if let ToolContent::Image { data, .. } = block
                        && data.len() > INLINE_IMAGE_BYTES
                    {
                        *data = String::new();
                    }
                }
                if let Some(output) = &mut call.output {
                    empty_images(output, 0);
                }
            }
            _ => {}
        }
    }
}

/// The base64 payload of a message's image, which can also be a `data:` URI.
fn embedded<'a>(data: Option<&'a str>, uri: Option<&'a str>) -> Option<&'a str> {
    data.or_else(|| Some(uri?.strip_prefix("data:")?.split_once(";base64,")?.1))
        .filter(|data| !data.is_empty())
}

/// The image at `index` of an item: its MIME type and base64 payload.
pub(crate) fn embedded_image(item: &Item, index: usize) -> Option<(&str, &str)> {
    match &item.kind {
        ItemKind::UserMessage { content } => match content.get(index)? {
            ContentBlock::Image {
                mime_type,
                data,
                uri,
            } => Some((mime_type, embedded(data.as_deref(), uri.as_deref())?)),
            _ => None,
        },
        ItemKind::ToolCall(call) => match call.content.get(index)? {
            ToolContent::Image { mime_type, data } if !data.is_empty() => Some((mime_type, data)),
            _ => None,
        },
        _ => None,
    }
}

/// Agents name an image's type beside its payload (`mimeType`, `media_type`) or in a `data:` URI.
fn empty_images(value: &mut Value, depth: usize) {
    const DEPTH: usize = 12;
    if depth > DEPTH {
        return;
    }
    match value {
        Value::Array(values) => {
            for value in values {
                empty_images(value, depth + 1);
            }
        }
        Value::Object(fields) => {
            let image = ["mimeType", "mime_type", "media_type"].iter().any(|name| {
                fields
                    .get(*name)
                    .and_then(Value::as_str)
                    .is_some_and(is_image)
            });
            for (name, value) in fields {
                match value {
                    Value::String(text) if text.len() > INLINE_IMAGE_BYTES => {
                        if image && matches!(name.as_str(), "data" | "base64")
                            || text.strip_prefix("data:").is_some_and(is_image)
                        {
                            *text = format!("[{} KB image]", text.len() / 4 * 3 / 1024);
                        }
                    }
                    value => empty_images(value, depth + 1),
                }
            }
        }
        _ => {}
    }
}

fn is_image(mime: &str) -> bool {
    mime.starts_with("image/")
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(kind: Value) -> Item {
        let mut item = json!({"id": "i", "ordinal": 4});
        item.as_object_mut()
            .unwrap()
            .extend(kind.as_object().unwrap().clone());
        serde_json::from_value(item).unwrap()
    }

    #[test]
    fn a_page_leaves_out_large_images_wherever_an_agent_puts_them() {
        let large = "A".repeat(INLINE_IMAGE_BYTES + 4);
        let small = "A".repeat(64);
        let uri = format!("data:image/png;base64,{large}");
        let mut items = [
            item(json!({"type": "user_message", "content": [
                {"type": "text", "text": large},
                {"type": "image", "mimeType": "image/png", "data": large, "uri": null},
                {"type": "image", "mimeType": "image/png", "data": small, "uri": null},
                {"type": "image", "mimeType": "image/png", "data": null, "uri": uri},
                {"type": "image", "mimeType": "image/png", "data": null, "uri": "C:/work/a.png"},
            ]})),
            item(
                json!({"type": "tool_call", "callId": "c", "kind": "mcp", "title": "shot",
                "status": "completed", "locations": [], "childThreadIds": [],
                "content": [{"type": "text", "text": large},
                    {"type": "image", "mimeType": "image/png", "data": large}],
                "output": {
                    "content": [{"type": "image", "mimeType": "image/png", "data": large},
                        {"type": "image", "source": {"media_type": "image/png", "data": large}},
                        {"type": "input_image", "image_url": uri},
                        {"type": "text", "data": large}],
                }}),
            ),
        ];
        let whole = items.clone();
        leave_out_images(&mut items);

        let ItemKind::UserMessage { content } = &items[0].kind else {
            panic!("expected a message")
        };
        let data: Vec<_> = content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Image { data, uri, .. } => Some((data.as_deref(), uri.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(
            data,
            [
                (Some(""), None),
                (Some(small.as_str()), None),
                (Some(""), None),
                (None, Some("C:/work/a.png"))
            ]
        );
        assert_eq!(
            content[0],
            ContentBlock::Text {
                text: large.clone()
            }
        );
        let ItemKind::ToolCall(call) = &items[1].kind else {
            panic!("expected a tool call")
        };
        assert!(matches!(&call.content[1], ToolContent::Image { data, .. } if data.is_empty()));
        let raw = &call.output.as_ref().unwrap()["content"];
        assert_eq!(raw[0]["data"], "[6 KB image]");
        assert_eq!(raw[1]["source"]["data"], "[6 KB image]");
        assert_eq!(raw[2]["image_url"], "[6 KB image]");
        assert_eq!(raw[3]["data"], large, "text is no image");

        // Each can be read on its own from the item as it is stored.
        for (at, index) in [(0, 1), (0, 3), (1, 1)] {
            assert_eq!(
                embedded_image(&whole[at], index),
                Some(("image/png", large.as_str()))
            );
        }
        for (at, index) in [(0, 0), (0, 4), (0, 9), (1, 0)] {
            assert_eq!(embedded_image(&whole[at], index), None);
        }
    }
}
