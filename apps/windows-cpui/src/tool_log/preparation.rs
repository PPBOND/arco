use super::*;

pub(super) fn prepare_content(content: &mut ToolContent) -> View {
    let bytes = match content {
        ToolContent::Text { text } => text.len(),
        ToolContent::Terminal { output, .. } => output.len(),
        ToolContent::Diff {
            old_text,
            new_text,
            unified,
            ..
        } => [old_text, new_text, unified]
            .iter()
            .filter_map(|s| s.as_deref())
            .map(str::len)
            .sum(),
        ToolContent::Image { mime_type, data } => {
            return View::Image(Rc::new(RefCell::new(Picture::Encoded {
                mime: mime_type.clone(),
                data: std::mem::take(data),
            })));
        }
    };
    if bytes >= 8192 {
        View::Pending(Preparation::new(content.clone()))
    } else {
        PreparedView::build(content).finish(content)
    }
}

pub(super) fn formatted(value: &Option<serde_json::Value>) -> Option<Text> {
    value
        .as_ref()
        .and_then(|v| serde_json::to_string_pretty(v).ok())
        .map(Text::new)
}

pub(super) fn format_raw(values: &RawPair<serde_json::Value>) -> RawPair<Text> {
    (formatted(&values.0), formatted(&values.1))
}

pub(super) fn small_raw(call: &ToolCall) -> bool {
    use serde_json::Value;
    fn fits(v: &Value, depth: usize, left: &mut usize) -> bool {
        if depth > 8 || *left < 32 {
            return false;
        }
        *left -= 32;
        match v {
            Value::String(text) => {
                *left = left.saturating_sub(text.len());
                *left > 0
            }
            Value::Array(values) => values.iter().all(|v| fits(v, depth + 1, left)),
            Value::Object(values) => values.iter().all(|(name, v)| {
                *left = left.saturating_sub(name.len());
                fits(v, depth + 1, left)
            }),
            _ => true,
        }
    }
    let mut left = 4096;
    call.input
        .iter()
        .chain(&call.output)
        .all(|v| fits(v, 0, &mut left))
}

impl Views {
    pub(super) fn part(&mut self, i: usize, content: &mut ToolContent) -> &mut View {
        self.content
            .entry(i)
            .or_insert_with(|| prepare_content(content))
    }
}
