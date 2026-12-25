use super::*;
use crate::message_source::Source;
use arco_proto::MessageSource;
use std::borrow::Cow;

pub(crate) fn prepare_answer(text: &str) -> Vec<PreparedBlock> {
    markdown_impl(text, false, None).0
}

pub(crate) fn prepare(kind: ItemKind) -> Vec<PreparedBlock> {
    match kind {
        ItemKind::AgentMessage { text, .. } => prepare_answer(&text),
        ItemKind::UserMessage { content, from } => {
            let source = from.map(|from| Source::of(&from, &content));
            prepare_message(source, content.into_iter().map(Cow::Owned))
        }
        ItemKind::ToolCall(call) => vec![Block::Tool(call.title)],
        ItemKind::Reasoning { text, .. } => vec![Block::Thought(text)],
        ItemKind::Notice { level, text, .. } => vec![Block::Notice(level, text)],
        ItemKind::Request(req) => {
            if req.resolution.is_some() {
                vec![Block::Note(req.title)]
            } else {
                Vec::new()
            }
        }
        ItemKind::Plan { entries } => entries
            .into_iter()
            .map(|entry| {
                let mark = match entry.status {
                    arco_proto::PlanStatus::Pending => '○',
                    arco_proto::PlanStatus::InProgress => '●',
                    arco_proto::PlanStatus::Completed => '✓',
                };
                Block::Note(format!("{mark} {}", entry.content))
            })
            .collect(),
        ItemKind::TurnEnd { .. } => vec![Block::TurnEnd],
    }
}

pub(crate) fn prepare_history_user(
    content: &[ContentBlock],
    from: Option<&MessageSource>,
) -> Vec<PreparedBlock> {
    let source = from.map(|from| Source::of(from, content));
    prepare_message(source, content.iter().map(Cow::Borrowed))
}

/// News shows what it is about and not the words for the agent. A parent is named above its own.
fn prepare_message<'a>(
    source: Option<Source>,
    content: impl Iterator<Item = Cow<'a, ContentBlock>>,
) -> Vec<PreparedBlock> {
    match source {
        None => prepare_user(content),
        Some(news @ Source::News(_)) => vec![Block::From(news)],
        Some(parent) => std::iter::once(Block::From(parent))
            .chain(prepare_user(content))
            .collect(),
    }
}

// Record the original attachment index before sorting for display. History
// preparation runs on a worker and must never duplicate the Base64 string.
fn prepare_user<'a>(content: impl Iterator<Item = Cow<'a, ContentBlock>>) -> Vec<PreparedBlock> {
    let mut parts: Vec<_> = content.enumerate().collect();
    let mut context = None;
    if let Some((_, part)) = parts.first_mut()
        && let ContentBlock::Text { text } = part.as_ref()
        && let Some((quotes, body)) = arco_proto::conversation::split_handoff(text)
    {
        context = Some(Block::Note(format!("Handoff · quoted history\n{quotes}")));
        if body.is_empty() {
            parts.remove(0);
        } else {
            *part = Cow::Owned(ContentBlock::Text {
                text: body.to_owned(),
            });
        }
    }
    parts.sort_by_key(|(_, part)| match part.as_ref() {
        ContentBlock::Image { .. } => 0,
        ContentBlock::File { .. } => 1,
        ContentBlock::Text { .. } => 2,
    });
    context
        .into_iter()
        .chain(parts.into_iter().map(prepare_attachment))
        .collect()
}

pub(super) fn payload(part: &ContentBlock) -> Option<(&str, &str)> {
    let ContentBlock::Image {
        mime_type,
        data,
        uri,
    } = part
    else {
        return None;
    };
    let bytes = data.as_deref().or_else(|| {
        let (header, bytes) = uri.as_deref()?.split_once(',')?;
        (header.strip_prefix("data:")?.strip_suffix(";base64")? == mime_type.as_str())
            .then_some(bytes)
    })?;
    Some((mime_type, bytes))
}

fn prepare_attachment((index, part): (usize, Cow<'_, ContentBlock>)) -> PreparedBlock {
    if let ContentBlock::Image { uri, .. } = part.as_ref() {
        if payload(&part).is_some() {
            return Block::Image(match part {
                Cow::Borrowed(_) => PreparedImage::Attachment(index),
                Cow::Owned(ContentBlock::Image {
                    mime_type,
                    data: Some(data),
                    ..
                }) => PreparedImage::Owned(mime_type, data),
                Cow::Owned(part) => {
                    let (mime, bytes) = payload(&part).unwrap();
                    PreparedImage::Owned(mime.to_owned(), bytes.to_owned())
                }
            });
        }
        return match uri {
            Some(uri) if crate::inline_images::candidate(uri) => Block::InlineImage {
                path: uri.clone(),
                alt: String::new(),
            },
            _ => Block::Note("Image attachment unavailable".into()),
        };
    }
    match part.into_owned() {
        ContentBlock::Image { .. } => unreachable!(),
        ContentBlock::Text { text } => match crate::user_message::answers(&text) {
            Some(rows) => Block::Answered(rows),
            None => Block::User(text),
        },
        ContentBlock::File { name, path } => Block::Note(
            name.filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| {
                    let path = path.trim_end_matches(['/', '\\']);
                    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
                }),
        ),
    }
}

/// A settled request as the timeline keeps it: its title and what the user chose, answered or
/// that it was cancelled.
pub(crate) fn resolved_request(request: &arco_proto::InteractionRequest) -> String {
    use crate::assets::t;
    use arco_proto::{RequestBody, RequestResolution};
    let outcome = match &request.resolution {
        None => return request.title.clone(),
        Some(RequestResolution::Cancelled) => t("request.cancelled").to_owned(),
        Some(RequestResolution::Answered { answers }) => {
            let answers = answers
                .values()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            if answers.is_empty() {
                t("request.answered").to_owned()
            } else {
                format!("{}: {answers}", t("request.answered"))
            }
        }
        Some(RequestResolution::Selected { option_id }) => {
            let label = match &request.body {
                RequestBody::Permission { options } => options
                    .iter()
                    .find(|option| &option.id == option_id)
                    .map(|option| crate::chat::permission::label(&option.label)),
                RequestBody::Questions { .. } => None,
            };
            t("request.chosen").replace("{label}", label.unwrap_or(option_id.as_str()))
        }
    };
    let title = crate::chat::permission::title(&request.title);
    format!("{title} · {outcome}")
}
