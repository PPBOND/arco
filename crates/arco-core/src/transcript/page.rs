//! Keep large terminal output and embedded images behind an explicit request.
use arco_proto::{ContentBlock, Item, ItemKind, ToolCall, ToolContent, ToolKind, ToolStatus};
use serde_json::Value;
pub(crate) const INLINE_OUTPUT_BYTES: usize = 8 * 1024;
/// A smaller embedded image stays in the page. It costs less than another request.
const INLINE_IMAGE_BYTES: usize = 8 * 1024;
const IMAGE_DEPTH: usize = 12;

/// Check the same payloads as `leave_out_images` before copying a shared event.
pub(super) fn has_large_image(item: &Item) -> bool {
    let (blocks, output) = match &item.kind {
        ItemKind::UserMessage { content, .. } => (content.len(), None),
        ItemKind::ToolCall(call) => (call.content.len(), call.output.as_ref()),
        _ => return false,
    };
    (0..blocks).any(|index| {
        embedded_image(item, index).is_some_and(|(_, data)| data.len() > INLINE_IMAGE_BYTES)
    }) || output.is_some_and(|value| has_output_image(value, 0))
}

/// Empties the larger images that messages and tool calls embed. One screenshot weighs more than a
/// long conversation, and a client reads those it shows in the size it shows them. A tool's raw
/// output often holds a second copy, which goes too.
pub(crate) fn leave_out_images(items: &mut [Item]) {
    for item in items {
        match &mut item.kind {
            ItemKind::UserMessage { content, .. } => {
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
        ItemKind::UserMessage { content, .. } => match content.get(index)? {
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

fn image_object(fields: &serde_json::Map<String, Value>) -> bool {
    ["mimeType", "mime_type", "media_type"].iter().any(|name| {
        fields
            .get(*name)
            .and_then(Value::as_str)
            .is_some_and(is_image)
    })
}

/// Agents name an image's type beside its payload or in a `data:` URI.
fn image_field(name: &str, text: &str, image: impl FnOnce() -> bool) -> bool {
    text.len() > INLINE_IMAGE_BYTES
        && (text.strip_prefix("data:").is_some_and(is_image)
            || matches!(name, "data" | "base64") && image())
}

fn has_output_image(value: &Value, depth: usize) -> bool {
    if depth > IMAGE_DEPTH {
        return false;
    }
    match value {
        Value::Array(values) => values
            .iter()
            .any(|value| has_output_image(value, depth + 1)),
        Value::Object(fields) => fields.iter().any(|(name, value)| match value {
            Value::String(text) => image_field(name, text, || image_object(fields)),
            value => has_output_image(value, depth + 1),
        }),
        _ => false,
    }
}

fn empty_images(value: &mut Value, depth: usize) {
    if depth > IMAGE_DEPTH {
        return;
    }
    match value {
        Value::Array(values) => {
            for value in values {
                empty_images(value, depth + 1);
            }
        }
        Value::Object(fields) => {
            let image = image_object(fields);
            for (name, value) in fields {
                match value {
                    Value::String(text) => {
                        if image_field(name, text, || image) {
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolOutput {
    Full,
    Deferred,
    Summary,
}

impl From<bool> for ToolOutput {
    fn from(defer: bool) -> Self {
        if defer { Self::Deferred } else { Self::Full }
    }
}

pub(crate) fn summarize_tools(items: &mut [Item]) {
    for item in items {
        if let ItemKind::ToolCall(tool) = &mut item.kind {
            tool.input = None;
            tool.output = None;
            tool.content = Vec::new();
            tool.locations = Vec::new();
        }
    }
}

/// Project borrowed events and live items before cloning any payload.
pub(crate) fn tool_summary(item: &Item) -> Option<Item> {
    let ItemKind::ToolCall(tool) = &item.kind else {
        return None;
    };
    Some(Item {
        id: item.id.clone(),
        ordinal: item.ordinal,
        turn_id: item.turn_id.clone(),
        ts: item.ts,
        kind: ItemKind::ToolCall(tool_header(tool)),
    })
}

fn tool_header(tool: &ToolCall) -> ToolCall {
    ToolCall {
        call_id: tool.call_id.clone(),
        kind: tool.kind,
        name: tool.name.clone(),
        title: tool.title.clone(),
        status: tool.status,
        input: None,
        output: None,
        content: Vec::new(),
        locations: Vec::new(),
        child_thread_ids: tool.child_thread_ids.clone(),
    }
}

fn finished(tool: &ToolCall) -> bool {
    matches!(
        tool.status,
        ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled
    )
}

/// Whether an MCP tool returned as much text as a page leaves out of a command. Its raw output
/// holds the same text once more.
fn long_result(tool: &ToolCall) -> bool {
    if tool.kind != ToolKind::Mcp {
        return false;
    }
    let mut bytes = 0;
    for block in &tool.content {
        let ToolContent::Text { text } = block else {
            return false;
        };
        bytes += text.len();
    }
    bytes > INLINE_OUTPUT_BYTES
}

/// Takes the result out of a call. A client that finds this in a command asks for the whole item
/// when the user opens the step, and does the same for any other tool.
pub(crate) fn leave_out_result(tool: &mut ToolCall) {
    let (command, cwd, exit_code) = match tool.content.first_mut() {
        Some(ToolContent::Terminal {
            command,
            cwd,
            exit_code,
            ..
        }) => (command.take(), cwd.take(), *exit_code),
        _ => (None, None, None),
    };
    tool.output = None;
    tool.content = vec![ToolContent::Terminal {
        command,
        cwd,
        output: String::new(),
        output_deferred: Some(true),
        exit_code,
    }];
}

/// Leaves out what `page_item` does, of a call that nobody else holds.
#[cfg(feature = "codex")]
pub(crate) fn defer_output(tool: &mut ToolCall) {
    if !finished(tool) {
        return;
    }
    if long_result(tool) {
        return leave_out_result(tool);
    }
    for block in &mut tool.content {
        if let ToolContent::Terminal {
            output,
            output_deferred,
            ..
        } = block
            && output.len() > INLINE_OUTPUT_BYTES
        {
            *output = String::new();
            *output_deferred = Some(true);
        }
    }
}

/// Keep the source intact for later expansion. In particular, never clone a large
/// terminal string into a page only to discard it at the transport boundary.
pub(crate) fn page_item(item: &Item) -> Item {
    let ItemKind::ToolCall(tool) = &item.kind else {
        return item.clone();
    };
    if !finished(tool) {
        return item.clone();
    }
    let mut brief = ToolCall {
        input: tool.input.clone(),
        locations: tool.locations.clone(),
        ..tool_header(tool)
    };
    if long_result(tool) {
        leave_out_result(&mut brief);
    } else {
        brief.output = tool.output.clone();
        brief.content = tool.content.iter().map(page_block).collect();
    }
    Item {
        id: item.id.clone(),
        ordinal: item.ordinal,
        turn_id: item.turn_id.clone(),
        ts: item.ts,
        kind: ItemKind::ToolCall(brief),
    }
}

fn page_block(block: &ToolContent) -> ToolContent {
    match block {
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
    fn owned_summary_reuses_metadata() {
        let mut page = [item(json!({
            "type":"tool_call", "turnId":"t", "callId":"c", "kind":"execute",
            "name":"run", "title":"task", "status":"completed", "childThreadIds":["child"],
            "input":{"command":"run"}, "output":"raw", "locations":[{"path":"a","line":1}],
            "content":[{"type":"text","text":"result"}]
        }))];
        let expected = tool_summary(&page[0]).unwrap();
        let id = page[0].id.as_ptr();
        for _ in 0..2 {
            summarize_tools(&mut page);
            assert_eq!(page[0], expected);
            assert_eq!(page[0].id.as_ptr(), id);
        }
    }

    #[test]
    fn image_detection_matches_page_limits_for_uris_and_nested_output() {
        let payload = "A".repeat(INLINE_IMAGE_BYTES);
        let uri = format!("data:image/png;base64,{payload}");
        let message = |uri: &str| {
            item(json!({"type":"user_message","content":[
                {"type":"image","mimeType":"image/png","data":null,"uri":uri}
            ]}))
        };
        assert!(!has_large_image(&message(&format!(
            "https://example.org/{payload}"
        ))));
        assert!(!has_large_image(&message(&uri)));
        assert!(has_large_image(&message(&format!("{uri}AAAA"))));

        let mut output = json!({"image_url":uri});
        for _ in 0..IMAGE_DEPTH {
            output = Value::Array(vec![output]);
        }
        assert!(has_output_image(&output, 0));
        assert!(!has_output_image(&output, 1));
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
        assert!(items.iter().all(has_large_image));
        leave_out_images(&mut items);
        assert!(!items.iter().any(has_large_image));

        let ItemKind::UserMessage { content, .. } = &items[0].kind else {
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
