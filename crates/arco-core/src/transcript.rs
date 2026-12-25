//! Pure views of protocol items shared by live sessions, persisted history and indexing.
//! This layer owns no thread, transport, database connection or provider state.

pub(crate) mod budget;
pub(crate) mod handoff;
pub(crate) mod live;
pub(crate) mod page;
pub(crate) mod search;

use arco_proto::{ContentBlock, ItemKind};
use std::borrow::Cow;

/// Preserve empty blocks and their separators. A single text block (even with
/// attachments) can be searched in place while the caller holds the timeline.
pub(crate) fn user_text(content: &[ContentBlock]) -> Cow<'_, str> {
    let mut texts = content.iter().filter_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let Some(first) = texts.next() else {
        return Cow::Borrowed("");
    };
    let Some(second) = texts.next() else {
        return Cow::Borrowed(first);
    };
    let mut joined = String::with_capacity(first.len() + 1 + second.len());
    joined.push_str(first);
    for part in std::iter::once(second).chain(texts) {
        joined.push('\n');
        joined.push_str(part);
    }
    Cow::Owned(joined)
}

pub(crate) fn message_text(kind: &ItemKind) -> Option<Cow<'_, str>> {
    match kind {
        ItemKind::UserMessage { content, .. } => Some(user_text(content)),
        ItemKind::AgentMessage { text, .. } => Some(Cow::Borrowed(text)),
        _ => None,
    }
}

/// Link evidence counts Unicode scalar values, not encoded bytes.
pub(crate) fn prompt_prefix(text: &str) -> String {
    const LIMIT: usize = 16_384;
    if text.len() <= LIMIT {
        return text.to_owned();
    }
    let end = text
        .char_indices()
        .nth(LIMIT)
        .map_or(text.len(), |(offset, _)| offset);
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messages_borrow_single_text_and_preserve_boundaries() {
        let file = ContentBlock::File {
            path: "a".into(),
            name: None,
        };
        let block = |s: &str| ContentBlock::Text { text: s.into() };
        assert!(matches!(
            user_text(&[file.clone(), block("好")]),
            Cow::Borrowed("好")
        ));
        assert_eq!(
            user_text(&[block(""), file, block("a"), block(""), block("b")]),
            "\na\n\nb"
        );
        assert_eq!(user_text(&[]), "");
        let prefix = "界".repeat(16_384);
        assert_eq!(prompt_prefix(&format!("{prefix}x")), prefix);
    }
}
