use super::*;

pub(crate) fn prepare_answer(text: &str) -> Vec<PreparedBlock> {
    markdown_impl(text, false, None).0
}

pub(crate) fn prepare(kind: ItemKind) -> Vec<PreparedBlock> {
    match kind {
        ItemKind::AgentMessage { text, .. } => prepare_answer(&text),
        ItemKind::UserMessage { content } => prepare_user(content),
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

fn prepare_user(mut content: Vec<ContentBlock>) -> Vec<PreparedBlock> {
    let mut context = None;
    if let Some(ContentBlock::Text { text }) = content.first_mut()
        && let Some((quotes, body)) = arco_proto::conversation::split_handoff(text)
    {
        context = Some(Block::Note(format!("Handoff · quoted history\n{quotes}")));
        *text = body.to_owned();
        if text.is_empty() {
            content.remove(0);
        }
    }
    content.sort_by_key(|part| match part {
        ContentBlock::Image { .. } => 0,
        ContentBlock::File { .. } => 1,
        ContentBlock::Text { .. } => 2,
    });
    context
        .into_iter()
        .chain(content.into_iter().map(prepare_attachment))
        .collect()
}
fn prepare_attachment(part: ContentBlock) -> PreparedBlock {
    match part {
        ContentBlock::Text { text } => match crate::user_message::answers(&text) {
            Some(rows) => Block::Answered(rows),
            None => Block::User(text),
        },
        ContentBlock::Image {
            mime_type,
            data,
            uri,
        } => {
            let encoded = data.or_else(|| {
                uri.as_deref().and_then(|value| {
                    let (header, bytes) = value.split_once(',')?;
                    (header
                        .strip_prefix("data:")
                        .and_then(|h| h.strip_suffix(";base64"))
                        == Some(mime_type.as_str()))
                    .then(|| bytes.to_owned())
                })
            });
            match (encoded, uri) {
                (Some(data), _) => Block::Image((mime_type, data)),
                // A picture saved on disk previews as an answer's local image does:
                // read from the conversation's folder, else named by a link.
                (None, Some(uri)) if crate::inline_images::candidate(&uri) => Block::InlineImage {
                    path: uri,
                    alt: String::new(),
                },
                (None, _) => Block::Note("Image attachment unavailable".into()),
            }
        }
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
