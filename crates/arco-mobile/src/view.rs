use crate::Failure;
use arco_proto::*;

#[derive(Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub detail: String,
}

impl Entry {
    pub fn new(id: impl Into<String>, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Clone)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Prompt {
    pub id: String,
    pub text: String,
    pub choices: Vec<Entry>,
    pub multiple: bool,
    pub free_text: bool,
}

#[derive(Clone)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Approval {
    pub id: String,
    pub suggested: bool,
    pub title: String,
    pub detail: String,
    pub permissions: Vec<Entry>,
    pub questions: Vec<Prompt>,
}

impl Approval {
    pub fn from_request(id: String, r: InteractionRequest) -> Self {
        let mut a = Self {
            id,
            suggested: suggested(&r),
            title: r.title,
            detail: r.detail.unwrap_or_default(),
            permissions: vec![],
            questions: vec![],
        };
        match r.body {
            RequestBody::Permission { options } => {
                a.permissions = options
                    .into_iter()
                    .map(|o| Entry::new(o.id, o.label, format!("{:?}", o.kind)))
                    .collect()
            }
            RequestBody::Questions { questions } => {
                a.questions = questions
                    .into_iter()
                    .map(|q| Prompt {
                        id: q.id,
                        text: match q.header {
                            Some(header) => format!("{header}\n{}", q.text),
                            None => q.text,
                        },
                        multiple: q.multi_select,
                        free_text: q.allow_free_text,
                        choices: q
                            .choices
                            .into_iter()
                            .map(|c| {
                                Entry::new(
                                    c.label.clone(),
                                    c.label,
                                    c.description.unwrap_or_default(),
                                )
                            })
                            .collect(),
                    })
                    .collect()
            }
        }
        a
    }
}

#[derive(Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ConfirmedDraft {
    pub project: String,
    pub thread: String,
    pub text: String,
}

#[derive(Clone, Default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct View {
    pub generation: u64,
    pub card: String,
    pub host: String,
    pub origin: String,
    pub fingerprint: String,
    pub online: bool,
    pub failure: Option<Failure>,
    pub hosts: Vec<Entry>,
    pub projects: Vec<Entry>,
    pub agents: Vec<Entry>,
    pub project: String,
    pub threads: Vec<Entry>,
    pub more_threads: bool,
    pub thread: String,
    pub title: String,
    pub seq: u64,
    pub items: Vec<Entry>,
    pub older: bool,
    pub queue: Vec<Entry>,
    pub turn: String,
    pub steer: bool,
    pub approvals: Vec<Approval>,
    pub attempts: Vec<Entry>,
    pub preview: String,
    pub image: Vec<u8>,
    pub confirmed: Option<ConfirmedDraft>,
    pub revoked: bool,
}

pub fn message(blocks: Vec<ContentBlock>) -> String {
    blocks
        .into_iter()
        .map(|b| match b {
            ContentBlock::Text { text } => text,
            ContentBlock::Image { .. } => "[Image]".to_owned(),
            ContentBlock::File { path, .. } => path,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the user queued, with the ID that takes it back.
pub fn queued(messages: Vec<QueuedMessage>) -> Vec<Entry> {
    let entry = |m: QueuedMessage| Entry::new(m.id, "", message(m.content));
    messages.into_iter().map(entry).collect()
}

fn suggested(r: &InteractionRequest) -> bool {
    r.request_id.starts_with("arco:suggested-reply:")
        && matches!(r.body, RequestBody::Questions { .. })
}

pub fn row(item: Item) -> Option<Entry> {
    let (title, text) = match item.kind {
        ItemKind::UserMessage { content, .. } => ("You", message(content)),
        ItemKind::AgentMessage { text, .. } => ("Agent", text),
        ItemKind::Reasoning { text, .. } => ("Reasoning", text),
        ItemKind::Notice { text, .. } => ("Notice", text),
        ItemKind::TurnEnd { stop_reason, .. } => ("Turn", format!("{stop_reason:?}")),
        ItemKind::ToolCall(tool) => ("Tool", format!("{} · {:?}", tool.title, tool.status)),
        ItemKind::Request(r) if suggested(&r) => return None,
        ItemKind::Request(r) => ("Request", r.title),
        ItemKind::Plan { entries } => (
            "Plan",
            entries
                .into_iter()
                .map(|p| p.content)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    };
    Some(Entry::new(item.id, title, text))
}
