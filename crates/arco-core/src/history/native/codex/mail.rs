//! Messages that reach a child through its mailbox, such as the user's words that Arco passed on.
//! Codex records them in the rollout, but not among the items that it prepares for readers.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mail {
    ordinal: i64,
    message: ItemDraft,
}

#[derive(serde::Deserialize)]
struct Record {
    r#type: String,
    timestamp: Option<String>,
    ordinal: Option<i64>,
    payload: Letter,
}

#[derive(serde::Deserialize)]
struct Letter {
    r#type: String,
    id: Option<String>,
    author: String,
    recipient: String,
    content: Vec<Part>,
}

#[derive(serde::Deserialize)]
struct Part {
    r#type: String,
    text: Option<String>,
}

impl Mail {
    pub(super) fn into_item(self) -> ItemDraft {
        self.message
    }

    /// Reads a line of a rollout, if it is a message from above that the user can read.
    pub fn read(line: &[u8]) -> Option<Self> {
        // The kind of a record stands at its start. Most of them are long, and none of these.
        let head = &line[..line.len().min(256)];
        memchr::memmem::find(head, b"\"agent_message\"")?;
        memchr::memmem::find(head, b"\"response_item\"")?;
        Self::from_record(serde_json::from_slice(line).ok()?)
    }

    pub(super) fn from_row(row: Value) -> Option<Self> {
        Self::from_record(serde_json::from_value(row).ok()?)
    }

    fn from_record(record: Record) -> Option<Self> {
        let letter = record.payload;
        // A child of this one also writes here when it is done.
        let from_above = (letter.recipient.strip_prefix(&letter.author))
            .is_some_and(|rest| rest.starts_with('/'));
        if record.r#type != "response_item" || letter.r#type != "agent_message" || !from_above {
            return None;
        }
        // What a parent writes is encrypted for the model as a rule.
        let [part] = <[Part; 1]>::try_from(letter.content).ok()?;
        let text = part.text.filter(|_| part.r#type == "input_text")?;
        // Codex itself names the kind and the sender before the words.
        let words = text
            .split_once("\nPayload:\n")
            .filter(|_| text.starts_with("Message Type: "))
            .map_or(text.as_str(), |(_, words)| words);
        if words.trim().is_empty() {
            return None;
        }
        Some(Self {
            ordinal: record.ordinal?,
            message: ItemDraft {
                id: letter.id?,
                ts: record.timestamp.as_deref().and_then(timestamp_text),
                turn_id: None,
                kind: ItemKind::user(vec![ContentBlock::Text { text: words.into() }]),
            },
        })
    }
}

/// Puts the messages where the child read them. `ordinals` are the places of `items` in the rollout.
pub(super) fn place(items: &mut Vec<ItemDraft>, ordinals: &[i64], mail: &[Mail]) {
    for one in mail.iter().rev() {
        let at = ordinals.partition_point(|ordinal| *ordinal < one.ordinal);
        items.insert(at.min(items.len()), one.message.clone());
    }
}

/// Adds the messages that belong on a page of the history before `before`.
pub(super) fn add_mail(
    cache: &StoreCache,
    spans: &[Span],
    before: u64,
    page: &mut ThreadItemsResult,
) -> Result<()> {
    if page.items.is_empty() || !spans.iter().any(|span| span.of_child) {
        return Ok(());
    }
    let first = page.items.first().map_or(0, |item| item.ordinal);
    for one in cache.log(spans)?.mail {
        let ordinal = u64::try_from(one.ordinal).map_err(internal)? + 1;
        if ordinal >= before || (page.has_more && ordinal < first) {
            continue;
        }
        let at = page.items.partition_point(|item| item.ordinal < ordinal);
        let message = one.into_item();
        page.items.insert(
            at,
            Item {
                id: message.id,
                ordinal,
                ts: message.ts,
                turn_id: None,
                kind: message.kind,
            },
        );
    }
    Ok(())
}
