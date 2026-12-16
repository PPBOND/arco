use super::*;

pub(super) fn fallback_title(record: &mut SessionRecord, id: &str) {
    if record.title == id
        && let Some(preview) = &record.preview
    {
        record.title = preview
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        if record.title.is_empty() {
            record.title = id.into();
        }
    }
}

pub(super) fn apply_row(
    row: &Value,
    data: &Value,
    record: &mut SessionRecord,
    timeline: &mut Timeline,
    items: bool,
    ts: Option<i64>,
    sequence: usize,
) {
    match row["type"].as_str() {
        Some("session/title") => {
            if let Some(title) = data["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                record.title = title.into();
            }
        }
        Some("user/message") if data["source"]["kind"] == "user" => {
            if record.preview.is_none() {
                record.preview = text_parts(&data["content"], "text")
                    .next()
                    .map(|text| text.trim().chars().take(300).collect());
            }
            if !items {
                return;
            }
            let content = user_content(data);
            if !content.is_empty() {
                timeline.message(
                    data,
                    "user",
                    ts,
                    sequence,
                    ItemKind::UserMessage { content },
                );
            }
        }
        Some(kind) if items => timeline.event(kind, data, ts, sequence),
        _ => {}
    }
}

fn user_content(data: &Value) -> Vec<ContentBlock> {
    data["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str()? {
            "text" => Some(ContentBlock::Text {
                text: part["text"].as_str()?.into(),
            }),
            "image" => {
                let mime = part["attachment"]["mediaType"].as_str()?;
                if !matches!(
                    mime,
                    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                ) {
                    return None;
                }
                Some(ContentBlock::Image {
                    mime_type: mime.into(),
                    data: None,
                    uri: None,
                })
            }
            _ => None,
        })
        .collect()
}
